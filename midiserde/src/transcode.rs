//! Convert a borrowed [`Serialize`] source into an owned [`Deserialize`] target.
//!
//! [`transcode`] feeds the source's serialization events directly to the
//! target's visitor. It does not create JSON text, a [`crate::json::Value`] tree, or
//! an intermediate event buffer.

#![deny(unsafe_code)]

use crate::protocol::{de, ser, Error, Result};
use crate::{Deserialize, Serialize};

/// Nested maps and sequences allowed at once. Private: a later release may
/// raise this. Callers must not rely on deeper data being rejected.
const MAX_DEPTH: usize = 128;

/// Convert a borrowed [`Serialize`] source into an owned [`Deserialize`] target.
///
/// The source's serialization events are fed directly to the target's visitor.
/// No JSON text, [`crate::json::Value`] tree, or intermediate event buffer is built.
/// The caller selects the target. One type parameter lets callers write
/// `transcode::<Target>(&source)` or infer the target from an assignment.
///
/// The source needs no [`Clone`], [`Default`], [`Send`], `'static` bound, or
/// derive. No source borrow escapes through the result.
///
/// This is structural conversion, not a cast. Two siblings may have identical
/// fields. Success proves only that the target accepted the emitted events, not
/// that a discriminator identified that type. Keep the tag check in application
/// code. A caller needing only one already captured [`crate::json::Value`] should
/// continue to use [`from_value`](crate::from_value) on that member.
///
/// More than 128 nested containers is an error, including inside captured or
/// ignored extras, so a value that [`crate::json::from_str`] accepted can still
/// fail here. The limit is 128 today. A later release may raise it. Lowering it
/// would be a breaking change. Callers must not rely on deeper data being
/// rejected.
///
/// [`to_value`](crate::to_value) and [`from_value`](crate::from_value) are not
/// a fallback for deep data: they recurse without a check and can overflow the
/// stack.
///
/// Success does not prove the type, so check the tag first.
/// [`protocol::Error`](Error) carries no detail, so a caller cannot tell a
/// depth rejection from a missing field or a type mismatch.
///
/// Wire renames, skipped fields, null policies, adapters, and flattening are
/// those of the source serializer and target decoder. An omitted or previously
/// discarded field cannot be recovered. Converting a type to itself need not
/// be an identity operation.
///
/// Keys are forwarded in source order. Duplicates are neither collapsed nor
/// merged. A derived source emits both keys when its flattened map repeats a
/// declared field. A generated source omits captured keys that match a
/// declared field. A derived target keeps the last value. A generated target
/// rejects a repeated declared key through `transcode` and text, but accepts
/// the tree's collapsed value. Derived → generated can therefore fail here and
/// succeed through the tree.
///
/// Numbers follow protocol events: nonnegative signed integers go to
/// [`Visitor::nonnegative`](de::Visitor::nonnegative), and floats including
/// `-0.0`, NaN, and infinities go to [`Visitor::float`](de::Visitor::float)
/// unchanged. miniserde's JSON text writer emits `null` for non-finite floats,
/// so `NaN` into `Option<f64>` gives `Some(NaN)` here and `None` through text.
/// Finite floats arrive bit for bit, while miniserde 0.1.46's text round trip
/// can change them: `1.4000000000000001` reads back as `1.4`.
///
/// # Example
///
/// ```
/// use midiserde::{json, transcode};
///
/// let value: midiserde::json::Value = json::from_str(r#"{"n": 7}"#).unwrap();
/// let n: std::collections::BTreeMap<String, u64> = transcode(&value).unwrap();
/// assert_eq!(n["n"], 7);
/// ```
pub fn transcode<T: Deserialize>(source: &dyn Serialize) -> Result<T> {
    let mut out: Option<T> = None;
    let visitor = T::begin(&mut out);
    drive(source.begin(), visitor, MAX_DEPTH)?;
    out.ok_or(Error)
}

/// Drive `source` into `target`. Recursive; `depth_left` is the remaining
/// container budget. Nothing outside this function may depend on it being
/// recursive.
fn drive(source: ser::Fragment<'_>, target: &mut dyn de::Visitor, depth_left: usize) -> Result<()> {
    match source {
        ser::Fragment::Null => target.null(),
        ser::Fragment::Bool(b) => target.boolean(b),
        ser::Fragment::Str(s) => target.string(s.as_ref()),
        ser::Fragment::U64(n) => target.nonnegative(n),
        ser::Fragment::I64(n) => match u64::try_from(n) {
            Ok(n) => target.nonnegative(n),
            Err(_) => target.negative(n),
        },
        ser::Fragment::F64(n) => target.float(n),
        ser::Fragment::Seq(seq) => drive_seq(seq, target, depth_left),
        ser::Fragment::Map(map) => drive_map(map, target, depth_left),
    }
}

fn drive_seq(
    seq: Box<dyn ser::Seq + '_>,
    target: &mut dyn de::Visitor,
    depth_left: usize,
) -> Result<()> {
    if depth_left == 0 {
        return Err(Error);
    }
    // Source first so the target builder drops first.
    let mut seq = seq;
    let mut builder = target.seq()?;
    while let Some(item) = seq.next() {
        let element = builder.element()?;
        drive(item.begin(), element, depth_left - 1)?;
    }
    builder.finish()
}

fn drive_map(
    map: Box<dyn ser::Map + '_>,
    target: &mut dyn de::Visitor,
    depth_left: usize,
) -> Result<()> {
    if depth_left == 0 {
        return Err(Error);
    }
    // Source first so the target builder drops first.
    let mut map = map;
    let mut builder = target.map()?;
    while let Some((key, value)) = map.next() {
        let field = builder.key(key.as_ref())?;
        drop(key);
        drive(value.begin(), field, depth_left - 1)?;
    }
    builder.finish()
}

#[cfg(test)]
mod tests {
    // `make_place!` and derived `Deserialize` expand to `unsafe`. The driver
    // itself stays under `deny(unsafe_code)`.
    #![allow(unsafe_code)]

    use super::*;
    use crate::protocol::make_place;
    use std::borrow::Cow;
    use std::cell::{Cell, RefCell};
    use std::collections::BTreeMap;
    use std::panic::{catch_unwind, AssertUnwindSafe};
    use std::rc::Rc;

    type DriveFn = fn(ser::Fragment<'_>, &mut dyn de::Visitor, usize) -> Result<()>;

    make_place!(Place);

    // ----- Test 1: API and scalars -----

    #[test]
    fn api_inference_turbofish_and_trait_object() {
        let inferred: bool = transcode(&true).unwrap();
        assert!(inferred);
        let turbo = transcode::<bool>(&false).unwrap();
        assert!(!turbo);
        let source: &dyn Serialize = &true;
        let from_object: bool = transcode(source).unwrap();
        assert!(from_object);
    }

    #[test]
    fn null_versus_some() {
        let none: Option<u8> = transcode(&()).unwrap();
        assert_eq!(none, None);
        let some: Option<u8> = transcode(&Some(7u8)).unwrap();
        assert_eq!(some, Some(7));
        let from_null: Option<String> = transcode(&crate::json::Value::Null).unwrap();
        assert_eq!(from_null, None);
    }

    #[test]
    fn booleans() {
        assert!(transcode::<bool>(&true).unwrap());
        assert!(!transcode::<bool>(&false).unwrap());
    }

    #[test]
    fn strings_borrowed_owned_unicode_and_escapes() {
        let borrowed = "hello 世界";
        let owned = String::from("a\"b\\c\n");
        assert_eq!(transcode::<String>(&borrowed).unwrap(), borrowed);
        assert_eq!(transcode::<String>(&owned).unwrap(), owned);
        let cow_owned: Cow<'static, str> = Cow::Owned("owned-cow".into());
        assert_eq!(transcode::<String>(&cow_owned).unwrap(), "owned-cow");
        let cow_borrowed: Cow<'static, str> = Cow::Borrowed("borrowed-cow");
        assert_eq!(transcode::<String>(&cow_borrowed).unwrap(), "borrowed-cow");
    }

    #[test]
    fn integers_sign_routing_and_overflow() {
        assert_eq!(transcode::<u64>(&5i64).unwrap(), 5);
        assert_eq!(transcode::<u64>(&0i64).unwrap(), 0);
        assert_eq!(transcode::<i64>(&i64::MIN).unwrap(), i64::MIN);
        assert_eq!(transcode::<u64>(&u64::MAX).unwrap(), u64::MAX);
        assert_eq!(transcode::<i64>(&0u64).unwrap(), 0);
        assert!(transcode::<u8>(&u64::MAX).is_err());
        assert!(transcode::<u64>(&-1i64).is_err());
        assert!(transcode::<i8>(&i64::MIN).is_err());
    }

    #[test]
    fn signed_zero_and_nonfinite_floats() {
        let neg_zero = -0.0f64;
        let out: f64 = transcode(&neg_zero).unwrap();
        assert_eq!(out.to_bits(), neg_zero.to_bits());

        let nan: f64 = transcode(&f64::NAN).unwrap();
        assert!(nan.is_nan());
        assert_eq!(transcode::<f64>(&f64::INFINITY).unwrap(), f64::INFINITY);
        assert_eq!(
            transcode::<f64>(&f64::NEG_INFINITY).unwrap(),
            f64::NEG_INFINITY
        );

        let some_nan: Option<f64> = transcode(&f64::NAN).unwrap();
        assert!(some_nan.unwrap().is_nan());
    }

    #[derive(Clone, Debug, PartialEq)]
    enum Event {
        Null,
        Bool(bool),
        Str(String),
        Negative(i64),
        Nonnegative(u64),
        FloatBits(u64),
    }

    struct EventVisitor {
        events: Rc<RefCell<Vec<Event>>>,
    }

    impl de::Visitor for EventVisitor {
        fn null(&mut self) -> Result<()> {
            self.events.borrow_mut().push(Event::Null);
            Ok(())
        }
        fn boolean(&mut self, b: bool) -> Result<()> {
            self.events.borrow_mut().push(Event::Bool(b));
            Ok(())
        }
        fn string(&mut self, s: &str) -> Result<()> {
            self.events.borrow_mut().push(Event::Str(s.to_owned()));
            Ok(())
        }
        fn negative(&mut self, n: i64) -> Result<()> {
            self.events.borrow_mut().push(Event::Negative(n));
            Ok(())
        }
        fn nonnegative(&mut self, n: u64) -> Result<()> {
            self.events.borrow_mut().push(Event::Nonnegative(n));
            Ok(())
        }
        fn float(&mut self, n: f64) -> Result<()> {
            self.events.borrow_mut().push(Event::FloatBits(n.to_bits()));
            Ok(())
        }
    }

    fn observe(source: &dyn Serialize) -> Event {
        let events = Rc::new(RefCell::new(Vec::new()));
        let mut visitor = EventVisitor {
            events: Rc::clone(&events),
        };
        drive(source.begin(), &mut visitor, MAX_DEPTH).unwrap();
        let event = events.borrow()[0].clone();
        event
    }

    #[test]
    fn custom_visitor_observes_event_kinds() {
        assert_eq!(observe(&()), Event::Null);
        assert_eq!(observe(&true), Event::Bool(true));
        assert_eq!(observe(&"hi"), Event::Str("hi".into()));
        assert_eq!(observe(&5i64), Event::Nonnegative(5));
        assert_eq!(observe(&0i64), Event::Nonnegative(0));
        assert_eq!(observe(&-3i64), Event::Negative(-3));
        assert_eq!(observe(&9u64), Event::Nonnegative(9));
        assert_eq!(observe(&-0.0f64), Event::FloatBits((-0.0f64).to_bits()));
        match observe(&f64::NAN) {
            Event::FloatBits(bits) => assert!(f64::from_bits(bits).is_nan()),
            other => panic!("expected float, got {other:?}"),
        }
    }

    // ----- Test 2: containers -----

    #[test]
    fn nested_and_empty_maps_and_sequences() {
        let empty_seq: Vec<u8> = transcode(&Vec::<u8>::new()).unwrap();
        assert!(empty_seq.is_empty());
        let empty_map: BTreeMap<String, u8> = transcode(&BTreeMap::<String, u8>::new()).unwrap();
        assert!(empty_map.is_empty());

        let nested = vec![vec![1u8, 2], vec![], vec![3]];
        assert_eq!(transcode::<Vec<Vec<u8>>>(&nested).unwrap(), nested);

        let mut map = BTreeMap::new();
        map.insert("a".into(), vec![1u8]);
        map.insert("b".into(), vec![]);
        assert_eq!(transcode::<BTreeMap<String, Vec<u8>>>(&map).unwrap(), map);
    }

    struct IgnoreThenKeep {
        keep: String,
    }

    impl Deserialize for IgnoreThenKeep {
        fn begin(out: &mut Option<Self>) -> &mut dyn de::Visitor {
            Place::new(out)
        }
    }

    impl de::Visitor for Place<IgnoreThenKeep> {
        fn map(&mut self) -> Result<Box<dyn de::Map + '_>> {
            Ok(Box::new(IgnoreThenKeepMap {
                out: &mut self.out,
                keep: None,
            }))
        }
    }

    struct IgnoreThenKeepMap<'a> {
        out: &'a mut Option<IgnoreThenKeep>,
        keep: Option<String>,
    }

    impl de::Map for IgnoreThenKeepMap<'_> {
        fn key(&mut self, k: &str) -> Result<&mut dyn de::Visitor> {
            if k == "keep" {
                Ok(Deserialize::begin(&mut self.keep))
            } else {
                Ok(<dyn de::Visitor>::ignore())
            }
        }
        fn finish(&mut self) -> Result<()> {
            *self.out = Some(IgnoreThenKeep {
                keep: self.keep.take().ok_or(Error)?,
            });
            Ok(())
        }
    }

    #[test]
    fn ignored_nested_data_then_recognized_member() {
        let mut source: BTreeMap<String, crate::json::Value> = BTreeMap::new();
        source.insert(
            "aaa".into(),
            crate::json::from_str(r#"{"deep":[1,{"x":null}]}"#).unwrap(),
        );
        source.insert("keep".into(), crate::json::Value::String("yes".into()));
        let out: IgnoreThenKeep = transcode(&source).unwrap();
        assert_eq!(out.keep, "yes");
    }

    struct RequireAB {
        a: u64,
        b: String,
    }

    impl Deserialize for RequireAB {
        fn begin(out: &mut Option<Self>) -> &mut dyn de::Visitor {
            Place::new(out)
        }
    }

    impl de::Visitor for Place<RequireAB> {
        fn map(&mut self) -> Result<Box<dyn de::Map + '_>> {
            Ok(Box::new(RequireABMap {
                out: &mut self.out,
                a: None,
                b: None,
            }))
        }
    }

    struct RequireABMap<'a> {
        out: &'a mut Option<RequireAB>,
        a: Option<u64>,
        b: Option<String>,
    }

    impl de::Map for RequireABMap<'_> {
        fn key(&mut self, k: &str) -> Result<&mut dyn de::Visitor> {
            match k {
                "a" => Ok(Deserialize::begin(&mut self.a)),
                "b" => Ok(Deserialize::begin(&mut self.b)),
                _ => Ok(<dyn de::Visitor>::ignore()),
            }
        }
        fn finish(&mut self) -> Result<()> {
            *self.out = Some(RequireAB {
                a: self.a.take().ok_or(Error)?,
                b: self.b.take().ok_or(Error)?,
            });
            Ok(())
        }
    }

    impl Serialize for RequireAB {
        fn begin(&self) -> ser::Fragment<'_> {
            ser::Fragment::Map(Box::new(RequireABSer {
                data: self,
                step: 0,
            }))
        }
    }

    struct RequireABSer<'a> {
        data: &'a RequireAB,
        step: usize,
    }

    impl ser::Map for RequireABSer<'_> {
        fn next(&mut self) -> Option<(Cow<'_, str>, &dyn Serialize)> {
            let step = self.step;
            self.step += 1;
            match step {
                0 => Some((Cow::Borrowed("a"), &self.data.a)),
                1 => Some((Cow::Borrowed("b"), &self.data.b)),
                _ => None,
            }
        }
    }

    #[test]
    fn final_captured_member_and_missing_required_fields() {
        let full = RequireAB {
            a: 1,
            b: "z".into(),
        };
        let out: RequireAB = transcode(&full).unwrap();
        assert_eq!(out.a, 1);
        assert_eq!(out.b, "z");

        let mut missing: BTreeMap<String, u64> = BTreeMap::new();
        missing.insert("a".into(), 1);
        assert!(transcode::<RequireAB>(&missing).is_err());
    }

    struct DuplicateKeys;

    impl Serialize for DuplicateKeys {
        fn begin(&self) -> ser::Fragment<'_> {
            ser::Fragment::Map(Box::new(DuplicateKeysSer { step: 0 }))
        }
    }

    struct DuplicateKeysSer {
        step: usize,
    }

    impl ser::Map for DuplicateKeysSer {
        fn next(&mut self) -> Option<(Cow<'_, str>, &dyn Serialize)> {
            static Z1: u64 = 1;
            static A: u64 = 2;
            static Z2: u64 = 3;
            let step = self.step;
            self.step += 1;
            match step {
                0 => Some((Cow::Borrowed("z"), &Z1)),
                1 => Some((Cow::Borrowed("a"), &A)),
                2 => Some((Cow::Borrowed("z"), &Z2)),
                _ => None,
            }
        }
    }

    struct KeyLog {
        keys: Vec<String>,
        values: Vec<u64>,
    }

    impl Deserialize for KeyLog {
        fn begin(out: &mut Option<Self>) -> &mut dyn de::Visitor {
            Place::new(out)
        }
    }

    impl de::Visitor for Place<KeyLog> {
        fn map(&mut self) -> Result<Box<dyn de::Map + '_>> {
            Ok(Box::new(KeyLogMap {
                out: &mut self.out,
                keys: Vec::new(),
                values: Vec::new(),
                current: None,
            }))
        }
    }

    struct KeyLogMap<'a> {
        out: &'a mut Option<KeyLog>,
        keys: Vec<String>,
        values: Vec<u64>,
        current: Option<u64>,
    }

    impl de::Map for KeyLogMap<'_> {
        fn key(&mut self, k: &str) -> Result<&mut dyn de::Visitor> {
            if let Some(v) = self.current.take() {
                self.values.push(v);
            }
            self.keys.push(k.to_owned());
            Ok(Deserialize::begin(&mut self.current))
        }
        fn finish(&mut self) -> Result<()> {
            if let Some(v) = self.current.take() {
                self.values.push(v);
            }
            *self.out = Some(KeyLog {
                keys: std::mem::take(&mut self.keys),
                values: std::mem::take(&mut self.values),
            });
            Ok(())
        }
    }

    struct RejectSecondZ;

    impl Deserialize for RejectSecondZ {
        fn begin(out: &mut Option<Self>) -> &mut dyn de::Visitor {
            Place::new(out)
        }
    }

    impl de::Visitor for Place<RejectSecondZ> {
        fn map(&mut self) -> Result<Box<dyn de::Map + '_>> {
            Ok(Box::new(RejectSecondZMap {
                out: &mut self.out,
                seen_z: false,
                pending: None,
            }))
        }
    }

    struct RejectSecondZMap<'a> {
        out: &'a mut Option<RejectSecondZ>,
        seen_z: bool,
        pending: Option<u64>,
    }

    impl de::Map for RejectSecondZMap<'_> {
        fn key(&mut self, k: &str) -> Result<&mut dyn de::Visitor> {
            if k == "z" {
                if self.seen_z {
                    return Err(Error);
                }
                self.seen_z = true;
            }
            Ok(Deserialize::begin(&mut self.pending))
        }
        fn finish(&mut self) -> Result<()> {
            *self.out = Some(RejectSecondZ);
            Ok(())
        }
    }

    #[test]
    fn duplicate_keys_keep_source_order() {
        let log: KeyLog = transcode(&DuplicateKeys).unwrap();
        assert_eq!(log.keys, ["z", "a", "z"]);
        assert_eq!(log.values, [1, 2, 3]);
        assert!(transcode::<RejectSecondZ>(&DuplicateKeys).is_err());
    }

    struct ScratchMap;

    impl Serialize for ScratchMap {
        fn begin(&self) -> ser::Fragment<'_> {
            ser::Fragment::Map(Box::new(ScratchMapSer {
                step: 0,
                key: String::new(),
                value: 0,
            }))
        }
    }

    struct ScratchMapSer {
        step: usize,
        key: String,
        value: u64,
    }

    impl ser::Map for ScratchMapSer {
        fn next(&mut self) -> Option<(Cow<'_, str>, &dyn Serialize)> {
            if self.step >= 2 {
                return None;
            }
            self.step += 1;
            self.key.clear();
            if self.step == 1 {
                self.key.push('a');
                self.value = 10;
            } else {
                self.key.push('b');
                self.value = 20;
            }
            Some((Cow::Borrowed(&self.key), &self.value))
        }
    }

    #[test]
    fn producer_reuses_scratch_storage_between_next_calls() {
        let out: KeyLog = transcode(&ScratchMap).unwrap();
        assert_eq!(out.keys, ["a", "b"]);
        assert_eq!(out.values, [10, 20]);
    }

    #[cfg(feature = "macros")]
    mod derived {
        use super::*;
        use crate::{Deserialize, Serialize};

        #[derive(Debug, PartialEq, Deserialize, Serialize)]
        struct WithDefaults {
            name: String,
            #[mini(default)]
            retries: u32,
        }

        #[derive(Debug, Deserialize, Serialize)]
        struct FlattenRepeat {
            id: u64,
            #[mini(flatten)]
            extra: BTreeMap<String, crate::json::Value>,
        }

        #[test]
        fn field_defaults_apply() {
            let source: crate::json::Value = crate::json::from_str(r#"{"name":"n"}"#).unwrap();
            let out: WithDefaults = transcode(&source).unwrap();
            assert_eq!(out.name, "n");
            assert_eq!(out.retries, 0);
        }

        #[test]
        fn flattened_map_repeats_declared_key() {
            let mut extra = BTreeMap::new();
            extra.insert(
                "id".into(),
                crate::json::Value::Number(crate::json::Number::U64(99)),
            );
            let source = FlattenRepeat { id: 1, extra };
            let direct: FlattenRepeat = transcode(&source).unwrap();
            let tree: FlattenRepeat = crate::from_value(&crate::to_value(&source)).unwrap();
            let text: FlattenRepeat =
                crate::json::from_str(&crate::json::to_string(&source)).unwrap();
            assert_eq!(direct.id, 99);
            assert_eq!(tree.id, 99);
            assert_eq!(text.id, 99);
        }
    }

    // ----- Test 3: failure and cleanup -----

    #[derive(Clone)]
    struct Log(Rc<RefCell<Vec<String>>>);

    impl Log {
        fn new() -> Self {
            Self(Rc::new(RefCell::new(Vec::new())))
        }
        fn push(&self, event: impl Into<String>) {
            self.0.borrow_mut().push(event.into());
        }
        fn snapshot(&self) -> Vec<String> {
            self.0.borrow().clone()
        }
    }

    #[derive(Clone, Copy)]
    enum Inject {
        None,
        ErrorAt(usize),
        PanicAt(usize),
    }

    #[derive(Clone)]
    struct Probe {
        log: Log,
        calls: Rc<Cell<usize>>,
        inject: Inject,
    }

    impl Probe {
        fn new(log: Log, inject: Inject) -> Self {
            Self {
                log,
                calls: Rc::new(Cell::new(0)),
                inject,
            }
        }

        fn hit(&self, name: impl Into<String>, fallible: bool) -> Result<()> {
            let name = name.into();
            let n = self.calls.get();
            self.calls.set(n + 1);
            self.log.push(name.clone());
            match self.inject {
                Inject::PanicAt(i) if i == n => panic!("injected panic at {name}"),
                Inject::ErrorAt(i) if fallible && i == n => Err(Error),
                _ => Ok(()),
            }
        }
    }

    struct DropLog {
        log: Log,
        event: &'static str,
    }

    impl Drop for DropLog {
        fn drop(&mut self) {
            self.log.push(self.event);
        }
    }

    struct LoggedScalar {
        probe: Probe,
        kind: ScalarKind,
    }

    #[derive(Clone, Copy)]
    enum ScalarKind {
        U64(u64),
        Str(&'static str),
        Null,
    }

    impl Serialize for LoggedScalar {
        fn begin(&self) -> ser::Fragment<'_> {
            self.probe.hit("src.begin", false).unwrap();
            match self.kind {
                ScalarKind::U64(n) => ser::Fragment::U64(n),
                ScalarKind::Str(s) => ser::Fragment::Str(Cow::Borrowed(s)),
                ScalarKind::Null => ser::Fragment::Null,
            }
        }
    }

    struct LoggedSource {
        probe: Probe,
        a: LoggedA,
        b: LoggedB,
        c: LoggedC,
        d: LoggedD,
    }

    impl LoggedSource {
        fn new(probe: Probe) -> Self {
            Self {
                a: LoggedA {
                    probe: probe.clone(),
                    one: LoggedScalar {
                        probe: probe.clone(),
                        kind: ScalarKind::U64(1),
                    },
                    x: LoggedScalar {
                        probe: probe.clone(),
                        kind: ScalarKind::Str("x"),
                    },
                },
                b: LoggedB {
                    probe: probe.clone(),
                },
                c: LoggedC {
                    probe: probe.clone(),
                },
                d: LoggedD {
                    probe: probe.clone(),
                    e: LoggedScalar {
                        probe: probe.clone(),
                        kind: ScalarKind::Null,
                    },
                },
                probe,
            }
        }
    }

    impl Serialize for LoggedSource {
        fn begin(&self) -> ser::Fragment<'_> {
            self.probe.hit("src.begin", false).unwrap();
            ser::Fragment::Map(Box::new(LoggedRootMap {
                probe: self.probe.clone(),
                step: 0,
                a: &self.a,
                b: &self.b,
                c: &self.c,
                d: &self.d,
                _drop: DropLog {
                    log: self.probe.log.clone(),
                    event: "drop src.map",
                },
            }))
        }
    }

    struct LoggedRootMap<'a> {
        probe: Probe,
        step: usize,
        a: &'a LoggedA,
        b: &'a LoggedB,
        c: &'a LoggedC,
        d: &'a LoggedD,
        _drop: DropLog,
    }

    impl ser::Map for LoggedRootMap<'_> {
        fn next(&mut self) -> Option<(Cow<'_, str>, &dyn Serialize)> {
            self.probe.hit("src.map.next", false).unwrap();
            let step = self.step;
            self.step += 1;
            match step {
                0 => Some((Cow::Borrowed("a"), self.a)),
                1 => Some((Cow::Borrowed("b"), self.b)),
                2 => Some((Cow::Borrowed("c"), self.c)),
                3 => Some((Cow::Borrowed("d"), self.d)),
                _ => None,
            }
        }
    }

    struct LoggedA {
        probe: Probe,
        one: LoggedScalar,
        x: LoggedScalar,
    }

    impl Serialize for LoggedA {
        fn begin(&self) -> ser::Fragment<'_> {
            self.probe.hit("src.begin", false).unwrap();
            ser::Fragment::Seq(Box::new(LoggedASeq {
                probe: self.probe.clone(),
                step: 0,
                one: &self.one,
                x: &self.x,
                _drop: DropLog {
                    log: self.probe.log.clone(),
                    event: "drop src.seq",
                },
            }))
        }
    }

    struct LoggedASeq<'a> {
        probe: Probe,
        step: usize,
        one: &'a LoggedScalar,
        x: &'a LoggedScalar,
        _drop: DropLog,
    }

    impl ser::Seq for LoggedASeq<'_> {
        fn next(&mut self) -> Option<&dyn Serialize> {
            self.probe.hit("src.seq.next", false).unwrap();
            let step = self.step;
            self.step += 1;
            match step {
                0 => Some(self.one),
                1 => Some(self.x),
                _ => None,
            }
        }
    }

    struct LoggedB {
        probe: Probe,
    }

    impl Serialize for LoggedB {
        fn begin(&self) -> ser::Fragment<'_> {
            self.probe.hit("src.begin", false).unwrap();
            ser::Fragment::Map(Box::new(LoggedEmptyMap {
                probe: self.probe.clone(),
                _drop: DropLog {
                    log: self.probe.log.clone(),
                    event: "drop src.map",
                },
            }))
        }
    }

    struct LoggedEmptyMap {
        probe: Probe,
        _drop: DropLog,
    }

    impl ser::Map for LoggedEmptyMap {
        fn next(&mut self) -> Option<(Cow<'_, str>, &dyn Serialize)> {
            self.probe.hit("src.map.next", false).unwrap();
            None
        }
    }

    struct LoggedC {
        probe: Probe,
    }

    impl Serialize for LoggedC {
        fn begin(&self) -> ser::Fragment<'_> {
            self.probe.hit("src.begin", false).unwrap();
            ser::Fragment::Seq(Box::new(LoggedEmptySeq {
                probe: self.probe.clone(),
                _drop: DropLog {
                    log: self.probe.log.clone(),
                    event: "drop src.seq",
                },
            }))
        }
    }

    struct LoggedEmptySeq {
        probe: Probe,
        _drop: DropLog,
    }

    impl ser::Seq for LoggedEmptySeq {
        fn next(&mut self) -> Option<&dyn Serialize> {
            self.probe.hit("src.seq.next", false).unwrap();
            None
        }
    }

    struct LoggedD {
        probe: Probe,
        e: LoggedScalar,
    }

    impl Serialize for LoggedD {
        fn begin(&self) -> ser::Fragment<'_> {
            self.probe.hit("src.begin", false).unwrap();
            ser::Fragment::Map(Box::new(LoggedDMap {
                probe: self.probe.clone(),
                step: 0,
                e: &self.e,
                _drop: DropLog {
                    log: self.probe.log.clone(),
                    event: "drop src.map",
                },
            }))
        }
    }

    struct LoggedDMap<'a> {
        probe: Probe,
        step: usize,
        e: &'a LoggedScalar,
        _drop: DropLog,
    }

    impl ser::Map for LoggedDMap<'_> {
        fn next(&mut self) -> Option<(Cow<'_, str>, &dyn Serialize)> {
            self.probe.hit("src.map.next", false).unwrap();
            let step = self.step;
            self.step += 1;
            match step {
                0 => Some((Cow::Borrowed("e"), self.e)),
                _ => None,
            }
        }
    }

    struct LoggedTarget {
        probe: Probe,
    }

    impl de::Visitor for LoggedTarget {
        fn null(&mut self) -> Result<()> {
            self.probe.hit("tgt.null", true)
        }
        fn boolean(&mut self, _b: bool) -> Result<()> {
            self.probe.hit("tgt.boolean", true)
        }
        fn string(&mut self, s: &str) -> Result<()> {
            self.probe.hit(format!("tgt.string({s})"), true)
        }
        fn negative(&mut self, n: i64) -> Result<()> {
            self.probe.hit(format!("tgt.negative({n})"), true)
        }
        fn nonnegative(&mut self, n: u64) -> Result<()> {
            self.probe.hit(format!("tgt.nonnegative({n})"), true)
        }
        fn float(&mut self, _n: f64) -> Result<()> {
            self.probe.hit("tgt.float", true)
        }
        fn seq(&mut self) -> Result<Box<dyn de::Seq + '_>> {
            self.probe.hit("tgt.seq", true)?;
            Ok(Box::new(LoggedTargetSeq {
                probe: self.probe.clone(),
                child: LoggedTarget {
                    probe: self.probe.clone(),
                },
                _drop: DropLog {
                    log: self.probe.log.clone(),
                    event: "drop tgt.seq",
                },
            }))
        }
        fn map(&mut self) -> Result<Box<dyn de::Map + '_>> {
            self.probe.hit("tgt.map", true)?;
            Ok(Box::new(LoggedTargetMap {
                probe: self.probe.clone(),
                child: LoggedTarget {
                    probe: self.probe.clone(),
                },
                _drop: DropLog {
                    log: self.probe.log.clone(),
                    event: "drop tgt.map",
                },
            }))
        }
    }

    struct LoggedTargetSeq {
        probe: Probe,
        child: LoggedTarget,
        _drop: DropLog,
    }

    impl de::Seq for LoggedTargetSeq {
        fn element(&mut self) -> Result<&mut dyn de::Visitor> {
            self.probe.hit("tgt.seq.element", true)?;
            Ok(&mut self.child)
        }
        fn finish(&mut self) -> Result<()> {
            self.probe.hit("tgt.seq.finish", true)
        }
    }

    struct LoggedTargetMap {
        probe: Probe,
        child: LoggedTarget,
        _drop: DropLog,
    }

    impl de::Map for LoggedTargetMap {
        fn key(&mut self, k: &str) -> Result<&mut dyn de::Visitor> {
            self.probe.hit(format!("tgt.map.key({k})"), true)?;
            Ok(&mut self.child)
        }
        fn finish(&mut self) -> Result<()> {
            self.probe.hit("tgt.map.finish", true)
        }
    }

    /// Successful call log written from the rules in the design, not from the
    /// driver's output.
    const SUCCESS_LOG: &[&str] = &[
        "src.begin",
        "tgt.map",
        "src.map.next",
        "tgt.map.key(a)",
        "src.begin",
        "tgt.seq",
        "src.seq.next",
        "tgt.seq.element",
        "src.begin",
        "tgt.nonnegative(1)",
        "src.seq.next",
        "tgt.seq.element",
        "src.begin",
        "tgt.string(x)",
        "src.seq.next",
        "tgt.seq.finish",
        "drop tgt.seq",
        "drop src.seq",
        "src.map.next",
        "tgt.map.key(b)",
        "src.begin",
        "tgt.map",
        "src.map.next",
        "tgt.map.finish",
        "drop tgt.map",
        "drop src.map",
        "src.map.next",
        "tgt.map.key(c)",
        "src.begin",
        "tgt.seq",
        "src.seq.next",
        "tgt.seq.finish",
        "drop tgt.seq",
        "drop src.seq",
        "src.map.next",
        "tgt.map.key(d)",
        "src.begin",
        "tgt.map",
        "src.map.next",
        "tgt.map.key(e)",
        "src.begin",
        "tgt.null",
        "src.map.next",
        "tgt.map.finish",
        "drop tgt.map",
        "drop src.map",
        "src.map.next",
        "tgt.map.finish",
        "drop tgt.map",
        "drop src.map",
    ];

    fn expected_success() -> Vec<String> {
        SUCCESS_LOG.iter().map(|s| (*s).to_string()).collect()
    }

    fn run_logged(drive_fn: DriveFn, inject: Inject, depth: usize) -> (Result<()>, Vec<String>) {
        let log = Log::new();
        let probe = Probe::new(log.clone(), inject);
        let source = LoggedSource::new(probe.clone());
        let mut target = LoggedTarget { probe };
        let result = catch_unwind(AssertUnwindSafe(|| {
            let fragment = source.begin();
            drive_fn(fragment, &mut target, depth)
        }));
        drop(target);
        drop(source);
        match result {
            Ok(r) => (r, log.snapshot()),
            Err(_) => (Err(Error), log.snapshot()),
        }
    }

    #[derive(Clone, Copy)]
    enum Open {
        SrcSeq,
        SrcMap,
        TgtSeq,
        TgtMap,
    }

    fn call_positions(success: &[String]) -> Vec<usize> {
        success
            .iter()
            .enumerate()
            .filter(|(_, event)| !event.starts_with("drop "))
            .map(|(i, _)| i)
            .collect()
    }

    fn expected_after_stop(success: &[String], stopped_at: usize) -> Vec<String> {
        let mut log: Vec<String> = success[..=stopped_at].to_vec();
        let mut opens: Vec<Open> = Vec::new();
        for (i, event) in success[..=stopped_at].iter().enumerate() {
            match event.as_str() {
                "tgt.seq" => {
                    // The source fragment exists before `seq()` is called.
                    opens.push(Open::SrcSeq);
                    if i != stopped_at {
                        opens.push(Open::TgtSeq);
                    }
                }
                "tgt.map" => {
                    opens.push(Open::SrcMap);
                    if i != stopped_at {
                        opens.push(Open::TgtMap);
                    }
                }
                "drop tgt.seq" | "drop tgt.map" | "drop src.seq" | "drop src.map" => {
                    opens.pop();
                }
                _ => {}
            }
        }
        while let Some(open) = opens.pop() {
            log.push(
                match open {
                    Open::TgtSeq => "drop tgt.seq",
                    Open::TgtMap => "drop tgt.map",
                    Open::SrcSeq => "drop src.seq",
                    Open::SrcMap => "drop src.map",
                }
                .into(),
            );
        }
        log
    }

    fn panic_message(payload: &(dyn std::any::Any + Send)) -> &str {
        payload
            .downcast_ref::<&str>()
            .copied()
            .or_else(|| payload.downcast_ref::<String>().map(String::as_str))
            .unwrap_or("")
    }

    fn check_trace(drive_fn: DriveFn) {
        type PanicHook = Box<dyn Fn(&std::panic::PanicHookInfo<'_>) + Send + Sync>;
        let previous = std::panic::take_hook();
        let previous = std::sync::Arc::new(previous);
        let hook_prev = std::sync::Arc::clone(&previous);
        std::panic::set_hook(Box::new(move |info| {
            if !panic_message(info.payload()).contains("injected panic") {
                hook_prev(info);
            }
        }));
        struct Restore(Option<PanicHook>);
        impl Drop for Restore {
            fn drop(&mut self) {
                if let Some(hook) = self.0.take() {
                    std::panic::set_hook(hook);
                }
            }
        }
        let restore = Restore(Some(Box::new({
            let previous = std::sync::Arc::clone(&previous);
            move |info| previous(info)
        })));

        let mut failures = Vec::new();
        let (ok, log) = run_logged(drive_fn, Inject::None, MAX_DEPTH);
        if ok.is_err() {
            failures.push(format!("successful drive failed: {log:?}"));
        }
        if log != expected_success() {
            failures.push(format!(
                "success log mismatch:\n  got {log:?}\n  expected {:?}",
                expected_success()
            ));
        }

        let success = expected_success();
        let calls = call_positions(&success);
        for (call, &pos) in calls.iter().enumerate() {
            let event = &success[pos];
            if event.starts_with("tgt.") {
                let (result, failed) = run_logged(drive_fn, Inject::ErrorAt(call), MAX_DEPTH);
                if result.is_ok() {
                    failures.push(format!("error injected at {event} succeeded"));
                }
                let expected = expected_after_stop(&success, pos);
                if failed != expected {
                    failures.push(format!(
                        "error log at {event}:\n  got {failed:?}\n  expected {expected:?}"
                    ));
                }
            }
            let (_result, panic_log) = run_logged(drive_fn, Inject::PanicAt(call), MAX_DEPTH);
            let expected = expected_after_stop(&success, pos);
            if panic_log != expected {
                failures.push(format!(
                    "panic log at {event}:\n  got {panic_log:?}\n  expected {expected:?}"
                ));
            }
        }

        drop(restore);
        assert!(failures.is_empty(), "{}", failures.join("\n"));
    }

    #[test]
    fn trace_success_errors_and_panics() {
        check_trace(drive);
    }

    #[test]
    fn depth_rejection_does_not_open_target_container() {
        let (result, log) = run_logged(drive, Inject::None, 0);
        assert!(result.is_err());
        assert_eq!(
            log,
            vec!["src.begin".to_string(), "drop src.map".to_string()]
        );

        let (result, log) = run_logged(drive, Inject::None, 1);
        assert!(result.is_err());
        assert_eq!(
            log,
            vec![
                "src.begin".to_string(),
                "tgt.map".to_string(),
                "src.map.next".to_string(),
                "tgt.map.key(a)".to_string(),
                "src.begin".to_string(),
                "drop src.seq".to_string(),
                "drop tgt.map".to_string(),
                "drop src.map".to_string(),
            ]
        );
    }

    struct NoRoot;
    impl Deserialize for NoRoot {
        fn begin(out: &mut Option<Self>) -> &mut dyn de::Visitor {
            Place::new(out)
        }
    }
    impl de::Visitor for Place<NoRoot> {
        fn map(&mut self) -> Result<Box<dyn de::Map + '_>> {
            Ok(Box::new(NoRootMap))
        }
    }
    struct NoRootMap;
    impl de::Map for NoRootMap {
        fn key(&mut self, _k: &str) -> Result<&mut dyn de::Visitor> {
            Ok(<dyn de::Visitor>::ignore())
        }
        fn finish(&mut self) -> Result<()> {
            Ok(())
        }
    }

    struct WriteThenFail;
    impl Deserialize for WriteThenFail {
        fn begin(out: &mut Option<Self>) -> &mut dyn de::Visitor {
            Place::new(out)
        }
    }
    impl de::Visitor for Place<WriteThenFail> {
        fn map(&mut self) -> Result<Box<dyn de::Map + '_>> {
            self.out = Some(WriteThenFail);
            Ok(Box::new(WriteThenFailMap))
        }
    }
    struct WriteThenFailMap;
    impl de::Map for WriteThenFailMap {
        fn key(&mut self, _k: &str) -> Result<&mut dyn de::Visitor> {
            Ok(<dyn de::Visitor>::ignore())
        }
        fn finish(&mut self) -> Result<()> {
            Err(Error)
        }
    }

    #[test]
    fn success_without_root_and_failure_after_root() {
        let source = RequireAB {
            a: 1,
            b: "z".into(),
        };
        assert!(transcode::<NoRoot>(&source).is_err());
        assert!(transcode::<WriteThenFail>(&source).is_err());
    }

    // ----- Test 6: depth boundaries -----

    struct NestedSeq {
        remaining: usize,
    }

    impl Serialize for NestedSeq {
        fn begin(&self) -> ser::Fragment<'_> {
            if self.remaining == 0 {
                ser::Fragment::Null
            } else {
                ser::Fragment::Seq(Box::new(NestedSeqIter {
                    done: false,
                    child: NestedSeq {
                        remaining: self.remaining - 1,
                    },
                }))
            }
        }
    }

    struct NestedSeqIter {
        done: bool,
        child: NestedSeq,
    }

    impl ser::Seq for NestedSeqIter {
        fn next(&mut self) -> Option<&dyn Serialize> {
            if self.done {
                None
            } else {
                self.done = true;
                Some(&self.child)
            }
        }
    }

    struct NestedMap {
        remaining: usize,
    }

    impl Serialize for NestedMap {
        fn begin(&self) -> ser::Fragment<'_> {
            if self.remaining == 0 {
                ser::Fragment::Bool(true)
            } else {
                ser::Fragment::Map(Box::new(NestedMapIter {
                    done: false,
                    child: NestedMap {
                        remaining: self.remaining - 1,
                    },
                }))
            }
        }
    }

    struct NestedMapIter {
        done: bool,
        child: NestedMap,
    }

    impl ser::Map for NestedMapIter {
        fn next(&mut self) -> Option<(Cow<'_, str>, &dyn Serialize)> {
            if self.done {
                None
            } else {
                self.done = true;
                Some((Cow::Borrowed("k"), &self.child))
            }
        }
    }

    struct NestedAlt {
        remaining: usize,
        seq_next: bool,
    }

    impl Serialize for NestedAlt {
        fn begin(&self) -> ser::Fragment<'_> {
            if self.remaining == 0 {
                ser::Fragment::U64(1)
            } else if self.seq_next {
                ser::Fragment::Seq(Box::new(NestedAltSeq {
                    child: NestedAlt {
                        remaining: self.remaining - 1,
                        seq_next: false,
                    },
                    done: false,
                }))
            } else {
                ser::Fragment::Map(Box::new(NestedAltMap {
                    child: NestedAlt {
                        remaining: self.remaining - 1,
                        seq_next: true,
                    },
                    done: false,
                }))
            }
        }
    }

    struct NestedAltSeq {
        child: NestedAlt,
        done: bool,
    }
    impl ser::Seq for NestedAltSeq {
        fn next(&mut self) -> Option<&dyn Serialize> {
            if self.done {
                None
            } else {
                self.done = true;
                Some(&self.child)
            }
        }
    }
    struct NestedAltMap {
        child: NestedAlt,
        done: bool,
    }
    impl ser::Map for NestedAltMap {
        fn next(&mut self) -> Option<(Cow<'_, str>, &dyn Serialize)> {
            if self.done {
                None
            } else {
                self.done = true;
                Some((Cow::Borrowed("k"), &self.child))
            }
        }
    }

    fn drive_value(source: &dyn Serialize, depth: usize) -> Result<crate::json::Value> {
        let mut out = None;
        let visitor = <crate::json::Value as Deserialize>::begin(&mut out);
        drive(source.begin(), visitor, depth)?;
        out.ok_or(Error)
    }

    #[test]
    fn depth_boundaries() {
        let scalar: crate::json::Value = transcode(&1u64).unwrap();
        assert!(matches!(
            scalar,
            crate::json::Value::Number(crate::json::Number::U64(1))
        ));

        for depth in [1usize, 127, 128] {
            drive_value(&NestedSeq { remaining: depth }, MAX_DEPTH).unwrap();
            drive_value(&NestedMap { remaining: depth }, MAX_DEPTH).unwrap();
            drive_value(
                &NestedAlt {
                    remaining: depth,
                    seq_next: true,
                },
                MAX_DEPTH,
            )
            .unwrap();
        }
        assert!(drive_value(&NestedSeq { remaining: 129 }, MAX_DEPTH).is_err());
        assert!(drive_value(&NestedMap { remaining: 129 }, MAX_DEPTH).is_err());
        assert!(drive_value(
            &NestedAlt {
                remaining: 129,
                seq_next: true
            },
            MAX_DEPTH
        )
        .is_err());
    }

    struct IgnoreDeep {
        keep: u64,
        skip: NestedSeq,
    }

    impl Serialize for IgnoreDeep {
        fn begin(&self) -> ser::Fragment<'_> {
            ser::Fragment::Map(Box::new(IgnoreDeepSer {
                data: self,
                step: 0,
            }))
        }
    }

    struct IgnoreDeepSer<'a> {
        data: &'a IgnoreDeep,
        step: usize,
    }

    impl ser::Map for IgnoreDeepSer<'_> {
        fn next(&mut self) -> Option<(Cow<'_, str>, &dyn Serialize)> {
            let step = self.step;
            self.step += 1;
            match step {
                0 => Some((Cow::Borrowed("skip"), &self.data.skip)),
                1 => Some((Cow::Borrowed("keep"), &self.data.keep)),
                _ => None,
            }
        }
    }

    impl Deserialize for IgnoreDeep {
        fn begin(out: &mut Option<Self>) -> &mut dyn de::Visitor {
            Place::new(out)
        }
    }

    impl de::Visitor for Place<IgnoreDeep> {
        fn map(&mut self) -> Result<Box<dyn de::Map + '_>> {
            Ok(Box::new(IgnoreDeepMap {
                out: &mut self.out,
                keep: None,
            }))
        }
    }

    struct IgnoreDeepMap<'a> {
        out: &'a mut Option<IgnoreDeep>,
        keep: Option<u64>,
    }

    impl de::Map for IgnoreDeepMap<'_> {
        fn key(&mut self, k: &str) -> Result<&mut dyn de::Visitor> {
            if k == "keep" {
                Ok(Deserialize::begin(&mut self.keep))
            } else {
                Ok(<dyn de::Visitor>::ignore())
            }
        }
        fn finish(&mut self) -> Result<()> {
            *self.out = Some(IgnoreDeep {
                keep: self.keep.take().ok_or(Error)?,
                skip: NestedSeq { remaining: 0 },
            });
            Ok(())
        }
    }

    struct RejectLeaf;
    impl Deserialize for RejectLeaf {
        fn begin(out: &mut Option<Self>) -> &mut dyn de::Visitor {
            Place::new(out)
        }
    }
    impl de::Visitor for Place<RejectLeaf> {
        fn seq(&mut self) -> Result<Box<dyn de::Seq + '_>> {
            Ok(Box::new(RejectLeafSeq { out: &mut self.out }))
        }
        fn null(&mut self) -> Result<()> {
            Err(Error)
        }
    }
    struct RejectLeafSeq<'a> {
        out: &'a mut Option<RejectLeaf>,
    }
    impl de::Seq for RejectLeafSeq<'_> {
        fn element(&mut self) -> Result<&mut dyn de::Visitor> {
            Ok(RejectLeaf::begin(self.out))
        }
        fn finish(&mut self) -> Result<()> {
            Ok(())
        }
    }

    #[test]
    fn wide_shallow_and_overdeep_ignored_and_error_at_128() {
        let wide: Vec<u64> = (0..1000).collect();
        assert_eq!(transcode::<Vec<u64>>(&wide).unwrap().len(), 1000);

        let mut map = BTreeMap::new();
        for i in 0..200 {
            map.insert(format!("k{i}"), i as u64);
        }
        assert_eq!(transcode::<BTreeMap<String, u64>>(&map).unwrap().len(), 200);

        assert!(transcode::<IgnoreDeep>(&IgnoreDeep {
            keep: 1,
            skip: NestedSeq { remaining: 129 },
        })
        .is_err());

        assert!(transcode::<RejectLeaf>(&NestedSeq { remaining: 128 }).is_err());
        transcode::<crate::json::Value>(&NestedSeq { remaining: 128 }).unwrap();
    }

    #[cfg(feature = "macros")]
    mod differential {
        use super::*;
        use crate::{from_value, json, to_value, Deserialize, Serialize};

        fn value_text(value: &json::Value) -> String {
            json::to_string(value)
        }

        fn gen_value(
            u: &mut arbtest::arbitrary::Unstructured,
            depth: usize,
        ) -> arbtest::arbitrary::Result<json::Value> {
            let max = if depth == 0 { 5 } else { 7 };
            match u.int_in_range(0..=max)? {
                0 => Ok(json::Value::Null),
                1 => Ok(json::Value::Bool(u.arbitrary()?)),
                2 => Ok(json::Value::Number(json::Number::U64(u.arbitrary()?))),
                3 => Ok(json::Value::Number(json::Number::I64(u.arbitrary()?))),
                4 => {
                    let n: f64 = u.arbitrary()?;
                    let finite = if n.is_finite() { n } else { 1.5 };
                    Ok(json::Value::Number(json::Number::F64(finite)))
                }
                5 => {
                    let s: String = u.arbitrary()?;
                    Ok(json::Value::String(s.chars().take(8).collect()))
                }
                6 => {
                    let n = u.int_in_range(0..=4)?;
                    let mut arr = json::Array::new();
                    for _ in 0..n {
                        arr.push(gen_value(u, depth - 1)?);
                    }
                    Ok(json::Value::Array(arr))
                }
                _ => {
                    let n = u.int_in_range(0..=4)?;
                    let mut obj = json::Object::new();
                    for i in 0..n {
                        obj.insert(format!("k{i}"), gen_value(u, depth - 1)?);
                    }
                    Ok(json::Value::Object(obj))
                }
            }
        }

        fn nest_arrays(depth: usize) -> json::Value {
            let mut value = json::Value::Null;
            for _ in 0..depth {
                let mut arr = json::Array::new();
                arr.push(value);
                value = json::Value::Array(arr);
            }
            value
        }

        fn nest_objects(depth: usize) -> json::Value {
            let mut value = json::Value::Number(json::Number::I64(-1));
            for _ in 0..depth {
                let mut obj = json::Object::new();
                obj.insert("k".into(), value);
                value = json::Value::Object(obj);
            }
            value
        }

        #[test]
        fn arbtest_value_matches_tree_path() {
            arbtest::arbtest(|u| {
                let bias = u.arbitrary::<bool>()?;
                let depth = if bias {
                    u.int_in_range(126..=128)?
                } else {
                    u.int_in_range(0..=8)?
                };
                let value = if bias {
                    if u.arbitrary::<bool>()? {
                        nest_arrays(depth)
                    } else {
                        nest_objects(depth)
                    }
                } else {
                    gen_value(u, depth)?
                };
                let direct: json::Value = transcode(&value).unwrap();
                let tree: json::Value = from_value(&to_value(&value)).unwrap();
                assert_eq!(value_text(&direct), value_text(&tree));
                Ok(())
            });
        }

        #[derive(Debug, PartialEq, Deserialize, Serialize)]
        struct Flat {
            name: String,
            n: u64,
            flag: bool,
        }

        #[derive(Debug, Deserialize, Serialize)]
        struct Base {
            kind: String,
            #[mini(flatten)]
            extra: BTreeMap<String, json::Value>,
        }

        #[derive(Debug, PartialEq, Deserialize, Serialize)]
        struct Child {
            kind: String,
            challenge: String,
        }

        fn tree_and_text<T>(source: &impl Serialize) -> (T, T)
        where
            T: Deserialize,
        {
            let tree = from_value(&to_value(source)).unwrap();
            let text = json::from_str(&json::to_string(source)).unwrap();
            (tree, text)
        }

        #[test]
        fn typed_fixtures_match_tree_and_text() {
            let flat = Flat {
                name: "n".into(),
                n: 7,
                flag: true,
            };
            let direct: Flat = transcode(&flat).unwrap();
            let (tree, text) = tree_and_text::<Flat>(&flat);
            assert_eq!(direct, tree);
            assert_eq!(direct, text);

            let mut extra = BTreeMap::new();
            extra.insert("challenge".into(), json::Value::String("abc".into()));
            extra.insert(
                "nested".into(),
                json::from_str(r#"{"z":[1,true]}"#).unwrap(),
            );
            let base = Base {
                kind: "invalid_client".into(),
                extra,
            };
            let direct: Child = transcode(&base).unwrap();
            let (tree, text) = tree_and_text::<Child>(&base);
            assert_eq!(direct, tree);
            assert_eq!(direct, text);
        }

        #[test]
        fn counterexample_depth() {
            let deep = nest_arrays(129);
            assert!(transcode::<json::Value>(&deep).is_err());
            let ok = nest_arrays(128);
            transcode::<json::Value>(&ok).unwrap();
            assert!(transcode::<json::Value>(&nest_objects(129)).is_err());
            transcode::<json::Value>(&nest_objects(128)).unwrap();
        }

        #[test]
        fn counterexample_duplicates_and_key_order() {
            let log: KeyLog = transcode(&DuplicateKeys).unwrap();
            assert_eq!(log.keys, ["z", "a", "z"]);
            let tree = to_value(&DuplicateKeys);
            assert_eq!(json::to_string(&tree), r#"{"a":2,"z":3}"#);
        }

        #[test]
        fn counterexample_nonfinite_floats() {
            let some: Option<f64> = transcode(&f64::NAN).unwrap();
            assert!(some.unwrap().is_nan());
            let via_text: Option<f64> = json::from_str(&json::to_string(&f64::NAN)).unwrap();
            assert_eq!(via_text, None);
        }

        #[test]
        fn counterexample_finite_float_text_path_changes() {
            let n = 1.4000000000000001f64;
            let direct: f64 = transcode(&n).unwrap();
            assert_eq!(direct.to_bits(), n.to_bits());
            let via_text: f64 = json::from_str(&json::to_string(&n)).unwrap();
            assert_eq!(via_text, 1.4);
            assert_ne!(via_text.to_bits(), n.to_bits());
        }
    }
}
