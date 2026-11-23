//! Plumbing shared by the `with` adapters.
//!
//! This module only moves values between miniserde and the adapters. It does
//! not define any date or time format: each adapter delegates parsing,
//! formatting, and validation to its own crate.

use std::marker::PhantomData;

#[cfg(any(feature = "chrono", feature = "jiff", feature = "time"))]
use miniserde::de::Visitor;
#[cfg(any(feature = "chrono", feature = "time"))]
use miniserde::de::{Deserialize, Seq};
#[cfg(any(feature = "chrono", feature = "time"))]
use miniserde::ser::{Fragment, Seq as SerSeq};

/// `Option<T>` viewed as a visitor.
///
/// `Tag` keeps distinct `Visitor` impls for the same `T` (a string, a Unix
/// second, or a duration pair) from colliding. It is zero-sized, so the
/// layout matches `Option<T>`.
#[repr(transparent)]
pub(super) struct Place<T, Tag> {
    pub(super) out: Option<T>,
    tag: PhantomData<Tag>,
}

impl<T, Tag> Place<T, Tag> {
    pub(super) fn new(out: &mut Option<T>) -> &mut Self {
        // SAFETY: `Place<T, Tag>` is `#[repr(transparent)]` over `Option<T>`;
        // `PhantomData<Tag>` is a zero-sized, align-1 field, so the layout is
        // identical and the returned borrow has the same lifetime as `out`.
        unsafe { &mut *std::ptr::addr_of_mut!(*out).cast::<Self>() }
    }
}

/// A string-valued adapter. Each adapter writes its own `Visitor` impl.
pub(super) enum StrTag {}

/// A Unix timestamp in whole seconds, as a JSON integer.
#[cfg(any(feature = "chrono", feature = "jiff", feature = "time"))]
pub(super) enum UnixTag {}

#[cfg(any(feature = "chrono", feature = "jiff", feature = "time"))]
pub(super) trait FromUnixSeconds: Sized {
    fn from_unix_seconds(seconds: i64) -> miniserde::Result<Self>;
}

#[cfg(any(feature = "chrono", feature = "jiff", feature = "time"))]
impl<T: FromUnixSeconds> Visitor for Place<T, UnixTag> {
    fn negative(&mut self, n: i64) -> miniserde::Result<()> {
        self.out = Some(T::from_unix_seconds(n)?);
        Ok(())
    }

    fn nonnegative(&mut self, n: u64) -> miniserde::Result<()> {
        // A u64 above i64::MAX is out of range for every supported crate.
        let n = i64::try_from(n).map_err(|_| miniserde::Error)?;
        self.out = Some(T::from_unix_seconds(n)?);
        Ok(())
    }
}

/// A `[seconds, nanoseconds]` JSON array of two integers.
#[cfg(any(feature = "chrono", feature = "time"))]
pub(super) enum PairTag {}

/// Builds a duration from a `[seconds, nanoseconds]` pair.
///
/// The pair visitor only checks that there are exactly two integers and that
/// `nanos` fits in `i32`. Sign and range rules belong to each implementation,
/// because chrono and `time` use different pairs.
#[cfg(any(feature = "chrono", feature = "time"))]
pub(super) trait FromSecsNanos: Sized {
    fn from_secs_nanos(secs: i64, nanos: i32) -> miniserde::Result<Self>;
}

#[cfg(any(feature = "chrono", feature = "time"))]
impl<T: FromSecsNanos> Visitor for Place<T, PairTag> {
    fn seq(&mut self) -> miniserde::Result<Box<dyn Seq + '_>> {
        Ok(Box::new(PairVisitor {
            out: &mut self.out,
            elements: [None, None],
            index: 0,
        }))
    }
}

#[cfg(any(feature = "chrono", feature = "time"))]
struct PairVisitor<'a, T> {
    out: &'a mut Option<T>,
    elements: [Option<i64>; 2],
    index: usize,
}

#[cfg(any(feature = "chrono", feature = "time"))]
impl<T: FromSecsNanos> Seq for PairVisitor<'_, T> {
    fn element(&mut self) -> miniserde::Result<&mut dyn Visitor> {
        let slot = self.elements.get_mut(self.index).ok_or(miniserde::Error)?;
        self.index += 1;
        Ok(Deserialize::begin(slot))
    }

    fn finish(&mut self) -> miniserde::Result<()> {
        let secs = self.elements[0].ok_or(miniserde::Error)?;
        let nanos = self.elements[1].ok_or(miniserde::Error)?;
        let nanos = i32::try_from(nanos).map_err(|_| miniserde::Error)?;
        *self.out = Some(T::from_secs_nanos(secs, nanos)?);
        Ok(())
    }
}

#[cfg(any(feature = "chrono", feature = "time"))]
struct I64Pair {
    values: [i64; 2],
    index: usize,
}

#[cfg(any(feature = "chrono", feature = "time"))]
impl SerSeq for I64Pair {
    fn next(&mut self) -> Option<&dyn miniserde::Serialize> {
        let value = self.values.get(self.index)?;
        self.index += 1;
        Some(value)
    }
}

/// Serializes `[secs, nanos]`.
#[cfg(any(feature = "chrono", feature = "time"))]
pub(super) fn secs_nanos(secs: i64, nanos: i32) -> Fragment<'static> {
    Fragment::Seq(Box::new(I64Pair {
        values: [secs, i64::from(nanos)],
        index: 0,
    }))
}
