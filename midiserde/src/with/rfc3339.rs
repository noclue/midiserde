//! `chrono::DateTime<Utc>` ↔ RFC 3339 string (e.g. `"2024-02-21T14:30:00Z"`).
//!
//! Requires the `chrono` feature.
//!
//! **Deprecated since 0.1.2.** chrono is unmaintained
//! ([RUSTSEC-2026-0543](https://rustsec.org/advisories/RUSTSEC-2026-0543.html)).
//! The chrono adapters keep their released JSON format but receive no new
//! features. Use [`with::jiff`](crate::with) or [`with::time`](crate::with)
//! for new code.
//!
//! Serialization uses [`DateTime::to_rfc3339`], which writes UTC as `+00:00`
//! (`"2024-02-21T14:30:00+00:00"`). Deserialization uses
//! [`DateTime::parse_from_rfc3339`] and converts the offset to UTC.
//!
//! # Usage
//!
//! ```rust
//! # #![allow(deprecated)]
//! use midiserde::{Deserialize, Serialize};
//!
//! #[derive(Deserialize, Serialize)]
//! struct Event {
//!     #[mini(with = "midiserde::with::rfc3339")]
//!     created_at: chrono::DateTime<chrono::Utc>,
//! }
//! ```

use chrono::{DateTime, Utc};
use miniserde::de::Visitor;
use miniserde::ser::Fragment;

use super::wire::{Place, StrTag};

/// Deserialization: parses RFC 3339 string into `DateTime<Utc>`.
pub fn begin(out: &mut Option<DateTime<Utc>>) -> &mut dyn Visitor {
    Place::<DateTime<Utc>, StrTag>::new(out)
}

/// Serialization: formats `DateTime<Utc>` as RFC 3339 string.
pub fn serialize(value: &DateTime<Utc>) -> Fragment<'_> {
    Fragment::Str(std::borrow::Cow::Owned(value.to_rfc3339()))
}

impl Visitor for Place<DateTime<Utc>, StrTag> {
    fn string(&mut self, s: &str) -> miniserde::Result<()> {
        let dt = DateTime::parse_from_rfc3339(s).map_err(|_| miniserde::Error)?;
        self.out = Some(dt.with_timezone(&Utc));
        Ok(())
    }
}
