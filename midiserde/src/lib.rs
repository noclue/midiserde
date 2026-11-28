//! Midiserde — when mini isn't enough and serde is too much.
//!
//! A companion to [miniserde](https://github.com/dtolnay/miniserde) that adds
//! the attributes and patterns people keep asking for.
//!
//! # Features
//!
//! - **macros** (default: on) — Enables derive macros `Deserialize` and `Serialize`,
//!   re-exported here for convenience. Use `midiserde = { version = "0.1" }`.
//! - **base64** — [`with::base64`]: `Vec<u8>` as a standard base64 string.
//! - **jiff** — [`with::jiff`]: `jiff::Timestamp` and `jiff::SignedDuration`.
//! - **reqwest** — [`reqwest`]: streaming JSON serialization for `reqwest::Body`.
//! - **time** — [`with::time`]: `time::OffsetDateTime` and `time::Duration`.
//! - **chrono** (deprecated) — `with::{rfc3339, timestamp, time_delta}` for
//!   chrono types. chrono is unmaintained; use `jiff` or `time` instead.
//! - **full** — all of the above.
//!
//! # `#[mini(with)]` adapters
//!
//! A scalar fragment from a `with` adapter (`null`, a boolean, a string, or a
//! number) is serialized as the adapter returned it. A sequence or a map is
//! collected into an owned tree first. That happens on [`json::to_string`] and
//! on a streaming body, including in crates that never enable `reqwest`. The
//! adapter's iterator is dropped before serialization continues, so `!Send`
//! state inside it stays on the calling thread, and map key order and
//! duplicate keys are kept. The walk covers the whole tree and has no depth
//! limit. Adapters that return only scalars allocate nothing extra.

#![cfg_attr(docsrs, feature(doc_cfg))]

// Traits only; macros come from midi-internal to avoid conflict with miniserde's derive macros.
pub use miniserde::de::Deserialize;
pub use miniserde::json;
pub use miniserde::ser::Serialize;

mod value;
pub use value::{from_value, replay_value_to_visitor, to_value};

#[cfg(feature = "macros")]
pub use midi_internal::{Deserialize, Serialize};

#[cfg(feature = "reqwest")]
#[cfg_attr(docsrs, doc(cfg(feature = "reqwest")))]
pub mod reqwest;

pub mod with;

// =============================================================================
// SendSerialize
// =============================================================================

/// Marker trait for [`miniserde::Serialize`] types whose serialization state is
/// safe to send across threads when `Self: Sync`.
///
/// Derived structs opt in with `#[mini(stream)]`. A field that contains the
/// struct itself is accepted. Two structs that contain each other need a
/// manual `unsafe impl` instead of the attribute. Derived fieldless enums
/// implement this without the attribute. A flattened field also requires
/// [`SendFlatten`].
///
/// # Safety
///
/// When `Self: Sync`:
///
/// 1. Calling [`miniserde::Serialize::begin`] and (if `Self: SerializeMapBuilder`)
///    [`SerializeMapBuilder::create_ser_map`] must never store `!Send` state
///    (such as `Rc` or `MutexGuard`) inside any returned [`Fragment::Seq`] or
///    [`Fragment::Map`] / `Box<dyn Map>`.
/// 2. Any [`Cow::Borrowed`] string in [`Fragment::Str`] or map keys must borrow
///    from `self` or `'static` memory (never thread-local storage).
/// 3. Every nested `&dyn miniserde::Serialize` yielded by any reachable `Seq`
///    or `Map` iterator must refer to `Sync` data (so `&dyn Serialize` is
///    `Send`) and must itself uphold `SendSerialize`'s contract.
///
/// [`Fragment::Seq`]: miniserde::ser::Fragment::Seq
/// [`Fragment::Map`]: miniserde::ser::Fragment::Map
/// [`Fragment::Str`]: miniserde::ser::Fragment::Str
/// [`Cow::Borrowed`]: std::borrow::Cow::Borrowed
#[diagnostic::on_unimplemented(
    message = "`{Self}` is not proven safe to stream across threads (`midiserde::SendSerialize`)",
    label = "`{Self}` does not implement `midiserde::SendSerialize`",
    note = "derive `midiserde::Serialize` and mark structs `#[mini(stream)]` (serialized fields must implement `SendSerialize`; flattened fields must implement `SendFlatten`), wrap `Arc<T>` in `midiserde::Shared(...)`, or—after verifying `Serialize::begin` and `create_ser_map` hold no `!Send` state or TLS borrows—wrap in `unsafe {{ midiserde::AssertSend::new(...) }}`"
)]
pub unsafe trait SendSerialize: miniserde::Serialize {}

macro_rules! send_serialize_primitive {
    ($($ty:ty),* $(,)?) => {$(
        unsafe impl SendSerialize for $ty {}
    )*};
}

send_serialize_primitive!(
    (), bool, u8, u16, u32, u64, usize, i8, i16, i32, i64, isize, f32, f64, str, String,
);

unsafe impl<T> SendSerialize for &T where T: ?Sized + SendSerialize + Sync {}

unsafe impl<T> SendSerialize for std::boxed::Box<T> where T: ?Sized + SendSerialize + Sync {}

unsafe impl<T> SendSerialize for std::borrow::Cow<'_, T> where
    T: ?Sized + std::borrow::ToOwned + SendSerialize + Sync
{
}

unsafe impl<T> SendSerialize for Option<T> where T: SendSerialize + Sync {}

unsafe impl<T> SendSerialize for [T] where T: SendSerialize + Sync {}

unsafe impl<T, const N: usize> SendSerialize for [T; N] where T: SendSerialize + Sync {}

unsafe impl<T> SendSerialize for Vec<T> where T: SendSerialize + Sync {}

unsafe impl<A, B> SendSerialize for (A, B)
where
    A: SendSerialize + Sync,
    B: SendSerialize + Sync,
{
}

unsafe impl<K, V, H> SendSerialize for std::collections::HashMap<K, V, H>
where
    K: std::hash::Hash + Eq + std::string::ToString + Sync,
    V: SendSerialize + Sync,
    H: std::hash::BuildHasher,
{
}

unsafe impl<K, V> SendSerialize for std::collections::BTreeMap<K, V>
where
    K: std::string::ToString + Sync,
    V: SendSerialize + Sync,
{
}

unsafe impl SendSerialize for miniserde::json::Value {}
unsafe impl SendSerialize for miniserde::json::Number {}
unsafe impl SendSerialize for miniserde::json::Array {}
unsafe impl SendSerialize for miniserde::json::Object {}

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
    type Target = P;

    fn deref(&self) -> &P {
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

unsafe impl<P> SendSerialize for Shared<P>
where
    P: std::ops::Deref,
    P::Target: SendSerialize + Sync,
{
}

/// Escape hatch for foreign types that only implement upstream
/// [`miniserde::Serialize`] (which does not emit [`SendSerialize`]).
///
/// Intentionally does not implement [`Default`], which would bypass
/// [`AssertSend::new`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct AssertSend<T>(T);

impl<T> AssertSend<T> {
    /// # Safety
    ///
    /// Caller guarantees `T` upholds [`SendSerialize`]'s full contract.
    /// Flattening `T` also requires [`SendFlatten`], which this wrapper
    /// implements: `create_ser_map` must meet that contract too.
    pub const unsafe fn new(value: T) -> Self {
        Self(value)
    }

    pub fn into_inner(self) -> T {
        self.0
    }
}

impl<T> std::ops::Deref for AssertSend<T> {
    type Target = T;

    fn deref(&self) -> &T {
        &self.0
    }
}

impl<T> std::ops::DerefMut for AssertSend<T> {
    fn deref_mut(&mut self) -> &mut T {
        &mut self.0
    }
}

impl<T> miniserde::Serialize for AssertSend<T>
where
    T: miniserde::Serialize,
{
    fn begin(&self) -> miniserde::ser::Fragment<'_> {
        self.0.begin()
    }
}

impl<T> SerializeMapBuilder for AssertSend<T>
where
    T: SerializeMapBuilder,
{
    fn create_ser_map(&self) -> Box<dyn miniserde::ser::Map + '_> {
        self.0.create_ser_map()
    }
}

unsafe impl<T> SendSerialize for AssertSend<T> where T: miniserde::Serialize {}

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

/// Marker for a [`SerializeMapBuilder`] whose map is safe to send when `Self: Sync`.
///
/// [`SerializeMapBuilder`] is safe to implement, including on a derived enum or
/// on `Box<T>` and `&T` before those impls existed here. A flattened field
/// therefore requires this marker. It is implemented for derived
/// `#[mini(stream)]` structs, for `HashMap` and `BTreeMap`, and for wrappers
/// that forward to those types. Implementing it any other way is `unsafe`.
///
/// # Safety
///
/// [`SerializeMapBuilder::create_ser_map`] must uphold [`SendSerialize`]'s contract.
pub unsafe trait SendFlatten: SerializeMapBuilder + SendSerialize {}

impl<T> SerializeMapBuilder for &T
where
    T: SerializeMapBuilder + ?Sized,
{
    fn create_ser_map(&self) -> Box<dyn miniserde::ser::Map + '_> {
        (**self).create_ser_map()
    }
}

impl<T> SerializeMapBuilder for Box<T>
where
    T: SerializeMapBuilder + ?Sized,
{
    fn create_ser_map(&self) -> Box<dyn miniserde::ser::Map + '_> {
        (**self).create_ser_map()
    }
}

unsafe impl<T> SendFlatten for &T where T: SendFlatten + Sync + ?Sized {}

unsafe impl<T> SendFlatten for Box<T> where T: SendFlatten + Sync + ?Sized {}

unsafe impl<P> SendFlatten for Shared<P>
where
    P: std::ops::Deref,
    P::Target: SendFlatten + Sync,
{
}

unsafe impl<T> SendFlatten for AssertSend<T> where T: SerializeMapBuilder + miniserde::Serialize {}

unsafe impl<K, V, H> SendFlatten for std::collections::HashMap<K, V, H>
where
    K: std::hash::Hash + Eq + ToString + Sync,
    V: SendSerialize + Sync,
    H: std::hash::BuildHasher,
{
}

unsafe impl<K, V> SendFlatten for std::collections::BTreeMap<K, V>
where
    K: ToString + Sync,
    V: SendSerialize + Sync,
{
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

/// Helpers used by `#[derive(Serialize)]`. Not covered by semver.
#[doc(hidden)]
pub mod __private {
    use miniserde::ser::{Fragment, Map, Seq, Serialize};
    use std::borrow::Cow;

    enum OwnedValue {
        Null,
        Bool(bool),
        Str(String),
        U64(u64),
        I64(i64),
        F64(f64),
        Seq(Vec<OwnedValue>),
        Map(Vec<(String, OwnedValue)>),
    }

    impl Serialize for OwnedValue {
        fn begin(&self) -> Fragment<'_> {
            match self {
                OwnedValue::Null => Fragment::Null,
                OwnedValue::Bool(b) => Fragment::Bool(*b),
                OwnedValue::Str(s) => Fragment::Str(Cow::Borrowed(s)),
                OwnedValue::U64(n) => Fragment::U64(*n),
                OwnedValue::I64(n) => Fragment::I64(*n),
                OwnedValue::F64(n) => Fragment::F64(*n),
                OwnedValue::Seq(items) => Fragment::Seq(Box::new(BorrowedSeq { items, idx: 0 })),
                OwnedValue::Map(entries) => {
                    Fragment::Map(Box::new(BorrowedMap { entries, idx: 0 }))
                }
            }
        }
    }

    struct BorrowedSeq<'a> {
        items: &'a [OwnedValue],
        idx: usize,
    }

    impl Seq for BorrowedSeq<'_> {
        fn next(&mut self) -> Option<&dyn Serialize> {
            let item = self.items.get(self.idx)?;
            self.idx += 1;
            Some(item)
        }
    }

    struct BorrowedMap<'a> {
        entries: &'a [(String, OwnedValue)],
        idx: usize,
    }

    impl Map for BorrowedMap<'_> {
        fn next(&mut self) -> Option<(Cow<'_, str>, &dyn Serialize)> {
            let (key, value) = self.entries.get(self.idx)?;
            self.idx += 1;
            Some((Cow::Borrowed(key), value))
        }
    }

    /// Owning iterator returned for a `#[mini(with)]` sequence.
    ///
    /// The adapter's original iterator is drained and dropped before
    /// [`sanitize_fragment`] returns, so `!Send` state inside that iterator
    /// never escapes the calling thread.
    struct OwnedSeq {
        items: Vec<OwnedValue>,
        idx: usize,
    }

    impl Seq for OwnedSeq {
        fn next(&mut self) -> Option<&dyn Serialize> {
            let item = self.items.get(self.idx)?;
            self.idx += 1;
            Some(item)
        }
    }

    struct OwnedMap {
        entries: Vec<(String, OwnedValue)>,
        idx: usize,
    }

    impl Map for OwnedMap {
        fn next(&mut self) -> Option<(Cow<'_, str>, &dyn Serialize)> {
            let (key, value) = self.entries.get(self.idx)?;
            self.idx += 1;
            Some((Cow::Borrowed(key.as_str()), value))
        }
    }

    /// Pass scalar fragments through and eagerly collect sequences and maps.
    ///
    /// Called for every `#[mini(with)]` field, whether or not `reqwest` is
    /// enabled. `Null`, `Bool`, `Str`, `U64`, `I64`, and `F64` are returned
    /// unchanged. A borrowed string must borrow from the field or `'static`
    /// memory. `Seq` and `Map` are drained on the calling thread into an owned
    /// tree that preserves map key order and duplicate keys. Nested containers
    /// are collected the same way, with no depth limit.
    pub fn sanitize_fragment(fragment: Fragment<'_>) -> Fragment<'_> {
        match fragment {
            Fragment::Null => Fragment::Null,
            Fragment::Bool(b) => Fragment::Bool(b),
            Fragment::Str(s) => Fragment::Str(s),
            Fragment::U64(n) => Fragment::U64(n),
            Fragment::I64(n) => Fragment::I64(n),
            Fragment::F64(n) => Fragment::F64(n),
            Fragment::Seq(seq) => Fragment::Seq(Box::new(OwnedSeq {
                items: collect_seq(seq),
                idx: 0,
            })),
            Fragment::Map(map) => Fragment::Map(Box::new(OwnedMap {
                entries: collect_map(map),
                idx: 0,
            })),
        }
    }

    fn collect_seq(mut seq: Box<dyn Seq + '_>) -> Vec<OwnedValue> {
        let mut items = Vec::new();
        while let Some(elem) = seq.next() {
            items.push(owned_from_serialize(elem));
        }
        items
    }

    fn collect_map(mut map: Box<dyn Map + '_>) -> Vec<(String, OwnedValue)> {
        let mut entries = Vec::new();
        while let Some((key, value)) = map.next() {
            entries.push((key.into_owned(), owned_from_serialize(value)));
        }
        entries
    }

    fn owned_from_serialize(value: &dyn Serialize) -> OwnedValue {
        owned_from_fragment(value.begin())
    }

    fn owned_from_fragment(fragment: Fragment<'_>) -> OwnedValue {
        match fragment {
            Fragment::Null => OwnedValue::Null,
            Fragment::Bool(b) => OwnedValue::Bool(b),
            Fragment::Str(s) => OwnedValue::Str(s.into_owned()),
            Fragment::U64(n) => OwnedValue::U64(n),
            Fragment::I64(n) => OwnedValue::I64(n),
            Fragment::F64(n) => OwnedValue::F64(n),
            Fragment::Seq(seq) => OwnedValue::Seq(collect_seq(seq)),
            Fragment::Map(map) => OwnedValue::Map(collect_map(map)),
        }
    }
}
