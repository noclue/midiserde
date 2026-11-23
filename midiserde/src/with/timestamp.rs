//! `chrono::DateTime<Utc>` ↔ Unix timestamp (seconds since epoch) as JSON number.
//!
//! Requires the `chrono` feature.
//!
//! **Deprecated since 0.1.2.** chrono is unmaintained
//! ([RUSTSEC-2026-0543](https://rustsec.org/advisories/RUSTSEC-2026-0543.html)).
//! The chrono adapters keep their released JSON format but receive no new
//! features. Use [`with::jiff`](crate::with) or [`with::time`](crate::with)
//! for new code.
//!
//! Serialization uses [`DateTime::timestamp`], which rounds a fractional
//! instant down (toward −∞), like chrono's `serde::ts_seconds`.
//!
//! # Usage
//!
//! ```rust
//! # #![allow(deprecated)]
//! use midiserde::{Deserialize, Serialize};
//!
//! #[derive(Deserialize, Serialize)]
//! struct Event {
//!     #[mini(with = "midiserde::with::timestamp")]
//!     created_at: chrono::DateTime<chrono::Utc>,
//! }
//! ```
//!
//! JSON: `{"created_at": 1708533000}`

use chrono::{DateTime, Utc};
use miniserde::de::Visitor;
use miniserde::ser::Fragment;

use super::wire::{FromUnixSeconds, Place, UnixTag};

/// Deserialization: parses i64 seconds since Unix epoch into `DateTime<Utc>`.
pub fn begin(out: &mut Option<DateTime<Utc>>) -> &mut dyn Visitor {
    Place::<DateTime<Utc>, UnixTag>::new(out)
}

/// Serialization: outputs `DateTime<Utc>` as Unix timestamp (seconds, i64).
pub fn serialize(value: &DateTime<Utc>) -> Fragment<'_> {
    Fragment::I64(value.timestamp())
}

impl FromUnixSeconds for DateTime<Utc> {
    fn from_unix_seconds(seconds: i64) -> miniserde::Result<Self> {
        DateTime::from_timestamp(seconds, 0).ok_or(miniserde::Error)
    }
}
