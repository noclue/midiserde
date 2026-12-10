//! Streams a [`Serialize`](miniserde::Serialize) value as JSON through
//! [`std::io::Read`].
//!
//! [`JsonReader`] borrows the value and serializes it on the caller's thread,
//! into the buffer passed to [`Read::read`](std::io::Read::read). It starts no
//! threads and does not require `Send` or `'static`. [`to_reader`] has no
//! length. [`to_sized_reader`] walks the value once up front so a transport
//! can set `Content-Length`.
//!
//! Requires the `blocking` feature and Rust 1.78. It supports `wasm32`.
//!
//! The [`ureq`] and [`tiny_http`] modules are thin helpers around this reader.
//! Any other `Read` consumer can use the reader directly.
//!
//! # The value must not change while it is written
//!
//! A reader assumes two things about its value. Breaking either is a bug in
//! the caller.
//!
//! - **It does not change while the body is written.** A stream walks the
//!   value for as long as the transfer lasts. A value with interior mutability
//!   that another thread changes can produce JSON that mixes two states, and
//!   nothing detects that. Stream an immutable snapshot. The reader borrows
//!   the value, so Rust already forbids changes except through interior
//!   mutability.
//! - **Serializing it again produces the same bytes.** A sized reader walks
//!   the value once for the length and once to stream it. A `Serialize` that
//!   reads the clock, draws random numbers or reruns a query breaks this, and
//!   so do `skip_serializing_if` and `with` adapters whose answers change.
//!
//! If a sized reader's second pass has a different length, [`Read::read`](std::io::Read::read)
//! returns [`ErrorKind::InvalidData`](std::io::ErrorKind::InvalidData) carrying
//! a [`LengthMismatch`], instead of the bytes that would make a wrong body
//! look complete. The error is the same struct the async body uses. Callers
//! get it back with `err.get_ref().and_then(|e| e.downcast_ref::<LengthMismatch>())`.
//! It is reported as an error, not a panic, so one bad value fails one
//! transfer and not the process. A change that keeps the same length is not
//! detected, and a reader from [`to_reader`], which walks the value once,
//! checks nothing.
//!
//! # Panics
//!
//! A panic in `Serialize` during [`Read::read`](std::io::Read::read) unwinds
//! through `read` to the caller. The reader is then poisoned: every later
//! `read` returns an error, including `read(&mut [])`, because an unpoisoned
//! reader would look like a clean end of file and the body would be silently
//! truncated. [`JsonReader`] is not [`UnwindSafe`](std::panic::UnwindSafe).
//!
//! [`JsonReader::sized`] and [`to_sized_reader`] run `Serialize` inside the
//! constructor. A panic there leaves the constructor before anything is sent.
//!
//! # Threads
//!
//! Serialization and `Drop` run on the caller's thread, as they do for
//! [`json::to_string`](miniserde::json::to_string). The reader is not [`Send`]:
//! it holds iterators that `Serialize` builds, and those may be `!Send`.
//!
//! ```
//! use midiserde::blocking::to_reader;
//! use std::io::Read;
//!
//! let value = vec![1_u32, 2, 3];
//! let mut reader = to_reader(&value);
//! let mut json = Vec::new();
//! reader.read_to_end(&mut json).unwrap();
//! assert_eq!(json, b"[1,2,3]");
//! ```

#![deny(unsafe_code)]

use std::fmt;
use std::io::{self, ErrorKind, Read};

use miniserde::ser::Serialize;

use crate::json_stream::ser::SerializerState;

pub use crate::json_stream::{serialized_len, LengthMismatch};

#[cfg(all(feature = "ureq", not(target_arch = "wasm32")))]
#[cfg_attr(docsrs, doc(cfg(feature = "ureq")))]
pub mod ureq;

#[cfg(all(feature = "tiny_http", not(target_arch = "wasm32")))]
#[cfg_attr(docsrs, doc(cfg(feature = "tiny_http")))]
pub mod tiny_http;

#[cfg(test)]
mod tests;

/// Streams the JSON for a borrowed value through [`std::io::Read`].
///
/// Construct it with [`JsonReader::new`], [`JsonReader::sized`], [`to_reader`]
/// or [`to_sized_reader`]. The buffer size is whatever the caller passes to
/// [`Read::read`](std::io::Read::read). The reader allocates no output buffer
/// of its own.
///
/// `JsonReader` is not [`Send`] and not [`UnwindSafe`](std::panic::UnwindSafe).
/// It holds `&dyn Serialize` and the iterators `Serialize` builds, which may
/// be neither. See the [module docs](self) for the value contract and for what
/// a panic does.
pub struct JsonReader<'a> {
    state: SerializerState<'a>,
    expected: Option<u64>,
    emitted: u64,
    status: Status,
}

enum Status {
    Streaming,
    Finished,
    Failed(LengthMismatch),
    Poisoned,
}

impl<'a> JsonReader<'a> {
    /// A reader with no length. The value is not walked until the first
    /// [`Read::read`](std::io::Read::read) that is given a non-empty buffer.
    ///
    /// `T: Sized` because the reader stores `&dyn Serialize`, and `&T` coerces
    /// to that only when `T` is sized. A caller holding `s: &str`, a slice or
    /// `&dyn Serialize` passes `to_reader(&s)`.
    pub fn new<T: Serialize>(value: &'a T) -> Self {
        Self::from_state(SerializerState::new(value), None)
    }

    /// A reader whose [`content_length`](Self::content_length) is the JSON
    /// byte length.
    ///
    /// This walks `value` once before returning. A panic in that pass leaves
    /// this function before a body is sent. The streaming pass walks it again,
    /// and [`Read::read`](std::io::Read::read) returns [`LengthMismatch`] if
    /// that pass has a different length. See
    /// [the value contract](crate::blocking#the-value-must-not-change-while-it-is-written).
    pub fn sized<T: Serialize>(value: &'a T) -> Self {
        let expected = serialized_len(value);
        Self::from_state(SerializerState::new(value), Some(expected))
    }

    fn from_state(state: SerializerState<'a>, expected: Option<u64>) -> Self {
        Self {
            state,
            expected,
            emitted: 0,
            status: Status::Streaming,
        }
    }

    /// Total length of a sized reader, in bytes.
    ///
    /// [`None`] for a reader from [`JsonReader::new`] or [`to_reader`]. The
    /// length does not change as bytes are read.
    pub fn content_length(&self) -> Option<u64> {
        self.expected
    }
}

impl fmt::Debug for JsonReader<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let status = match self.status {
            Status::Streaming => "streaming",
            Status::Finished => "finished",
            Status::Failed(_) => "failed",
            Status::Poisoned => "poisoned",
        };
        f.debug_struct("JsonReader")
            .field("expected", &self.expected)
            .field("emitted", &self.emitted)
            .field("status", &status)
            .finish_non_exhaustive()
    }
}

impl Read for JsonReader<'_> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        match &self.status {
            Status::Finished => return Ok(0),
            Status::Failed(mismatch) => return Err(invalid_data(mismatch.clone())),
            Status::Poisoned => {
                return Err(io::Error::other(
                    "JSON serializer panicked earlier; the body is incomplete",
                ));
            }
            Status::Streaming => {}
        }
        if buf.is_empty() {
            return Ok(0);
        }

        let limit = match self.expected {
            Some(expected) => {
                let remaining = expected.saturating_sub(self.emitted);
                (buf.len() as u64).min(remaining) as usize
            }
            None => buf.len(),
        };

        // Set before user code runs. A panic skips the restore below, so the
        // next read cannot look like end of file.
        self.status = Status::Poisoned;
        let n = self.state.fill_slice(&mut buf[..limit]);
        let finished = self.state.is_finished();

        if let Some(expected) = self.expected {
            let produced = self.emitted + n as u64;
            if produced == expected && finished {
                self.emitted = produced;
                self.status = Status::Finished;
                return Ok(n);
            }
            if produced > expected || (produced == expected && !finished) {
                let actual = if produced == expected {
                    expected + 1
                } else {
                    produced
                };
                let mismatch = LengthMismatch { expected, actual };
                self.status = Status::Failed(mismatch.clone());
                return Err(invalid_data(mismatch));
            }
            if finished && produced < expected {
                let mismatch = LengthMismatch {
                    expected,
                    actual: produced,
                };
                self.status = Status::Failed(mismatch.clone());
                return Err(invalid_data(mismatch));
            }
            self.emitted = produced;
            self.status = Status::Streaming;
            return Ok(n);
        }

        self.emitted += n as u64;
        self.status = if finished {
            Status::Finished
        } else {
            Status::Streaming
        };
        Ok(n)
    }
}

fn invalid_data(mismatch: LengthMismatch) -> io::Error {
    io::Error::new(ErrorKind::InvalidData, mismatch)
}

/// A [`JsonReader`] with no length.
///
/// See [`JsonReader::new`].
pub fn to_reader<T: Serialize>(value: &T) -> JsonReader<'_> {
    JsonReader::new(value)
}

/// A [`JsonReader`] with a [`content_length`](JsonReader::content_length).
///
/// This walks `value` once before returning. A panic in that pass leaves this
/// function before a body is sent. See [`JsonReader::sized`].
pub fn to_sized_reader<T: Serialize>(value: &T) -> JsonReader<'_> {
    JsonReader::sized(value)
}
