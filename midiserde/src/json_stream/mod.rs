//! Resumable JSON serializer shared by the `stream` and `blocking` modules.

#![deny(unsafe_code)]

use std::fmt;

pub(crate) mod ser;

/// A sized body or reader produced a different number of bytes than its
/// [`serialized_len`] pass.
///
/// The value changed while it was written, or did not serialize to the same
/// bytes twice. Both break the value contract of the integration that reported
/// this error. `actual` is never equal to `expected`.
///
/// `non_exhaustive`, so a later field does not break field access or a
/// pattern that ends in `..`.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct LengthMismatch {
    /// Byte count from the [`serialized_len`] pass.
    pub expected: u64,
    /// Bytes produced when the mismatch was found. Below `expected`: the
    /// output was short, and this is its full length. Above `expected`: the
    /// output was long, and this is a lower bound.
    ///
    /// The count includes the bytes held back at the end and never sent, so
    /// it is not how many bytes the peer received.
    pub actual: u64,
}

impl LengthMismatch {
    /// `true` when the second pass was longer than the length pass.
    pub fn is_too_long(&self) -> bool {
        self.actual > self.expected
    }
}

impl fmt::Display for LengthMismatch {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let produced = if self.is_too_long() {
            "produced at least"
        } else {
            "produced"
        };
        write!(
            f,
            "JSON stream length mismatch: expected {expected} bytes, {produced} {actual}; \
             the value must not change while its body is written and must \
             serialize to the same bytes every time",
            expected = self.expected,
            actual = self.actual,
        )
    }
}

impl std::error::Error for LengthMismatch {}

/// UTF-8 byte length of the JSON `value` serializes to.
///
/// Allocates no output buffer. The only heap traffic is the serializer's
/// nesting stack.
pub fn serialized_len<T>(value: &T) -> u64
where
    T: ?Sized + miniserde::Serialize,
{
    ser::serialized_len(value)
}
