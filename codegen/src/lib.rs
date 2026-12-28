//! Generate `Serialize` and `Deserialize` implementations for types you already declare.
//!
//! The crate is a library for build scripts and offline generators. It does not
//! parse a schema. Pass Rust names, JSON keys, and field rules; it returns
//! ordinary Rust source.
//!
//! Most users enable `midiserde`'s `codegen` feature and import
//! `midiserde::codegen`. Depend on this crate directly when a host tool should
//! not compile the runtime.
//!
//! ```
//! use midiserde_codegen::{Field, Object};
//!
//! let code = Object::new("Row")
//!     .field(Field::required("id", "u64").rename("rowId"))
//!     .field(Field::optional("note", "String").omit_none())
//!     .build()
//!     .unwrap();
//! assert!(code.as_str().contains("rowId"));
//! ```

mod check;
mod diag;
mod model;
mod render;

pub use diag::{Diagnostic, Diagnostics, Origin, Site};
pub use midi_codegen_core::Direction;
pub use model::{Field, Object, StringEnum, Unknown, UnknownFields};

use std::fmt;
use std::io::Write;

/// One formatted impl block, including its header comment.
#[derive(Clone, PartialEq, Eq)]
pub struct Generated {
    pub(crate) source: String,
}

impl Generated {
    pub fn as_str(&self) -> &str {
        &self.source
    }

    pub fn write_to(&self, out: &mut impl Write) -> std::io::Result<()> {
        out.write_all(self.source.as_bytes())
    }
}

impl fmt::Display for Generated {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.source)
    }
}

impl fmt::Debug for Generated {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Generated")
            .field("source", &self.source)
            .finish()
    }
}
