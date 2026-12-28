//! Explicit plan consumed by the emitter.
//!
//! Derives and `midiserde_codegen` both lower into these types. The emitter
//! does not branch on Cargo features.

use proc_macro2::TokenStream;
use syn::{Generics, Ident, Path, Type, WhereClause};

/// Which trait impls to emit.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum Direction {
    Both,
    Serialize,
    Deserialize,
}

impl Direction {
    pub fn serialize(self) -> bool {
        matches!(self, Direction::Both | Direction::Serialize)
    }

    pub fn deserialize(self) -> bool {
        matches!(self, Direction::Both | Direction::Deserialize)
    }
}

/// One type to implement.
pub struct Plan {
    pub ident: Ident,
    pub generics: Generics,
    /// Bounds for the `Serialize` / `Deserialize` impls, including the caller's
    /// where-clause.
    pub bounded_where: WhereClause,
    /// `bounded_where` plus `'static` bounds for `FlattenDeserialize`.
    pub static_where: WhereClause,
    /// Path of the runtime crate: `midiserde` or `::midiserde`.
    pub krate: Path,
    pub direction: Direction,
    /// Derive expansions keep their historical `#[allow(deprecated)]`.
    pub allow_deprecated: bool,
    /// Identifiers and lifetimes the emitter must not reuse.
    pub reserved: Vec<String>,
    pub body: Body,
}

pub enum Body {
    Struct(StructPlan),
    Enum(EnumPlan),
}

pub struct StructPlan {
    pub fields: Vec<FieldPlan>,
    pub unknown: UnknownFieldsPlan,
    pub contracts: Contracts,
    pub duplicates: Duplicates,
}

/// Extra impls that only the derive macros emit.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum Contracts {
    None,
    DeserializeFlatten,
    SerializeFlatten,
}

/// How a second occurrence of a known key is handled.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum Duplicates {
    /// Derive compatibility: a later successful value replaces the earlier one.
    LastWins,
    /// Builder rule: `Map::key` fails before another visitor is handed out.
    Reject,
}

pub enum UnknownFieldsPlan {
    Ignore,
    Reject,
    Capture(Ident),
}

pub struct FieldPlan {
    pub ident: Ident,
    pub ty: Type,
    pub wire: String,
    pub flatten: bool,
    pub flatten_is_map: bool,
    pub de: Option<DePlan>,
    pub ser: Option<SerPlan>,
}

pub struct DePlan {
    pub slot: DeSlot,
    /// Expression that initializes the slot.
    pub init: TokenStream,
    pub missing: Missing,
    /// `None` when the field is not read (`skip_deserializing`).
    pub reader: Option<Reader>,
}

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum DeSlot {
    /// `Option<T>`.
    Plain,
    /// `Option<Option<T>>`.
    Double,
    /// `Option<Seen<T>>` for optional adapters that collapse null.
    Seen,
}

pub enum Missing {
    /// `take().ok_or(Error)?` — required plain field.
    Error,
    /// `take()` — the slot is already the field type (`Option<T>`).
    Keep,
    /// `take().flatten()` — null and absence both become `None`.
    Flatten,
    /// `take().unwrap_or_else(expr)` — derive default / skip.
    OrElse(TokenStream),
    /// Required adapter: only `Some(Some(t))` succeeds.
    AdapterRequired,
    /// Optional adapter without null collapse. `Some(None)` is an error.
    AdapterOptional,
    /// Optional adapter with null collapse.
    SeenAdapter,
}

pub enum Reader {
    Deserialize,
    /// `path::begin(&mut Option<FieldType>)` — derive `with`, whole field type.
    Adapter(Path),
    /// Reserve `Option<Option<T>>` then `path::begin(inner)`.
    AdapterSeen(Path),
    /// Local visitor: null skips the adapter, other events call `path::begin`.
    AdapterCollapse(Path),
}

pub enum SerPlan {
    Always,
    SkipIf(Path),
    /// Field type is `Option<T>`. `None` writes null unless `omit_none`.
    Optional {
        omit_none: bool,
    },
    AdapterRequired(Path),
    AdapterOptional {
        path: Path,
        omit_none: bool,
    },
    /// Derive flatten field. `skip_if` is `skip_serializing_if`.
    Flatten {
        skip_if: Option<Path>,
    },
    /// Derive `with`: the wrapper borrows the whole struct.
    /// `skip_if` is `skip_serializing_if` and is independent of the adapter.
    DeriveAdapter {
        path: Path,
        skip_if: Option<Path>,
    },
}

pub struct EnumPlan {
    pub variants: Vec<VariantPlan>,
    pub unknown: EnumUnknown,
}

pub struct VariantPlan {
    pub ident: Ident,
    pub wire: String,
}

pub enum EnumUnknown {
    Reject,
    Other(Ident),
}
