//! Midiserde — when mini isn't enough and serde is too much.
//!
//! A companion to [miniserde](https://github.com/dtolnay/miniserde) that adds
//! the attributes and patterns people keep asking for.
//!
//! # Features
//!
//! - **macros** (default: on) — Enables derive macros `Deserialize` and `Serialize`,
//!   re-exported here for convenience. Use `midiserde = { version = "0.1" }`.
//! - **codegen** — re-export of `midiserde_codegen` as `midiserde::codegen` for
//!   build scripts and offline generators. Leave it off in runtime crates.
//! - **base64** — [`with::base64`]: `Vec<u8>` as a standard base64 string.
//! - **jiff** — [`with::jiff`]: `jiff::Timestamp` and `jiff::SignedDuration`.
//! - **time** — [`with::time`]: `time::OffsetDateTime` and `time::Duration`.
//! - **stream** — [`stream`]: streaming JSON serialization into an `http_body::Body`.
//!   Requires Rust 1.85. It does not support `wasm32`.
//! - **blocking** — [`blocking`]: streaming JSON through `std::io::Read`, for
//!   blocking clients and servers. Requires Rust 1.78. It supports `wasm32`.
//! - **ureq** — [`blocking::ureq`]: `ureq` helpers for a JSON request body.
//!   Requires Rust 1.85. It does not support `wasm32`.
//! - **tiny_http** — [`blocking::tiny_http`]: `tiny_http` helpers for a JSON
//!   response. Requires Rust 1.78. It does not support `wasm32`.
//! - **chrono** (deprecated) — `with::{rfc3339, timestamp, time_delta}` for
//!   chrono types. chrono is unmaintained; use `jiff` or `time` instead.
//! - **full** — all wasm-compatible runtime features. Host-side `codegen` stays
//!   off, as do `stream`, `ureq` and `tiny_http`.

#![cfg_attr(docsrs, feature(doc_cfg))]
// Exceptions: `json_stream` and `with::wire`. Test modules use `make_place!`,
// which expands to `unsafe`.
#![cfg_attr(not(test), deny(unsafe_code))]

#[cfg(test)]
extern crate self as midiserde;

// One include. `stream` and `blocking` tests both use these generators, and
// Clippy rejects loading the same file as two modules.
#[cfg(all(
    test,
    any(feature = "stream", feature = "blocking"),
    feature = "macros",
    feature = "base64"
))]
#[path = "../tests/support/stream_fuzz_gen.rs"]
mod stream_fuzz_gen;

// Traits only; macros come from midi-internal to avoid conflict with miniserde's derive macros.
pub use miniserde::de::Deserialize;
pub use miniserde::json;
pub use miniserde::ser::Serialize;

/// Low-level miniserde APIs used by derived and generated implementations.
///
/// Both frontends name traits as `midiserde::Serialize` and
/// `midiserde::Deserialize`, and name visitors, errors, and `make_place!`
/// through this module. That keeps a direct `miniserde` dependency out of
/// downstream crates.
pub mod protocol {
    pub use miniserde::{de, make_place, ser, Error, Result};
}

/// Hooks for the derive macros. Not a stable API.
///
/// Generated code does not call into this module. The derive uses
/// [`__private::derive_default`] so a missing `Option<T>` — including a type alias or a
/// generic parameter instantiated with `Option` — still starts as `Some(None)`.
#[doc(hidden)]
pub mod __private {
    pub fn derive_default<T: miniserde::de::Deserialize>() -> Option<T> {
        <T as miniserde::de::Deserialize>::default()
    }
}

mod transcode;
mod value;
pub use transcode::transcode;
pub use value::{from_value, replay_value_to_visitor, to_value};

#[cfg(feature = "macros")]
pub use midi_internal::{Deserialize, Serialize};

/// Generate `Serialize` and `Deserialize` impls from a build script or offline generator.
///
/// This is a re-export of `midiserde_codegen`. Enable the `codegen` feature in
/// the host crate. Runtime consumers do not need it.
#[cfg(feature = "codegen")]
#[cfg_attr(docsrs, doc(cfg(feature = "codegen")))]
pub use midiserde_codegen as codegen;

#[cfg(all(feature = "stream", target_arch = "wasm32"))]
compile_error!(
    "midiserde's `stream` feature does not support wasm32. Enable it only for other targets."
);

#[cfg(all(feature = "stream", not(target_arch = "wasm32")))]
#[cfg_attr(docsrs, doc(cfg(feature = "stream")))]
pub mod stream;

#[cfg(all(feature = "ureq", target_arch = "wasm32"))]
compile_error!(
    "midiserde's `ureq` feature does not support wasm32. Enable it only for other targets."
);

#[cfg(all(feature = "tiny_http", target_arch = "wasm32"))]
compile_error!(
    "midiserde's `tiny_http` feature does not support wasm32. Enable it only for other targets."
);

#[cfg(any(feature = "stream", feature = "blocking"))]
#[allow(unsafe_code)]
mod json_stream;

#[cfg(feature = "blocking")]
#[cfg_attr(docsrs, doc(cfg(feature = "blocking")))]
pub mod blocking;

pub mod with;

// =============================================================================
// Flatten support traits
// =============================================================================

/// A `de::Map` that produces a typed `T` directly after being driven.
///
/// Each struct that derives `midiserde::Deserialize` automatically implements
/// this trait, enabling it to be used as a `#[mini(flatten)]` field in a parent.
///
/// `accepts_key` lets the parent route JSON keys at parse time instead of
/// buffering them for later replay.
pub trait FlattenMap<T>: miniserde::de::Map {
    /// Returns `true` if this map handles the given JSON key.
    fn accepts_key(&self, k: &str) -> bool;

    /// Produce the deserialized value. Call after `finish()`.
    fn build(&mut self) -> miniserde::Result<T>;
}

/// Types whose fields can be flattened into a parent during deserialization.
///
/// Implemented by:
/// - Structs that derive `Deserialize` (struct flatten; `accepts_key` routes known fields)
/// - `HashMap<String, V>` and `BTreeMap<String, V>` (map flatten; capture unknown keys; `accepts_key` always true)
///
/// Returns `Box<dyn FlattenMap<Self>>` — one heap allocation for the builder.
pub trait FlattenDeserialize: Sized {
    fn create_flatten_map() -> Box<dyn FlattenMap<Self>>;
}

/// Produces a `ser::Map` over this type's fields for flatten serialization.
///
/// Enables a parent to inline this type's key-value pairs instead of nesting
/// them in a sub-object, without going through an intermediate `Value`.
pub trait SerializeMapBuilder {
    fn create_ser_map(&self) -> Box<dyn miniserde::ser::Map + '_>;
}

// HashMap and BTreeMap already implement miniserde::Serialize with streaming
// Fragment::Map; we expose that as SerializeMapBuilder so map flatten can
// stream directly instead of using to_value + buffer.

impl<K, V, H> SerializeMapBuilder for std::collections::HashMap<K, V, H>
where
    K: std::hash::Hash + Eq + ToString,
    V: miniserde::Serialize,
    H: std::hash::BuildHasher,
{
    fn create_ser_map(&self) -> Box<dyn miniserde::ser::Map + '_> {
        match miniserde::Serialize::begin(self) {
            miniserde::ser::Fragment::Map(m) => m,
            _ => unreachable!("HashMap::begin returns Fragment::Map"),
        }
    }
}

impl<K, V> SerializeMapBuilder for std::collections::BTreeMap<K, V>
where
    K: ToString,
    V: miniserde::Serialize,
{
    fn create_ser_map(&self) -> Box<dyn miniserde::ser::Map + '_> {
        match miniserde::Serialize::begin(self) {
            miniserde::ser::Fragment::Map(m) => m,
            _ => unreachable!("BTreeMap::begin returns Fragment::Map"),
        }
    }
}

// =============================================================================
// FlattenMap / FlattenDeserialize for HashMap and BTreeMap (capture unknown keys)
// =============================================================================
//
// Maps accept any key, so `accepts_key` always returns true. This lets the derive
// use the same FlattenMap machinery as struct flatten, simplifying generated code.
//
// Each value is deserialized straight into `V` and buffered, so unknown keys are
// visited once. `build` collects the buffer, so a repeated key keeps its last
// value, like the maps' own `Deserialize` impls. The buffer never names the map
// type, so `H` needs no `'static` bound for the boxed builder.

struct MapFlattenMap<V> {
    entries: std::vec::Vec<(std::string::String, V)>,
    current_key: Option<std::string::String>,
    current_value: Option<V>,
}

impl<V> MapFlattenMap<V> {
    fn new() -> Self {
        Self {
            entries: std::vec::Vec::new(),
            current_key: None,
            current_value: None,
        }
    }

    /// Buffers the previous key's value, once its visitor has filled it.
    fn shift(&mut self) {
        if let (Some(k), Some(v)) = (self.current_key.take(), self.current_value.take()) {
            self.entries.push((k, v));
        }
    }
}

impl<V> miniserde::de::Map for MapFlattenMap<V>
where
    V: miniserde::de::Deserialize,
{
    fn key(&mut self, k: &str) -> miniserde::Result<&mut dyn miniserde::de::Visitor> {
        self.shift();
        self.current_key = Some(k.to_owned());
        Ok(V::begin(&mut self.current_value))
    }

    fn finish(&mut self) -> miniserde::Result<()> {
        self.shift();
        Ok(())
    }
}

impl<M, V> FlattenMap<M> for MapFlattenMap<V>
where
    M: FromIterator<(std::string::String, V)>,
    V: miniserde::de::Deserialize,
{
    fn accepts_key(&self, _k: &str) -> bool {
        true
    }

    fn build(&mut self) -> miniserde::Result<M> {
        self.shift();
        Ok(self.entries.drain(..).collect())
    }
}

impl<V, H> FlattenDeserialize for std::collections::HashMap<std::string::String, V, H>
where
    V: miniserde::de::Deserialize + 'static,
    H: std::hash::BuildHasher + Default,
{
    fn create_flatten_map(
    ) -> Box<dyn FlattenMap<std::collections::HashMap<std::string::String, V, H>>> {
        Box::new(MapFlattenMap::<V>::new())
    }
}

impl<V> FlattenDeserialize for std::collections::BTreeMap<std::string::String, V>
where
    V: miniserde::de::Deserialize + 'static,
{
    fn create_flatten_map(
    ) -> Box<dyn FlattenMap<std::collections::BTreeMap<std::string::String, V>>> {
        Box::new(MapFlattenMap::<V>::new())
    }
}

/// Deref-forwarding wrapper (for example `Shared(Arc::new(value))`).
///
/// `miniserde` implements [`Serialize`] for `&T` and `Box<T>` but not for
/// `Arc<T>` or `Rc<T>`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Shared<P>(pub P);

impl<P> std::ops::Deref for Shared<P>
where
    P: std::ops::Deref,
{
    type Target = P::Target;

    fn deref(&self) -> &P::Target {
        &self.0
    }
}

impl<P> miniserde::Serialize for Shared<P>
where
    P: std::ops::Deref,
    P::Target: miniserde::Serialize,
{
    fn begin(&self) -> miniserde::ser::Fragment<'_> {
        (**self).begin()
    }
}

impl<P> SerializeMapBuilder for Shared<P>
where
    P: std::ops::Deref,
    P::Target: SerializeMapBuilder,
{
    fn create_ser_map(&self) -> Box<dyn miniserde::ser::Map + '_> {
        (**self).create_ser_map()
    }
}
