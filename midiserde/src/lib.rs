//! Midiserde — when mini isn't enough and serde is too much.
//!
//! A companion to [miniserde](https://github.com/dtolnay/miniserde) that adds
//! the attributes and patterns people keep asking for.
//!
//! # Features
//!
//! - **macros** (default: on) — Enables derive macros `Deserialize` and `Serialize`,
//!   re-exported here for convenience. Use `midiserde = { version = "0.1" }`.

// Traits only; macros come from midiserde_macros to avoid conflict with miniserde's derive macros.
pub use miniserde::de::Deserialize;
pub use miniserde::ser::Serialize;
pub use miniserde::json;

mod value;
pub use value::{from_value, replay_value_to_visitor, to_value};

#[cfg(feature = "macros")]
pub use midiserde_macros::{Deserialize, Serialize};

pub mod with;