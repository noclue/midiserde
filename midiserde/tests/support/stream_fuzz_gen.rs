//! Shared generators for the streaming fuzz tests.
//!
//! The library includes this file once. The integration tests include it
//! again, in their own crate. Some items are used by only one of those.
#![allow(dead_code)]

use std::collections::{BTreeMap, HashMap};

use arbitrary::{Arbitrary, Unstructured};
use miniserde::json::{Array, Number, Object, Value};
use miniserde::ser::{Fragment, Map, Seq, Serialize};

pub const TINY_BUFFERS: [usize; 16] = [1, 2, 3, 5, 6, 7, 19, 20, 21, 23, 24, 25, 31, 32, 33, 64];
pub const LONG_BUFFERS: [usize; 4] = [64, 512, 4096, 32768];
#[derive(Clone, Copy, Debug)]
pub enum Sched {
    Fifo,
    Lifo,
    Interleaved,
}

#[derive(Clone, Debug)]
pub enum FuzzValue {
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

pub fn arb_string(u: &mut Unstructured<'_>, max: usize) -> arbitrary::Result<String> {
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
pub enum Tag {
    A,
    B,
    C,
}

#[derive(Clone, Debug, midiserde::Serialize, Arbitrary)]
pub struct Extra {
    left: i32,
    #[arbitrary(with = arb_short)]
    right: String,
}

#[derive(Clone, Debug, midiserde::Serialize, Arbitrary)]
pub struct Doc {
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

pub fn controls() -> String {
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

pub fn nested_array(depth: usize) -> Value {
    let mut value = Value::Number(Number::U64(0));
    for _ in 0..depth {
        let mut array = Array::new();
        array.push(value);
        value = Value::Array(array);
    }
    value
}

pub fn nested_object(depth: usize) -> Value {
    let mut value = Value::Number(Number::U64(1));
    for i in 0..depth {
        let mut object = Object::new();
        let key = if i % 2 == 0 { "a" } else { "b" };
        let _ = object.insert(key.to_owned(), value);
        value = Value::Object(object);
    }
    value
}

pub fn long_text(len: usize) -> String {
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

pub fn sample_doc() -> Doc {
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
