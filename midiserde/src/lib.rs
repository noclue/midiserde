//! Midiserde — when mini isn't enough and serde is too much.
//!
//! A companion to [miniserde](https://github.com/dtolnay/miniserde) that adds
//! the attributes and patterns people keep asking for.
//!
//! # Features
//!
//! - **macros** (default: off) — Enables derive macros `MidiDeserialize` and `MidiSerialize`,
//!   re-exported here for convenience. Use `midiserde = { version = "0.1", features = ["macros"] }`.

pub use miniserde::{Deserialize, Serialize};
pub use miniserde::json;

mod value;
pub use value::{from_value, replay_value_to_visitor, to_value};

#[cfg(feature = "macros")]
pub use midiserde_macros::{MidiDeserialize, MidiSerialize};

pub mod with;