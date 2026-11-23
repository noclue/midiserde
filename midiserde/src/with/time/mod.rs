//! Adapters for the [`time`](https://docs.rs/time) crate.
//!
//! Each adapter writes the same JSON as the matching `time` serde support, and
//! parses with `time`'s own parsers:
//!
//! | Adapter | `time` equivalent |
//! |---------|-------------------|
//! | [`rfc3339`] | `time::serde::rfc3339` |
//! | [`timestamp`] | `time::serde::timestamp` |
//! | [`duration`] | `Duration`'s serde impl (without `serde-human-readable`) |
//!
//! Requires the `time` feature (`formatting` and `parsing` are enabled on the
//! dependency).

pub mod duration;
pub mod rfc3339;
pub mod timestamp;
