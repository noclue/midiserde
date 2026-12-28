//! Conversion between Rust types and `miniserde::json::Value`.
//!
//! Miniserde doesn't provide `from_value` or `to_value` out of the box. This module fills that gap.
//!
//! # Two-stage deserialization
//!
//! Sometimes you need to parse JSON into an untyped `Value` first, then deserialize
//! to a concrete type. For example:
//!
//! - **Extra fields capture**: Store unknown JSON fields as `Value`, then deserialize
//!   to a known type when you have more context (e.g. a discriminator).
//! - **Polymorphic buffers**: When the discriminator isn't first in the JSON, buffer
//!   the whole object as `Value`, then replay into the correct type once known.
//! - **Conditional deserialization**: Inspect or transform the `Value` before
//!   committing to a specific Rust type.
//!
//! # Example
//!
//! ```
//! use midiserde::{json, Deserialize, from_value};
//!
//! #[derive(Deserialize)]
//! struct Dog {
//!     name: String,
//!     breed: String,
//! }
//!
//! // Stage 1: Parse JSON string → Value
//! let json_str = r#"{"name": "Rex", "breed": "Golden Retriever"}"#;
//! let value: miniserde::json::Value = json::from_str(json_str)?;
//!
//! // Stage 2: Deserialize Value → concrete type
//! let dog: Dog = from_value(&value)?;
//! assert_eq!(dog.name, "Rex");
//! # Ok::<(), miniserde::Error>(())
//! ```

use crate::transcode::{drive, MAX_DEPTH};
use miniserde::de::Visitor;
use miniserde::json::{Array, Number, Object, Value};
use miniserde::ser::{Fragment, Map, Seq};
use miniserde::{Deserialize, Error, Result, Serialize};

/// Containers [`to_value`] accepts at once. Higher than `transcode`'s limit
/// because `to_value` cannot return an error. `tests/value_stack.rs` checks the
/// stack this needs.
const TO_VALUE_MAX_DEPTH: usize = 1024;

/// Replay a captured `Value` to a Visitor.
///
/// This effectively "deserializes" the `Value` into whatever the Visitor expects.
/// The Visitor receives the same call sequence it would get from the normal JSON
/// deserializer.
///
/// # Errors
///
/// More than 128 nested arrays and objects is an error, as in
/// [`transcode`](crate::transcode()).
pub fn replay_value_to_visitor(value: &Value, visitor: &mut dyn Visitor) -> Result<()> {
    // `drive` routes a non-negative `Number::I64` to `nonnegative`, which
    // unsigned visitors need.
    drive(value.begin(), visitor, MAX_DEPTH)
}

/// Deserialize a type from a `miniserde::json::Value`.
///
/// This is the miniserde equivalent of `serde_json::from_value`.
///
/// # Errors
///
/// Returns an error if the value does not match `T`, or if it has more than 128
/// nested arrays and objects. [`json::from_str`](crate::json::from_str) has no
/// such limit, so a `Value` it accepted can still fail here.
///
/// # Example
///
/// ```
/// use midiserde::{json, Deserialize, from_value};
///
/// #[derive(Deserialize)]
/// struct Config {
///     name: String,
///     port: u16,
/// }
///
/// let value: miniserde::json::Value = json::from_str(r#"{"name": "api", "port": 8080}"#)?;
/// let config: Config = from_value(&value)?;
/// # Ok::<(), miniserde::Error>(())
/// ```
pub fn from_value<T: Deserialize>(value: &Value) -> Result<T> {
    let mut out: Option<T> = None;
    let visitor = T::begin(&mut out);
    replay_value_to_visitor(value, visitor)?;
    out.ok_or(Error)
}

/// Serialize a type into a `miniserde::json::Value`.
///
/// This is the miniserde equivalent of `serde_json::to_value`.
///
/// # Panics
///
/// Panics if `value` has more than 1024 nested sequences and maps. For data of
/// unknown depth, use [`transcode::<Value>`](crate::transcode()), which returns
/// an error above 128 instead. [`from_value`] also stops at 128, so it rejects
/// the deepest values this function can build.
///
/// # Example
///
/// ```
/// use midiserde::{json, Serialize, to_value};
///
/// #[derive(Serialize)]
/// struct Config {
///     name: String,
///     port: u16,
/// }
///
/// let config = Config { name: "api".into(), port: 8080 };
/// let value = to_value(&config);
/// // Round-trip: Value → JSON string → compare
/// assert_eq!(json::to_string(&value), r#"{"name":"api","port":8080}"#);
/// ```
pub fn to_value<T: Serialize>(value: &T) -> Value {
    fragment_to_value(value.begin(), TO_VALUE_MAX_DEPTH)
}

/// Convert a `miniserde::ser::Fragment` to a `miniserde::json::Value`.
/// Recursive; `depth_left` is the remaining container budget.
///
/// Numbers keep the variant the fragment used: a signed integer is stored as
/// `Number::I64` even when it is non-negative. `replay_value_to_visitor`
/// routes those by sign, so they deserialize into unsigned types too.
fn fragment_to_value(fragment: Fragment<'_>, depth_left: usize) -> Value {
    match fragment {
        Fragment::Null => Value::Null,
        Fragment::Bool(b) => Value::Bool(b),
        Fragment::Str(s) => Value::String(s.into_owned()),
        Fragment::U64(n) => Value::Number(Number::U64(n)),
        Fragment::I64(n) => Value::Number(Number::I64(n)),
        Fragment::F64(n) => Value::Number(Number::F64(n)),
        Fragment::Seq(seq) => seq_to_value(seq, enter(depth_left)),
        Fragment::Map(map) => map_to_value(map, enter(depth_left)),
    }
}

// Separate functions keep the stack frame of each level small.
fn seq_to_value(mut seq: Box<dyn Seq + '_>, depth_left: usize) -> Value {
    let mut arr = Array::new();
    while let Some(elem) = seq.next() {
        arr.push(fragment_to_value(elem.begin(), depth_left));
    }
    Value::Array(arr)
}

fn map_to_value(mut map: Box<dyn Map + '_>, depth_left: usize) -> Value {
    let mut obj = Object::new();
    while let Some((k, v)) = map.next() {
        obj.insert(k.into_owned(), fragment_to_value(v.begin(), depth_left));
    }
    Value::Object(obj)
}

fn enter(depth_left: usize) -> usize {
    match depth_left.checked_sub(1) {
        Some(depth_left) => depth_left,
        None => panic!("to_value: more than {TO_VALUE_MAX_DEPTH} nested containers"),
    }
}
