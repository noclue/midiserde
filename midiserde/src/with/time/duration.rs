//! `time::Duration` ↔ `[seconds, nanoseconds]` JSON array.
//!
//! Requires the `time` feature. This is the pair `time`'s own serde impl
//! writes (without its `serde-human-readable` feature):
//! [`Duration::whole_seconds`] and [`Duration::subsec_nanoseconds`], which
//! share the duration's sign. `[30, 0]` is 30 seconds and `[-1, -500000000]`
//! is −1.5 seconds.
//!
//! Like `time`, deserialization accepts nanoseconds in
//! `-999_999_999..=999_999_999` and normalizes mixed signs, so
//! `[1, -500000000]` is 0.5 seconds. Larger nanosecond values are rejected.
//!
//! # Usage
//!
//! ```rust
//! use midiserde::{Deserialize, Serialize};
//!
//! #[derive(Deserialize, Serialize)]
//! struct Config {
//!     #[mini(with = "midiserde::with::time::duration")]
//!     timeout: time::Duration,
//! }
//! ```
//!
//! JSON: `{"timeout": [30, 0]}` for 30 seconds

use miniserde::de::Visitor;
use miniserde::ser::Fragment;
use time::Duration;

use crate::with::wire::{self, FromSecsNanos, PairTag, Place};

/// Deserialization: parses `[secs, nanos]` array into `Duration`.
pub fn begin(out: &mut Option<Duration>) -> &mut dyn Visitor {
    Place::<Duration, PairTag>::new(out)
}

/// Serialization: outputs `Duration` as `[secs, nanos]` array.
pub fn serialize(value: &Duration) -> Fragment<'_> {
    wire::secs_nanos(value.whole_seconds(), value.subsec_nanoseconds())
}

impl FromSecsNanos for Duration {
    fn from_secs_nanos(secs: i64, nanos: i32) -> miniserde::Result<Self> {
        if !(-999_999_999..=999_999_999).contains(&nanos) {
            return Err(miniserde::Error);
        }
        // With |nanos| < 1s, `Duration::new` only normalizes mixed signs,
        // which moves `secs` toward zero, so it cannot overflow or panic.
        Ok(Duration::new(secs, nanos))
    }
}
