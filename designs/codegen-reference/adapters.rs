//! Adapter calls and storage for required, optional and write-only fields.
//! Semantic oracle only: module-level helpers replace per-type anonymous consts.
use super::{de, json, protocol, ser, Cow, Deserialize, Error, Result, Serialize, Value};

// No Serialize or Deserialize impl on the adapted type.
struct Id(u64);

mod decimal {
    use super::*;
    use std::cell::Cell;

    protocol::make_place!(Place);

    thread_local! {
        pub static LEAVE_EMPTY: Cell<bool> = const { Cell::new(false) };
    }

    pub fn begin(out: &mut Option<Id>) -> &mut dyn de::Visitor {
        if LEAVE_EMPTY.replace(false) {
            return <dyn de::Visitor>::ignore();
        }
        Place::new(out)
    }

    impl de::Visitor for Place<Id> {
        fn string(&mut self, s: &str) -> Result<()> {
            self.out = Some(Id(s.parse().map_err(|_| Error)?));
            Ok(())
        }
    }

    pub fn serialize(id: &Id) -> ser::Fragment<'_> {
        ser::Fragment::Str(Cow::Owned(id.0.to_string()))
    }
}

// Value is the field's chosen type so one test adapter can accept every event.
// The forwarding visitor itself never builds or replays a temporary tree.
mod payload {
    use super::*;
    use std::cell::Cell;

    thread_local! {
        pub static READS: Cell<usize> = const { Cell::new(0) };
        pub static WRITES: Cell<usize> = const { Cell::new(0) };
        pub static LEAVE_EMPTY: Cell<bool> = const { Cell::new(false) };
    }

    pub fn begin(out: &mut Option<Value>) -> &mut dyn de::Visitor {
        READS.set(READS.get() + 1);
        if LEAVE_EMPTY.replace(false) {
            // Deliberately broken adapter: consumes a value but produces none.
            return <dyn de::Visitor>::ignore();
        }
        Deserialize::begin(out)
    }

    pub fn serialize(value: &Value) -> ser::Fragment<'_> {
        WRITES.set(WRITES.get() + 1);
        Serialize::begin(value)
    }
}

// Object::new("Packet").unknown_fields(UnknownFields::Reject)
struct Packet {
    id: Id,                 // required(...).with("decimal")
    raw: Option<Value>,     // optional(...).with("payload").omit_none()
    payload: Option<Value>, // optional(...).with("payload").null_as_none()
}

protocol::make_place!(Place);

// None = absent. A non-null event reserves the slot before delegating, but
// nested visitors may not fill it until their own finish() runs.
enum Seen {
    Null,
    Reading(Option<Value>),
}

impl Place<Seen> {
    fn delegate(&mut self) -> &mut dyn de::Visitor {
        match self.out.insert(Seen::Reading(None)) {
            Seen::Reading(inner) => payload::begin(inner),
            Seen::Null => unreachable!(),
        }
    }
}

impl de::Visitor for Place<Seen> {
    fn null(&mut self) -> Result<()> {
        self.out = Some(Seen::Null);
        Ok(())
    }

    fn boolean(&mut self, b: bool) -> Result<()> {
        self.delegate().boolean(b)
    }

    fn string(&mut self, s: &str) -> Result<()> {
        self.delegate().string(s)
    }

    fn negative(&mut self, n: i64) -> Result<()> {
        self.delegate().negative(n)
    }

    fn nonnegative(&mut self, n: u64) -> Result<()> {
        self.delegate().nonnegative(n)
    }

    fn float(&mut self, n: f64) -> Result<()> {
        self.delegate().float(n)
    }

    fn seq(&mut self) -> Result<Box<dyn de::Seq + '_>> {
        self.delegate().seq()
    }

    fn map(&mut self) -> Result<Box<dyn de::Map + '_>> {
        self.delegate().map()
    }
}

impl Deserialize for Packet {
    fn begin(out: &mut Option<Self>) -> &mut dyn de::Visitor {
        Place::new(out)
    }
}

impl de::Visitor for Place<Packet> {
    fn map(&mut self) -> Result<Box<dyn de::Map + '_>> {
        Ok(Box::new(Read {
            out: &mut self.out,
            id: None,
            raw: None,
            payload: None,
        }))
    }
}

struct Read<'a> {
    out: &'a mut Option<Packet>,
    // The outer option reserves the key. Only the adapter fills the inner one.
    id: Option<Option<Id>>,
    raw: Option<Option<Value>>,
    payload: Option<Seen>,
}

impl de::Map for Read<'_> {
    fn key(&mut self, key: &str) -> Result<&mut dyn de::Visitor> {
        match key {
            "id" if self.id.is_none() => Ok(decimal::begin(self.id.insert(None))),
            "raw" if self.raw.is_none() => Ok(payload::begin(self.raw.insert(None))),
            "payload" if self.payload.is_none() => Ok(Place::new(&mut self.payload)),
            _ => Err(Error),
        }
    }

    fn finish(&mut self) -> Result<()> {
        let payload = match self.payload.take() {
            None | Some(Seen::Null) => None,
            Some(Seen::Reading(inner)) => Some(inner.ok_or(Error)?),
        };
        *self.out = Some(Packet {
            id: self.id.take().flatten().ok_or(Error)?,
            raw: self.raw.take().map(|slot| slot.ok_or(Error)).transpose()?,
            payload,
        });
        Ok(())
    }
}

struct Decimal<'a>(&'a Id);
struct Payload<'a>(Option<&'a Value>);

impl Serialize for Decimal<'_> {
    fn begin(&self) -> ser::Fragment<'_> {
        decimal::serialize(self.0)
    }
}

impl Serialize for Payload<'_> {
    fn begin(&self) -> ser::Fragment<'_> {
        match self.0 {
            Some(value) => payload::serialize(value),
            None => ser::Fragment::Null,
        }
    }
}

struct Write<'a> {
    id: Decimal<'a>,
    raw: Payload<'a>,
    payload: Payload<'a>,
    step: usize,
}

impl Serialize for Packet {
    fn begin(&self) -> ser::Fragment<'_> {
        ser::Fragment::Map(Box::new(Write {
            id: Decimal(&self.id),
            raw: Payload(self.raw.as_ref()),
            payload: Payload(self.payload.as_ref()),
            step: 0,
        }))
    }
}

impl ser::Map for Write<'_> {
    fn next(&mut self) -> Option<(Cow<'_, str>, &dyn Serialize)> {
        while self.step < 3 {
            self.step += 1;
            match self.step {
                1 => return Some((Cow::Borrowed("id"), &self.id)),
                2 => {
                    if self.raw.0.is_some() {
                        return Some((Cow::Borrowed("raw"), &self.raw));
                    }
                }
                _ => return Some((Cow::Borrowed("payload"), &self.payload)),
            }
        }
        None
    }
}

#[test]
fn required_adapter_reads_and_writes_the_declared_type() -> Result<()> {
    let packet: Packet = json::from_str(r#"{"id":"007"}"#)?;
    assert_eq!(packet.id.0, 7);
    assert_eq!(json::to_string(&packet), r#"{"id":"7","payload":null}"#);
    for bad in [
        "{}",
        r#"{"id":null}"#,
        r#"{"id":7}"#,
        r#"{"id":"x"}"#,
        r#"{"id":"1","unknown":true}"#,
    ] {
        assert!(json::from_str::<Packet>(bad).is_err(), "{bad}");
    }
    Ok(())
}

#[test]
fn required_adapter_reserves_key_even_when_it_produces_nothing() -> Result<()> {
    let mut out = None;
    let mut map = <Packet as Deserialize>::begin(&mut out).map()?;
    decimal::LEAVE_EMPTY.set(true);
    map.key("id")?.string("7")?;
    assert!(map.key("id").is_err());
    drop(map);
    assert!(out.is_none());

    decimal::LEAVE_EMPTY.set(true);
    assert!(json::from_str::<Packet>(r#"{"id":"7"}"#).is_err());
    Ok(())
}

#[test]
fn optional_adapter_without_collapse_receives_null() -> Result<()> {
    payload::READS.set(0);
    payload::WRITES.set(0);
    let wire = r#"{"id":"1","raw":null,"payload":null}"#;
    let packet: Packet = json::from_str(wire)?;
    assert!(matches!(packet.raw, Some(Value::Null)));
    assert!(packet.payload.is_none());
    assert_eq!(json::to_string(&packet), wire);
    assert_eq!((payload::READS.get(), payload::WRITES.get()), (1, 1));
    Ok(())
}

#[test]
fn optional_adapter_without_collapse_cannot_repair_an_empty_slot() -> Result<()> {
    let mut out = None;
    let mut map = <Packet as Deserialize>::begin(&mut out).map()?;
    map.key("id")?.string("1")?;
    payload::LEAVE_EMPTY.set(true);
    map.key("raw")?.null()?;
    assert!(map.key("raw").is_err());
    drop(map);
    assert!(out.is_none());

    payload::LEAVE_EMPTY.set(true);
    assert!(json::from_str::<Packet>(r#"{"id":"1","raw":[]}"#).is_err());
    Ok(())
}

#[test]
fn absence_and_null_bypass_the_adapter_but_null_counts_as_seen() -> Result<()> {
    payload::READS.set(0);
    payload::WRITES.set(0);
    for wire in [r#"{"id":"1"}"#, r#"{"id":"1","payload":null}"#] {
        let packet: Packet = json::from_str(wire)?;
        assert!(packet.payload.is_none());
        assert_eq!(json::to_string(&packet), r#"{"id":"1","payload":null}"#);
    }
    let mut out = None;
    let mut map = <Packet as Deserialize>::begin(&mut out).map()?;
    map.key("payload")?.null()?;
    assert!(map.key("payload").is_err());
    assert_eq!((payload::READS.get(), payload::WRITES.get()), (0, 0));
    Ok(())
}

#[test]
fn forwards_each_non_null_event_once_including_nested_containers() -> Result<()> {
    for input in [
        "false",
        r#""ok""#,
        "-2",
        "0",
        "1.5",
        r#"[{"a":null}]"#,
        r#"{"a":[1,2]}"#,
    ] {
        payload::READS.set(0);
        payload::WRITES.set(0);
        let wire = format!(r#"{{"id":"1","payload":{input}}}"#);
        let packet: Packet = json::from_str(&wire)?;
        assert_eq!(json::to_string(&packet), wire);
        assert_eq!((payload::READS.get(), payload::WRITES.get()), (1, 1));

        let first = format!(r#"{{"payload":{input},"id":"1"}}"#);
        let packet: Packet = json::from_str(&first)?;
        assert_eq!(json::to_string(&packet), wire);
        assert_eq!((payload::READS.get(), payload::WRITES.get()), (2, 2));
    }
    Ok(())
}

#[test]
fn adapter_success_without_value_is_not_absence() -> Result<()> {
    // A broken adapter cannot let the next occurrence replace the first.
    payload::LEAVE_EMPTY.set(true);
    assert!(json::from_str::<Packet>(r#"{"id":"1","payload":[],"payload":1}"#).is_err());

    let mut out = None;
    let mut map = <Packet as Deserialize>::begin(&mut out).map()?;
    map.key("id")?.string("1")?;
    payload::LEAVE_EMPTY.set(true);
    map.key("payload")?.boolean(false)?;
    assert!(map.finish().is_err());
    drop(map);
    assert!(out.is_none());
    Ok(())
}

// Direction::Serialize: this adapter intentionally has no begin function.
mod hex {
    use super::*;

    pub fn serialize(id: &Id) -> ser::Fragment<'_> {
        ser::Fragment::Str(Cow::Owned(format!("{:x}", id.0)))
    }
}

struct Export {
    id: Id,
}

struct Hex<'a>(&'a Id);

impl Serialize for Hex<'_> {
    fn begin(&self) -> ser::Fragment<'_> {
        hex::serialize(self.0)
    }
}

struct ExportMap<'a>(Hex<'a>, bool);

impl Serialize for Export {
    fn begin(&self) -> ser::Fragment<'_> {
        ser::Fragment::Map(Box::new(ExportMap(Hex(&self.id), false)))
    }
}

impl ser::Map for ExportMap<'_> {
    fn next(&mut self) -> Option<(Cow<'_, str>, &dyn Serialize)> {
        if self.1 {
            return None;
        }
        self.1 = true;
        Some((Cow::Borrowed("id"), &self.0))
    }
}

#[test]
fn write_only_adapter_needs_no_read_api() {
    assert_eq!(json::to_string(&Export { id: Id(42) }), r#"{"id":"2a"}"#);
}
