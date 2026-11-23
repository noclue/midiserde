//! `jiff::SignedDuration` ↔ ISO 8601 duration string (e.g. `"PT1.5S"`).
//!
//! Requires the `jiff` feature. Matches `SignedDuration`'s serde impl:
//!
//! - Serialization uses `SignedDuration`'s `Display`, an ISO 8601 duration
//!   with hours, minutes, and seconds: 30 seconds is `"PT30S"`, −1.5 seconds
//!   is `"-PT1.5S"`, and 25 hours is `"PT25H"`.
//! - Deserialization uses `SignedDuration`'s `FromStr`, which accepts that
//!   ISO 8601 form (case-insensitively) and jiff's "friendly" form, such as
//!   `"1s 500ms"` or `"1.5s"`. Units of days or larger (`"P1D"`) are rejected
//!   because their length is not fixed.
//!
//! # Usage
//!
//! ```rust
//! use midiserde::{Deserialize, Serialize};
//!
//! #[derive(Deserialize, Serialize)]
//! struct Config {
//!     #[mini(with = "midiserde::with::jiff::signed_duration")]
//!     timeout: jiff::SignedDuration,
//! }
//! ```
//!
//! JSON: `{"timeout": "PT30S"}` for 30 seconds

use jiff::SignedDuration;
use miniserde::de::Visitor;
use miniserde::ser::Fragment;

use crate::with::wire::{Place, StrTag};

/// Deserialization: parses a duration string into `SignedDuration`.
pub fn begin(out: &mut Option<SignedDuration>) -> &mut dyn Visitor {
    Place::<SignedDuration, StrTag>::new(out)
}

/// Serialization: formats `SignedDuration` with its `Display` impl.
pub fn serialize(value: &SignedDuration) -> Fragment<'_> {
    Fragment::Str(std::borrow::Cow::Owned(value.to_string()))
}

impl Visitor for Place<SignedDuration, StrTag> {
    fn string(&mut self, s: &str) -> miniserde::Result<()> {
        self.out = Some(s.parse().map_err(|_| miniserde::Error)?);
        Ok(())
    }
}
