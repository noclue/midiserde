//! Semantic oracle for generated implementations.
//! The assertions follow `designs/codegen-reference`. The impls are generated.
#![deny(warnings)]
#![forbid(unsafe_code)]

use midiserde::protocol::{self, de, ser, Error, Result};
use midiserde::{from_value, json, json::Value, to_value, Deserialize, Serialize};
use std::collections::BTreeMap;

type Nullable = Option<u64>;

struct Row {
    id: u64,
    note: Option<String>,
}

enum State {
    Queued,
    Done,
    Other(String),
}

struct Job {
    id: u64,
    state: State,
    note: Option<String>,
    extra: BTreeMap<String, Value>,
}

struct Patch {
    change: Option<Nullable>,
    limit: Nullable,
    label: Option<String>,
}

enum Closed {
    Queued,
    Done,
}

struct Id(u64);

mod decimal {
    use super::{de, protocol, ser, Error, Id, Result};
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
        ser::Fragment::Str(std::borrow::Cow::Owned(id.0.to_string()))
    }
}

mod payload {
    use super::{de, ser, Deserialize, Serialize, Value};
    use std::cell::Cell;

    thread_local! {
        pub static READS: Cell<usize> = const { Cell::new(0) };
        pub static WRITES: Cell<usize> = const { Cell::new(0) };
        pub static LEAVE_EMPTY: Cell<bool> = const { Cell::new(false) };
    }

    pub fn begin(out: &mut Option<Value>) -> &mut dyn de::Visitor {
        READS.set(READS.get() + 1);
        if LEAVE_EMPTY.replace(false) {
            return <dyn de::Visitor>::ignore();
        }
        Deserialize::begin(out)
    }

    pub fn serialize(value: &Value) -> ser::Fragment<'_> {
        WRITES.set(WRITES.get() + 1);
        Serialize::begin(value)
    }
}

mod hex {
    use super::{ser, Id};

    pub fn serialize(id: &Id) -> ser::Fragment<'_> {
        ser::Fragment::Str(std::borrow::Cow::Owned(format!("{:x}", id.0)))
    }
}

mod triple {
    use super::{de, protocol, ser, Error, Result, Triple};

    protocol::make_place!(Place);

    pub fn begin(out: &mut Option<Triple>) -> &mut dyn de::Visitor {
        Place::new(out)
    }

    impl de::Visitor for Place<Triple> {
        fn string(&mut self, s: &str) -> Result<()> {
            let mut parts = s.split(':');
            let a = parts.next().ok_or(Error)?.parse().map_err(|_| Error)?;
            let b = parts.next().ok_or(Error)?.parse().map_err(|_| Error)?;
            let c = parts.next().ok_or(Error)?.parse().map_err(|_| Error)?;
            if parts.next().is_some() {
                return Err(Error);
            }
            self.out = Some(Triple(a, b, c));
            Ok(())
        }
    }

    pub fn serialize(value: &Triple) -> ser::Fragment<'_> {
        ser::Fragment::Str(std::borrow::Cow::Owned(format!(
            "{}:{}:{}",
            value.0, value.1, value.2
        )))
    }
}

struct Packet {
    id: Id,
    raw: Option<Value>,
    payload: Option<Value>,
}

struct Export {
    id: Id,
}

struct Triple(u8, u8, u8);

struct Grids {
    empty: [u8; 0],
    nested: [[u8; 4]; 2],
    pair: (u8, u8),
    trio: Triple,
}

struct Place {
    out: u64,
    state: u64,
    r#type: u64,
}

struct Node {
    value: u64,
    child: Option<Box<Node>>,
}

struct Sparse {
    a: Option<u64>,
    b: Option<u64>,
    c: Option<u64>,
    d: Option<u64>,
    e: Option<u64>,
    f: Option<u64>,
    g: Option<u64>,
    h: Option<u64>,
    tail: u64,
}

struct Blob {
    bytes: Option<Vec<u8>>,
}

include!("impls.rs");

/// Keeps every generated impl live in a non-test build.
pub fn linked() -> Result<()> {
    let row: Row = json::from_str(r#"{"rowId":1}"#)?;
    let _ = json::to_string(&row);
    let state: State = json::from_str(r#""done""#)?;
    let _ = json::to_string(&state);
    let job: Job = json::from_str(r#"{"jobId":1,"state":"queued"}"#)?;
    let replay: Job = from_value(&to_value(&job)?)?;
    let _ = json::to_string(&replay);
    let patch: Patch = json::from_str(r#"{"limit":1}"#)?;
    let _ = json::to_string(&patch);
    let closed: Closed = json::from_str(r#""queued""#)?;
    let _ = json::to_string(&closed);
    let packet: Packet = json::from_str(r#"{"id":"1"}"#)?;
    let _ = json::to_string(&packet);
    let _ = json::to_string(&Export { id: Id(1) });
    let grids: Grids = json::from_str(
        r#"{"empty":[],"nested":[[0,0,0,0],[0,0,0,0]],"pair":[1,2],"trio":"1:2:3"}"#,
    )?;
    let _ = json::to_string(&grids);
    let place: Place = json::from_str(r#"{"out":1,"state":2,"type":3}"#)?;
    let _ = json::to_string(&place);
    let node: Node = json::from_str(r#"{"value":1}"#)?;
    let _ = json::to_string(&node);
    let sparse: Sparse = json::from_str(r#"{"tail":1}"#)?;
    let _ = json::to_string(&sparse);
    let blob: Blob = json::from_str("{}")?;
    let _ = json::to_string(&blob);
    let other: other::Row = json::from_str(r#"{"id":1}"#)?;
    let _ = json::to_string(&other);
    Ok(())
}

mod other {
    pub struct Row {
        pub id: u64,
    }

    include!("other_impl.rs");

    #[test]
    fn same_short_name_in_another_module() {
        let row: Row = super::json::from_str(r#"{"id":3}"#).unwrap();
        assert_eq!(row.id, 3);
        assert_eq!(super::json::to_string(&row), r#"{"id":3}"#);
    }
}

#[test]
fn row_distinguishes_missing_and_null() -> Result<()> {
    let row: Row = json::from_str(r#"{"ignored":[{}],"rowId":7}"#)?;
    assert_eq!(json::to_string(&row), r#"{"rowId":7}"#);
    let row: Row = json::from_str(r#"{"note":"x","rowId":0}"#)?;
    assert_eq!(json::to_string(&row), r#"{"rowId":0,"note":"x"}"#);
    for bad in [
        r#"{}"#,
        r#"{"rowId":7,"note":null}"#,
        r#"{"rowId":"bad","rowId":7}"#,
        r#"{"rowId":7,"rowId":8}"#,
    ] {
        assert!(json::from_str::<Row>(bad).is_err(), "{bad}");
    }
    Ok(())
}

#[test]
fn friday_response_and_replay() -> Result<()> {
    let mut job: Job =
        json::from_str(r#"{"jobId":42,"state":"paused","retry":{"afterSeconds":30}}"#)?;
    assert!(matches!(&job.state, State::Other(s) if s == "paused"));
    let retry: BTreeMap<String, u64> = from_value(&job.extra["retry"])?;
    assert_eq!(retry["afterSeconds"], 30);
    job.note = Some("waiting".into());
    let expected = r#"{"jobId":42,"state":"paused","note":"waiting","retry":{"afterSeconds":30}}"#;
    assert_eq!(json::to_string(&job), expected);
    let replay: Job = from_value(&to_value(&job)?)?;
    assert_eq!(json::to_string(&replay), expected);
    Ok(())
}

#[test]
fn capture_order_and_collisions() -> Result<()> {
    let mut job: Job = json::from_str(
        r#"{"z":0,"jobId":1,"extra":true,"z":2,"state":"done","note":null,"a":[]}"#,
    )?;
    for key in ["note", "jobId", "state"] {
        job.extra.insert(key.to_owned(), Value::Null);
    }
    assert_eq!(
        json::to_string(&job),
        r#"{"jobId":1,"state":"done","a":[],"extra":true,"z":2}"#
    );
    assert_eq!(job.extra.len(), 6);
    Ok(())
}

#[test]
fn duplicate_rejected_at_key_even_after_null() -> Result<()> {
    let mut out = None;
    let mut map = <Job as Deserialize>::begin(&mut out).map()?;
    map.key("note")?.null()?;
    assert!(map.key("note").is_err());
    drop(map);
    assert!(out.is_none());
    Ok(())
}

#[test]
fn fallback_can_normalize_to_known_variant() -> Result<()> {
    let s = json::to_string(&State::Other("queued".into()));
    assert_eq!(s, r#""queued""#);
    assert!(matches!(json::from_str::<State>(&s)?, State::Queued));
    assert!(json::from_str::<State>("true").is_err());
    Ok(())
}

#[test]
fn three_states_survive_and_omission_does_not_end_output() -> Result<()> {
    for (wire, change) in [
        (r#"{"limit":5,"label":"ok"}"#, None),
        (r#"{"change":null,"limit":5,"label":"ok"}"#, Some(None)),
        (r#"{"change":0,"limit":5,"label":"ok"}"#, Some(Some(0))),
    ] {
        let patch: Patch = json::from_str(wire)?;
        assert_eq!(patch.change, change);
        assert_eq!(json::to_string(&patch), wire);
    }
    Ok(())
}

#[test]
fn required_nullable_and_default_optional_are_asymmetric() -> Result<()> {
    assert!(json::from_str::<Patch>("{}").is_err());
    let patch: Patch = json::from_str(r#"{"limit":null}"#)?;
    assert_eq!(patch.limit, None);
    assert_eq!(patch.label, None);
    let wire = json::to_string(&patch);
    assert_eq!(wire, r#"{"limit":null,"label":null}"#);
    assert!(json::from_str::<Patch>(&wire).is_err());
    Ok(())
}

#[test]
fn reject_at_key_even_before_the_value() -> Result<()> {
    for key in ["unknown", "limit", "change"] {
        let mut out = None;
        let mut map = <Patch as Deserialize>::begin(&mut out).map()?;
        map.key("limit")?.null()?;
        map.key("change")?.null()?;
        assert!(map.key(key).is_err());
    }
    Ok(())
}

#[test]
fn closed_enum_has_no_implicit_fallback() -> Result<()> {
    assert!(matches!(
        json::from_str::<Closed>(r#""done""#)?,
        Closed::Done
    ));
    for bad in [r#""paused""#, r#""Done""#, "null", "7"] {
        assert!(json::from_str::<Closed>(bad).is_err());
    }
    assert_eq!(json::to_string(&Closed::Queued), r#""queued""#);
    Ok(())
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

#[test]
fn write_only_adapter_needs_no_read_api() {
    assert_eq!(json::to_string(&Export { id: Id(42) }), r#"{"id":"2a"}"#);
}

#[test]
fn arrays_pairs_and_adapted_triple_round_trip() -> Result<()> {
    let wire = r#"{"empty":[],"nested":[[1,2,3,4],[5,6,7,8]],"pair":[9,8],"trio":"1:2:3"}"#;
    let grids: Grids = json::from_str(wire)?;
    assert_eq!(grids.empty, []);
    assert_eq!(grids.nested[1][3], 8);
    assert_eq!(grids.pair, (9, 8));
    assert_eq!((grids.trio.0, grids.trio.1, grids.trio.2), (1, 2, 3));
    assert_eq!(json::to_string(&grids), wire);
    Ok(())
}

#[test]
fn hygiene_names_do_not_capture_user_fields() -> Result<()> {
    let wire = r#"{"out":1,"state":2,"type":3}"#;
    let place: Place = json::from_str(wire)?;
    assert_eq!((place.out, place.state, place.r#type), (1, 2, 3));
    assert_eq!(json::to_string(&place), wire);
    Ok(())
}

#[test]
fn recursive_optional_box() -> Result<()> {
    let wire = r#"{"value":1,"child":{"value":2}}"#;
    let node: Node = json::from_str(wire)?;
    assert_eq!(node.child.as_ref().unwrap().value, 2);
    assert!(node.child.as_ref().unwrap().child.is_none());
    assert_eq!(json::to_string(&node), wire);
    Ok(())
}

#[test]
fn omitted_fields_before_a_present_tail() -> Result<()> {
    let sparse: Sparse = json::from_str(r#"{"tail":9}"#)?;
    assert_eq!(sparse.tail, 9);
    assert!(sparse.a.is_none() && sparse.h.is_none());
    assert_eq!(json::to_string(&sparse), r#"{"tail":9}"#);
    let sparse: Sparse = json::from_str(r#"{"b":1,"tail":2,"h":3}"#)?;
    assert_eq!(json::to_string(&sparse), r#"{"b":1,"h":3,"tail":2}"#);
    Ok(())
}

#[test]
fn optional_base64_adapter() -> Result<()> {
    let blob: Blob = json::from_str(r#"{"bytes":"YWI="}"#)?;
    assert_eq!(blob.bytes.unwrap(), b"ab");
    assert_eq!(json::to_string(&Blob { bytes: None }), "{}");
    Ok(())
}
