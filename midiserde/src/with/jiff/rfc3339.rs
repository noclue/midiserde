//! `jiff::Timestamp` ↔ RFC 3339 string (e.g. `"2024-02-21T14:30:00Z"`).
//!
//! Requires the `jiff` feature. Matches `Timestamp`'s serde impl:
//!
//! - Serialization uses `Timestamp`'s `Display`, which writes UTC with a `Z`
//!   suffix and only as many fractional digits as needed
//!   (`"2024-02-21T14:30:00.5Z"`). Years outside `0000..=9999` use a signed
//!   six-digit year: `Timestamp::MIN` is `"-009999-01-02T01:59:59Z"`.
//! - Deserialization uses `Timestamp`'s `FromStr`, jiff's Temporal / RFC 9557
//!   parser. It requires an offset and converts it to UTC, and is more lenient
//!   than strict RFC 3339: it also accepts a space separator, omitted seconds,
//!   offsets with seconds, signed six-digit years, and a trailing
//!   `[time-zone]` annotation. A leap second is stored as `23:59:59`.
//!
//! # Usage
//!
//! ```rust
//! use midiserde::{Deserialize, Serialize};
//!
//! #[derive(Deserialize, Serialize)]
//! struct Event {
//!     #[mini(with = "midiserde::with::jiff::rfc3339")]
//!     created_at: jiff::Timestamp,
//! }
//! ```

use jiff::Timestamp;
use miniserde::de::Visitor;
use miniserde::ser::Fragment;

use crate::with::wire::{Place, StrTag};

/// Deserialization: parses a timestamp string into `Timestamp`.
pub fn begin(out: &mut Option<Timestamp>) -> &mut dyn Visitor {
    Place::<Timestamp, StrTag>::new(out)
}

/// Serialization: formats `Timestamp` with its `Display` impl.
pub fn serialize(value: &Timestamp) -> Fragment<'_> {
    Fragment::Str(std::borrow::Cow::Owned(value.to_string()))
}

impl Visitor for Place<Timestamp, StrTag> {
    fn string(&mut self, s: &str) -> miniserde::Result<()> {
        self.out = Some(s.parse().map_err(|_| miniserde::Error)?);
        Ok(())
    }
}
