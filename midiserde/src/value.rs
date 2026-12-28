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

use crate::transcode::{drive, transcode, MAX_DEPTH};
use miniserde::de::Visitor;
use miniserde::json::Value;
use miniserde::{Deserialize, Result, Serialize};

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
    transcode(value)
}

/// Serialize a type into a `miniserde::json::Value`.
///
/// This is the miniserde equivalent of `serde_json::to_value`.
///
/// Numbers are stored as parsing the JSON text would store them: a non-negative
/// integer is `Number::U64`, whatever its Rust type.
///
/// # Errors
///
/// Returns an error if `value` has more than 128 nested sequences and maps, as
/// in [`transcode`](crate::transcode()). [`from_value`] has the same limit.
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
/// let value = to_value(&config)?;
/// // Round-trip: Value → JSON string → compare
/// assert_eq!(json::to_string(&value), r#"{"name":"api","port":8080}"#);
/// # Ok::<(), miniserde::Error>(())
/// ```
pub fn to_value<T: Serialize>(value: &T) -> Result<Value> {
    transcode(value)
}
