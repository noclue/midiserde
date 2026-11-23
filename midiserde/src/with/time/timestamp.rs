//! `time::OffsetDateTime` ↔ Unix timestamp (seconds since epoch) as JSON number.
//!
//! Requires the `time` feature. Matches `time::serde::timestamp`: serialization
//! uses [`OffsetDateTime::unix_timestamp`], which rounds a fractional instant
//! down (toward −∞), and deserialization uses
//! [`OffsetDateTime::from_unix_timestamp`], which returns a UTC value.
//!
//! # Usage
//!
//! ```rust
//! use midiserde::{Deserialize, Serialize};
//!
//! #[derive(Deserialize, Serialize)]
//! struct Event {
//!     #[mini(with = "midiserde::with::time::timestamp")]
//!     created_at: time::OffsetDateTime,
//! }
//! ```
//!
//! JSON: `{"created_at": 1708525800}`

use miniserde::de::Visitor;
use miniserde::ser::Fragment;
use time::OffsetDateTime;

use crate::with::wire::{FromUnixSeconds, Place, UnixTag};

/// Deserialization: parses i64 seconds since the Unix epoch into `OffsetDateTime`.
pub fn begin(out: &mut Option<OffsetDateTime>) -> &mut dyn Visitor {
    Place::<OffsetDateTime, UnixTag>::new(out)
}

/// Serialization: outputs `OffsetDateTime` as Unix timestamp (seconds, i64).
pub fn serialize(value: &OffsetDateTime) -> Fragment<'_> {
    Fragment::I64(value.unix_timestamp())
}

impl FromUnixSeconds for OffsetDateTime {
    fn from_unix_seconds(seconds: i64) -> miniserde::Result<Self> {
        OffsetDateTime::from_unix_timestamp(seconds).map_err(|_| miniserde::Error)
    }
}
