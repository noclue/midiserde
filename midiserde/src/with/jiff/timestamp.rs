//! `jiff::Timestamp` ↔ Unix timestamp (seconds since epoch) as JSON number.
//!
//! Requires the `jiff` feature. Matches
//! `jiff::fmt::serde::timestamp::second::required`: serialization uses
//! [`Timestamp::as_second`], which truncates a fractional instant toward
//! zero, so 1.5 seconds before the epoch is `-1`. (chrono and `time` round
//! down to `-2`.) Deserialization uses [`Timestamp::from_second`].
//!
//! # Usage
//!
//! ```rust
//! use midiserde::{Deserialize, Serialize};
//!
//! #[derive(Deserialize, Serialize)]
//! struct Event {
//!     #[mini(with = "midiserde::with::jiff::timestamp")]
//!     created_at: jiff::Timestamp,
//! }
//! ```
//!
//! JSON: `{"created_at": 1708525800}`

use jiff::Timestamp;
use miniserde::de::Visitor;
use miniserde::ser::Fragment;

use crate::with::wire::{FromUnixSeconds, Place, UnixTag};

/// Deserialization: parses i64 seconds since the Unix epoch into `Timestamp`.
pub fn begin(out: &mut Option<Timestamp>) -> &mut dyn Visitor {
    Place::<Timestamp, UnixTag>::new(out)
}

/// Serialization: outputs `Timestamp` as Unix timestamp (seconds, i64).
pub fn serialize(value: &Timestamp) -> Fragment<'_> {
    Fragment::I64(value.as_second())
}

impl FromUnixSeconds for Timestamp {
    fn from_unix_seconds(seconds: i64) -> miniserde::Result<Self> {
        Timestamp::from_second(seconds).map_err(|_| miniserde::Error)
    }
}
