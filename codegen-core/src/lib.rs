//! Shared emitter for midiserde derive macros and `midiserde_codegen`.
//!
//! Callers lower a type into a [`Plan`]. [`emit`] prints the `Serialize` and
//! `Deserialize` implementations. The crate does not depend on the runtime and
//! does not format the tokens.

#![allow(clippy::too_many_lines)]

mod emit;
mod generics;
mod names;
mod plan;

pub use emit::emit;
pub use generics::with_lifetime_bound;
pub use names::{reserve_generics, reserve_path, reserve_type, rust_identity};
pub use plan::*;
