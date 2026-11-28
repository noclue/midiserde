//! Structure-aware property tests for the streaming serializer.
//!
//! Run: `cargo test -p midiserde --features full --test reqwest_fuzz`
//! Soak: `ARBTEST_BUDGET_MS=2000 cargo test -p midiserde --features full --test reqwest_fuzz`

#![cfg(all(feature = "reqwest", feature = "macros", feature = "base64"))]

use std::collections::{BTreeMap, HashMap, VecDeque};
use std::pin::Pin;
use std::task::{Context, Poll, Waker};

use arbitrary::{Arbitrary, Unstructured};
use http_body::Body as _;
use miniserde::json::{Array, Number, Object, Value};
use miniserde::ser::{Fragment, Map, Seq, Serialize};
use midiserde::reqwest::{serialized_len, BodySerializer, JsonBody, StreamError};
use midiserde::{json, SendSerialize};
use serde_json::Value as JsonValue;

const TINY_BUFFERS: [usize; 16] = [1, 2, 3, 5, 6, 7, 19, 20, 21, 23, 24, 25, 31, 32, 33, 64];
const LONG_BUFFERS: [usize; 4] = [64, 512, 4096, 32768];

#[derive(Clone, Copy, Debug)]
enum Sched {
    Fifo,
    Lifo,
    Interleaved,
}

#[derive(Clone, Debug)]
enum FuzzValue {
    Null,
    Bool(bool),
    U64(u64),
    I64(i64),
    F64(f64),
    Str(String),
    Array(Vec<FuzzValue>),
    Map(Vec<(String, FuzzValue)>),
}

impl Serialize for FuzzValue {
    fn begin(&self) -> Fragment<'_> {
        match self {
            FuzzValue::Null => Fragment::Null,
            FuzzValue::Bool(value) => Fragment::Bool(*value),
            FuzzValue::U64(value) => Fragment::U64(*value),
            FuzzValue::I64(value) => Fragment::I64(*value),
            FuzzValue::F64(value) => Fragment::F64(*value),
            FuzzValue::Str(value) => Fragment::Str(std::borrow::Cow::Borrowed(value)),
            FuzzValue::Array(items) => Fragment::Seq(Box::new(SliceSeq { items, idx: 0 })),
            FuzzValue::Map(entries) => Fragment::Map(Box::new(SliceMap { entries, idx: 0 })),
        }
    }
}

/// Serialization only borrows this value. Iterators hold no `!Send` state.
unsafe impl SendSerialize for FuzzValue {}

struct SliceSeq<'a> {
    items: &'a [FuzzValue],
    idx: usize,
}

impl Seq for SliceSeq<'_> {
    fn next(&mut self) -> Option<&dyn Serialize> {
        let item = self.items.get(self.idx)?;
        self.idx += 1;
        Some(item)
    }
}

struct SliceMap<'a> {
    entries: &'a [(String, FuzzValue)],
    idx: usize,
}

impl Map for SliceMap<'_> {
    fn next(&mut self) -> Option<(std::borrow::Cow<'_, str>, &dyn Serialize)> {
        let (key, value) = self.entries.get(self.idx)?;
        self.idx += 1;
        Some((std::borrow::Cow::Borrowed(key), value))
    }
}

fn arb_string(u: &mut Unstructured<'_>, max: usize) -> arbitrary::Result<String> {
    let n = u.int_in_range(0..=max)?;
    let mut out = String::new();
    for _ in 0..n {
        match u.int_in_range(0..=5)? {
            0 => out.push(u.int_in_range(b'a'..=b'z')? as char),
            1 => out.push(u.int_in_range(0u8..=0x1f)? as char),
            2 => out.push('"'),
            3 => out.push('\\'),
            4 => out.push('\n'),
            _ => out.push(if u.arbitrary()? { '🦀' } else { '€' }),
        }
    }
    Ok(out)
}

fn arb_value(u: &mut Unstructured<'_>, depth: u8) -> arbitrary::Result<FuzzValue> {
    let max_tag = if depth >= 8 { 5 } else { 7 };
    match u.int_in_range(0..=max_tag)? {
        0 => Ok(FuzzValue::Null),
        1 => Ok(FuzzValue::Bool(u.arbitrary()?)),
        2 => Ok(FuzzValue::U64(u.arbitrary()?)),
        3 => Ok(FuzzValue::I64(u.arbitrary()?)),
        4 => Ok(FuzzValue::F64(u.arbitrary()?)),
        5 => Ok(FuzzValue::Str(arb_string(u, 24)?)),
        6 => {
            let n = u.int_in_range(0..=2)?;
            let mut items = Vec::with_capacity(n);
            for _ in 0..n {
                items.push(arb_value(u, depth + 1)?);
            }
            Ok(FuzzValue::Array(items))
        }
        _ => {
            let n = u.int_in_range(0..=2)?;
            let mut entries = Vec::with_capacity(n);
            for _ in 0..n {
                entries.push((arb_string(u, 8)?, arb_value(u, depth + 1)?));
            }
            Ok(FuzzValue::Map(entries))
        }
    }
}

impl<'a> Arbitrary<'a> for FuzzValue {
    fn arbitrary(u: &mut Unstructured<'a>) -> arbitrary::Result<Self> {
        arb_value(u, 0)
    }
}

fn arb_short(u: &mut Unstructured<'_>) -> arbitrary::Result<String> {
    arb_string(u, 16)
}

fn arb_opt_string(u: &mut Unstructured<'_>) -> arbitrary::Result<Option<String>> {
    if u.arbitrary()? {
        Ok(Some(arb_string(u, 12)?))
    } else {
        Ok(None)
    }
}

fn arb_bytes(u: &mut Unstructured<'_>) -> arbitrary::Result<Vec<u8>> {
    let n = u.int_in_range(0..=24)?;
    let mut bytes = vec![0u8; n];
    u.fill_buffer(&mut bytes)?;
    Ok(bytes)
}

fn arb_btree(u: &mut Unstructured<'_>) -> arbitrary::Result<BTreeMap<String, i32>> {
    let n = u.int_in_range(0..=3)?;
    let mut map = BTreeMap::new();
    for _ in 0..n {
        map.insert(arb_string(u, 6)?, u.arbitrary()?);
    }
    Ok(map)
}

fn arb_hash(u: &mut Unstructured<'_>) -> arbitrary::Result<HashMap<String, i32>> {
    let n = u.int_in_range(0..=3)?;
    let mut map = HashMap::with_capacity(n);
    for _ in 0..n {
        map.insert(arb_string(u, 6)?, u.arbitrary()?);
    }
    Ok(map)
}

#[derive(Clone, Debug, midiserde::Serialize, Arbitrary)]
enum Tag {
    A,
    B,
    C,
}

#[derive(Clone, Debug, midiserde::Serialize, Arbitrary)]
#[mini(stream)]
struct Extra {
    left: i32,
    #[arbitrary(with = arb_short)]
    right: String,
}

#[derive(Clone, Debug, midiserde::Serialize, Arbitrary)]
#[mini(stream)]
struct Doc {
    #[mini(rename = "id")]
    ident: u32,
    #[mini(skip_serializing_if = "Option::is_none")]
    #[arbitrary(with = arb_opt_string)]
    nick: Option<String>,
    #[mini(with = "midiserde::with::base64")]
    #[arbitrary(with = arb_bytes)]
    blob: Vec<u8>,
    #[mini(flatten)]
    extra: Extra,
    #[mini(flatten)]
    #[arbitrary(with = arb_btree)]
    ordered: BTreeMap<String, i32>,
    #[mini(flatten)]
    #[arbitrary(with = arb_hash)]
    hashed: HashMap<String, i32>,
    flag: Option<bool>,
    pair: (u8, u8),
    tag: Tag,
    value: FuzzValue,
}

// `Waker::noop` is 1.85. These tests build only with `reqwest`, which needs it.
#[allow(clippy::incompatible_msrv)]
fn poll_frame<T>(
    body: &mut JsonBody<T>,
) -> Poll<Option<Result<http_body::Frame<bytes::Bytes>, StreamError>>>
where
    T: SendSerialize + Send + Sync,
{
    let waker = Waker::noop();
    let mut cx = Context::from_waker(waker);
    Pin::new(&mut *body).poll_frame(&mut cx)
}

fn release(held: &mut VecDeque<bytes::Bytes>, sched: Sched, tick: &mut usize) {
    match sched {
        Sched::Fifo => {
            held.pop_front();
        }
        Sched::Lifo => {
            held.pop_back();
        }
        Sched::Interleaved => {
            if *tick % 2 == 0 {
                held.pop_front();
            } else {
                held.pop_back();
            }
            *tick += 1;
        }
    }
}

fn drive<T>(
    body: &mut JsonBody<T>,
    buffer_size: usize,
    buffer_count: usize,
    sched: Sched,
) -> Vec<u8>
where
    T: SendSerialize + Send + Sync,
{
    let mut out = Vec::new();
    let mut held = VecDeque::new();
    let mut tick = 0usize;
    loop {
        if !body.is_end_stream() && held.len() == buffer_count {
            match poll_frame(body) {
                Poll::Pending => {}
                other => panic!("expected Pending while {buffer_count} frames are held, got {other:?}"),
            }
            release(&mut held, sched, &mut tick);
        }
        match poll_frame(body) {
            Poll::Pending => panic!(
                "Pending while only {} of {buffer_count} buffers are held",
                held.len()
            ),
            Poll::Ready(None) => {
                assert!(!out.is_empty(), "json body produced no bytes");
                break;
            }
            Poll::Ready(Some(Err(err))) => panic!("stream error: {err}"),
            Poll::Ready(Some(Ok(frame))) => {
                let bytes = frame.into_data().expect("data frame");
                assert!(!bytes.is_empty(), "empty frame");
                let finished = body.is_end_stream();
                if !finished {
                    assert_eq!(
                        bytes.len(),
                        buffer_size,
                        "non-final frame len {} != {buffer_size}",
                        bytes.len()
                    );
                }
                out.extend_from_slice(&bytes);
                held.push_back(bytes);
                if finished {
                    assert!(
                        matches!(poll_frame(body), Poll::Ready(None)),
                        "the frame that finishes the value is the last poll that yields data"
                    );
                    break;
                }
            }
        }
    }
    drop(held);
    out
}

fn check<T>(value: T, buffer_size: usize, buffer_count: usize, sched: Sched, sized: bool)
where
    T: Serialize + SendSerialize + Send + Sync + 'static,
{
    let expected = json::to_string(&value);
    assert_eq!(serialized_len(&value), expected.len() as u64);
    let ser = BodySerializer::builder()
        .buffer_count(buffer_count)
        .buffer_size(buffer_size)
        .build();
    let mut body = if sized {
        ser.to_sized_http_body(value)
    } else {
        ser.to_http_body(value)
    };
    let got = drive(&mut body, buffer_size, buffer_count, sched);
    assert_eq!(got, expected.as_bytes());
    serde_json::from_slice::<JsonValue>(&got).unwrap_or_else(|err| {
        panic!("serde_json rejected the stream ({err}): {}", String::from_utf8_lossy(&got))
    });
}

fn controls() -> String {
    let mut out = String::new();
    for b in 0u8..=0x1f {
        out.push(b as char);
    }
    out.push('"');
    out.push('\\');
    out.push('\n');
    out.push('🦀');
    out.push('€');
    out
}

fn nested_array(depth: usize) -> Value {
    let mut value = Value::Number(Number::U64(0));
    for _ in 0..depth {
        let mut array = Array::new();
        array.push(value);
        value = Value::Array(array);
    }
    value
}

fn nested_object(depth: usize) -> Value {
    let mut value = Value::Number(Number::U64(1));
    for i in 0..depth {
        let mut object = Object::new();
        let key = if i % 2 == 0 { "a" } else { "b" };
        let _ = object.insert(key.to_owned(), value);
        value = Value::Object(object);
    }
    value
}

fn long_text(len: usize) -> String {
    let pattern = "a\"\\\n\u{0001}🦀";
    let mut out = String::new();
    while out.len() + pattern.len() <= len {
        out.push_str(pattern);
    }
    while out.len() < len {
        out.push('a');
    }
    out
}

fn sample_doc() -> Doc {
    let mut ordered = BTreeMap::new();
    ordered.insert("m".into(), 1);
    let mut hashed = HashMap::new();
    hashed.insert("h".into(), 2);
    Doc {
        ident: 7,
        nick: Some("ada".into()),
        blob: b"Hello".to_vec(),
        extra: Extra {
            left: -3,
            right: "z".into(),
        },
        ordered,
        hashed,
        flag: None,
        pair: (1, 2),
        tag: Tag::B,
        value: FuzzValue::Map(vec![
            ("z".into(), FuzzValue::U64(1)),
            ("a".into(), FuzzValue::Str("🦀".into())),
        ]),
    }
}

#[test]
fn tiny_buffers_cover_boundaries() {
    let inputs = [
        FuzzValue::U64(0),
        FuzzValue::Null,
        FuzzValue::Str(String::new()),
        FuzzValue::Str("hi".into()),
        FuzzValue::Str(controls()),
        FuzzValue::Str("🦀€".into()),
        FuzzValue::Array(Vec::new()),
        FuzzValue::Map(Vec::new()),
        FuzzValue::Array(vec![FuzzValue::Bool(true), FuzzValue::I64(-2)]),
    ];
    for buffer_size in TINY_BUFFERS {
        for value in &inputs {
            check(value.clone(), buffer_size, 1, Sched::Fifo, false);
            check(value.clone(), buffer_size, 1, Sched::Fifo, true);
        }
        check(sample_doc(), buffer_size, 2, Sched::Lifo, buffer_size % 2 == 0);
    }
}

#[test]
fn deep_containers_at_one_byte_frames() {
    for sized in [false, true] {
        check(nested_array(64), 1, 1, Sched::Fifo, sized);
        check(nested_object(64), 1, 2, Sched::Lifo, sized);
    }
}

#[test]
fn schedules_and_pool_sizes() {
    let value = FuzzValue::Str(controls().repeat(8));
    for buffer_count in 1..=4 {
        for sched in [Sched::Fifo, Sched::Lifo, Sched::Interleaved] {
            for sized in [false, true] {
                check(value.clone(), 1, buffer_count, sched, sized);
                check(value.clone(), 64, buffer_count, sched, sized);
            }
        }
    }
}

#[test]
fn long_strings_use_large_buffers() {
    for buffer_size in LONG_BUFFERS {
        let text = long_text(100 * 1024);
        check(FuzzValue::Str(text.clone()), buffer_size, 2, Sched::Fifo, false);
        check(
            FuzzValue::Map(vec![("k".into(), FuzzValue::Str(text))]),
            buffer_size,
            2,
            Sched::Lifo,
            true,
        );
        check(
            FuzzValue::Map(vec![(long_text(100 * 1024), FuzzValue::Null)]),
            buffer_size,
            1,
            Sched::Interleaved,
            false,
        );
    }
    for buffer_size in [4096usize, 32768] {
        let text = long_text(1024 * 1024);
        check(FuzzValue::Str(text.clone()), buffer_size, 2, Sched::Fifo, true);
        check(
            FuzzValue::Map(vec![(text, FuzzValue::U64(1))]),
            buffer_size,
            4,
            Sched::Interleaved,
            false,
        );
    }
}

#[test]
fn arbtest_pairs_shape_with_buffer_size() {
    // Do not call `.budget()`: `ARBTEST_BUDGET_MS` must be able to extend the run.
    arbtest::arbtest(|u| {
        let buffer_count = u.int_in_range(1..=4)?;
        let sized = u.arbitrary::<bool>()?;
        let sched = match u.int_in_range(0..=2)? {
            0 => Sched::Fifo,
            1 => Sched::Lifo,
            _ => Sched::Interleaved,
        };
        match u.int_in_range(0..=2)? {
            0 => {
                let doc: Doc = u.arbitrary()?;
                let buffer_size = *u.choose(&TINY_BUFFERS)?;
                check(doc, buffer_size, buffer_count, sched, sized);
            }
            1 => {
                let text = arb_string(u, 64)?;
                let buffer_size = *u.choose(&TINY_BUFFERS)?;
                check(FuzzValue::Str(text), buffer_size, buffer_count, sched, sized);
            }
            _ => {
                let len = u.int_in_range(1024..=8192)?;
                let text = long_text(len);
                let buffer_size = *u.choose(&LONG_BUFFERS)?;
                if u.arbitrary::<bool>()? {
                    check(FuzzValue::Str(text), buffer_size, buffer_count, sched, sized);
                } else {
                    check(
                        FuzzValue::Map(vec![(text, FuzzValue::Null)]),
                        buffer_size,
                        buffer_count,
                        sched,
                        sized,
                    );
                }
            }
        }
        Ok(())
    });
}
