//! `chrono::TimeDelta` ↔ `[seconds, nanoseconds]` JSON array.
//!
//! Requires the `chrono` feature.
//!
//! **Deprecated since 0.1.2.** chrono is unmaintained
//! ([RUSTSEC-2026-0543](https://rustsec.org/advisories/RUSTSEC-2026-0543.html)).
//! The chrono adapters keep their released JSON format but receive no new
//! features. Use [`with::jiff`](crate::with) or [`with::time`](crate::with)
//! for new code.
//!
//! Serialization writes [`TimeDelta::num_seconds`] and
//! [`TimeDelta::subsec_nanos`], which share the duration's sign: −1.5 seconds
//! is `[-1, -500000000]`.
//!
//! Deserialization accepts two forms:
//!
//! - chrono's serde form, with nanoseconds in `0..=999_999_999` and seconds
//!   rounded down: −1.5 seconds is `[-2, 500000000]`;
//! - the form this module writes, with negative nanoseconds and seconds `<= 0`.
//!
//! Mixed signs (`[1, -500000000]`) are rejected.
//!
//! # Usage
//!
//! ```rust
//! # #![allow(deprecated)]
//! use midiserde::{Deserialize, Serialize};
//!
//! #[derive(Deserialize, Serialize)]
//! struct Config {
//!     #[mini(with = "midiserde::with::time_delta")]
//!     timeout: chrono::TimeDelta,
//! }
//! ```
//!
//! JSON: `{"timeout": [30, 0]}` for 30 seconds

use chrono::TimeDelta;
use miniserde::de::Visitor;
use miniserde::ser::Fragment;

use super::wire::{self, FromSecsNanos, PairTag, Place};

/// Deserialization: parses `[secs, nanos]` array into `TimeDelta`.
pub fn begin(out: &mut Option<TimeDelta>) -> &mut dyn Visitor {
    Place::<TimeDelta, PairTag>::new(out)
}

/// Serialization: outputs `TimeDelta` as `[secs, nanos]` array.
pub fn serialize(value: &TimeDelta) -> Fragment<'_> {
    wire::secs_nanos(value.num_seconds(), value.subsec_nanos())
}

impl FromSecsNanos for TimeDelta {
    fn from_secs_nanos(secs: i64, nanos: i32) -> miniserde::Result<Self> {
        match nanos {
            // chrono's own representation.
            0..=999_999_999 => TimeDelta::new(secs, nanos as u32).ok_or(miniserde::Error),
            // What `serialize` writes for a negative duration with a fraction.
            -999_999_999..=-1 if secs <= 0 => TimeDelta::new(secs, 0)
                .and_then(|whole| whole.checked_add(&TimeDelta::nanoseconds(i64::from(nanos))))
                .ok_or(miniserde::Error),
            _ => Err(miniserde::Error),
        }
    }
}
