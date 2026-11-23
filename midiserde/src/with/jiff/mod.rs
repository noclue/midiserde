//! Adapters for [jiff](https://docs.rs/jiff) types.
//!
//! Each adapter writes the same JSON as jiff's own serde support, and parses
//! with jiff's own parsers:
//!
//! | Adapter | jiff equivalent |
//! |---------|-----------------|
//! | [`rfc3339`] | `Timestamp`'s serde impl |
//! | [`timestamp`] | `jiff::fmt::serde::timestamp::second::required` |
//! | [`signed_duration`] | `SignedDuration`'s serde impl |
//!
//! Requires the `jiff` feature. Time zone data is not pulled in: the dependency
//! is built with `default-features = false`.

pub mod rfc3339;
pub mod signed_duration;
pub mod timestamp;
