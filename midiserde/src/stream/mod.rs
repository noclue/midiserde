//! Streams a [`Serialize`](miniserde::Serialize) value as JSON into an
//! [`http_body::Body`], in fixed-size chunks, while the transport sends them.
//! Each body keeps at most `buffer_count × buffer_size` of that serialized
//! output alive at once, 64 KiB by default, whatever the payload size.
//!
//! Requires the `stream` feature and Rust 1.85. Any
//! [`Serialize`](miniserde::Serialize) `+ Send + 'static` value can be streamed.
//!
//! # Quick start
//!
//! ```toml
//! midiserde = { version = "0.1", features = ["stream"] }
//! ```
//!
//! ```no_run
//! # async fn example(client: reqwest::Client, value: Vec<u32>) -> Result<(), reqwest::Error> {
//! use midiserde::stream::BodySerializer;
//!
//! let ser = BodySerializer::new();
//! let response = client
//!     .post("http://localhost:8080/items")
//!     .header(reqwest::header::CONTENT_TYPE, "application/json")
//!     .body(reqwest::Body::wrap(ser.to_body(value)))
//!     .send()
//!     .await?;
//! # drop(response);
//! # Ok(())
//! # }
//! ```
//!
//! ```ignore
//! // In an axum handler:
//! ([(CONTENT_TYPE, "application/json")], axum::body::Body::new(ser.to_body(value)))
//! ```
//!
//! `JsonBody` works with any consumer of `http_body::Body`, such as `reqwest` or `axum`.
//! The `stream_axum` and `stream_reqwest` examples in the repository are complete programs.
//! A longer guide is at <https://noclue.codeberg.page/midiserde/stream.html>.
//!
//! # Chunked or sized
//!
//! [`to_body`] omits an upfront length. The body has no exact size hint, so an
//! HTTP/1.1 transport sends it chunked. [`to_sized_body`] has an exact size
//! hint from an upfront [`serialized_len`] pass, so the transport sets
//! `Content-Length`. Use a sized body when the receiver needs `Content-Length`
//! (some object stores and proxies do). The sized constructors walk the value
//! twice (`skip_serializing_if` and `with` adapters run twice), so the value
//! must serialize to the same bytes both times. For a sized body the length
//! pass and the stream run on different threads.
//!
//! # The value must not change while it is written
//!
//! A body assumes two things about its value. Breaking either is a bug in the
//! caller.
//!
//! - **It does not change while the body is written.** Writing lasts as long
//!   as the transfer, which with a slow peer can be minutes. A value with
//!   interior mutability (`Mutex`, `RwLock`, atomics, `RefCell`) that changes
//!   during that time produces JSON that mixes old and new data, and nothing
//!   detects it. Stream an immutable snapshot instead, for example an
//!   `Arc<T>` that writers replace rather than modify.
//! - **Serializing it again produces the same bytes.** A sized body walks the
//!   value once for `Content-Length` and once to stream it. A `Serialize` that
//!   reads the clock, draws random numbers or reruns a query breaks this, and
//!   so do `skip_serializing_if` and `with` adapters whose answers change.
//!
//! If a sized body's second pass has a different length, the body ends with
//! [`StreamError::LengthMismatch`] instead of the chunk that would break
//! `Content-Length`. The peer sees an incomplete transfer, never a complete
//! body with the wrong JSON. It is reported as an error, not a panic, so one
//! bad value fails one transfer and not the process, but it still means the
//! contract above was broken. A change that keeps the same length is not
//! detected, and chunked bodies, which walk the value once, check nothing.
//!
//! # Configuration
//!
//! | Setting | Default | What it bounds | When to change it |
//! |---|---|---|---|
//! | [`buffer_count`](BodySerializerBuilder::buffer_count) | [`DEFAULT_BUFFER_COUNT`] (2) | Live output chunks of one body | Raise it when the transport queues frames. 2 is enough when each frame is dropped after it is written. |
//! | [`buffer_size`](BodySerializerBuilder::buffer_size) | [`DEFAULT_BUFFER_SIZE`] (32 KiB) | Bytes in each chunk, so the size of each frame | Larger means fewer frames and fewer handoffs to the worker, at the cost of more memory per body. It does not change how long `poll_frame` takes: the worker fills chunks, and `poll_frame` only passes them along. |
//! | [`worker_count`](BodySerializerBuilder::worker_count) | Shared pool, at most [`MAX_DEFAULT_WORKER_COUNT`] | Worker threads for this serializer's bodies | Give slow `Serialize` or `Drop` values their own workers so they do not delay other bodies. |
//!
//! ```
//! use midiserde::stream::BodySerializer;
//!
//! let ser = BodySerializer::builder()
//!     .buffer_count(2)
//!     .buffer_size(64 * 1024)
//!     .worker_count(1)
//!     .build();
//! let _body = ser.to_body(vec![1_u32, 2, 3]);
//! ```
//!
//! # Output buffers and memory
//!
//! Each body has its own output chunks, so no body waits for a chunk that
//! another body, or another body's frames, holds. A body may have at most
//! [`BodySerializerBuilder::buffer_count`] chunks live at once. Each chunk is a
//! new allocation of [`BodySerializerBuilder::buffer_size`] bytes; nothing is
//! reused. Output buffers therefore use at most `buffer_count × buffer_size`
//! per body, which is 64 KiB (2 × 32 KiB) by default. The one-shot functions
//! use the defaults. That 64 KiB is the serialized output, not the value being
//! serialized.
//! That limit does not include one `Box<dyn Seq>` or `Box<dyn Map>` per nesting
//! level, or the overhead of each body's task and channels, which is several KiB
//! per body.
//!
//! **There is no total limit.** The total grows with the number of bodies, and
//! with buffers that outlive their bodies. The application manages total
//! memory, including how many transfers are live, and manages its requests:
//! timeouts, cancellation and concurrency.
//!
//! Cloning a [`BodySerializer`] shares its settings and worker threads, not
//! buffers. Worker threads are what bodies still share. By default, every
//! serializer and one-shot function uses the same process-wide worker pool.
//!
//! ## Holding frames
//!
//! A frame owns its chunk. The body can allocate another chunk only after every
//! holder of the frame's `Bytes` has dropped it. A body that is not polled can
//! also keep one filled chunk until it is polled or dropped.
//!
//! Holding all of a body's buffers stalls **that body**. So `Body::collect`
//! and `axum::body::to_bytes`, which hold every frame, wait forever when the
//! output needs more than `buffer_count` frames. This includes bodies from
//! [`to_body`]. The same applies to middleware that buffers a whole body, and
//! to handler tests that read a response that way. hyper, and so axum and
//! reqwest, drops each frame once it is written, so sending is not affected.
//! In a test, read with `BodyExt::frame` and drop each frame after copying it.
//!
//! ## Buffers and values can outlive a request
//!
//! The body's producer drops the value after producing the last chunk, or once
//! it sees that the body is gone. Neither that nor the release of the buffers
//! is tied to the end of `send()`, which resolves when the response headers
//! arrive while the connection runs separately.
//!
//! **`send()` returning, failing, timing out or being cancelled does not mean
//! that the upload's buffers and value are free.** On a stalled connection,
//! where the server stops reading but keeps the socket open, the transport may
//! keep both. On a server, a client that stops reading has the same effect. The
//! value, which may be far larger than the buffers, is kept if the last chunk
//! has not been produced. So limiting only the requests in flight does not
//! limit memory. This is behavior observed with hyper over plain HTTP/1.1;
//! HTTP/2 and TLS were not tested. A larger `buffer_count` raises how much
//! buffer memory a slow upload can keep.
//!
//! # Errors
//!
//! A panic while streaming becomes [`StreamError::SerializerStopped`] on the
//! body. A panic during the [`serialized_len`] pre-pass still reaches the
//! caller. A sized value that changed length ends in
//! [`StreamError::LengthMismatch`].
//!
//! A chunked body that fails sends no final chunk, so the peer sees a cut-off
//! body. A sized body that fails falls short of its `Content-Length`. Either
//! way the transport reports an error and the request or response fails.
//!
//! # Threads and runtime
//!
//! `Serialize` and `Drop` for the value run on a worker thread, so the iterator
//! they build does not have to be `Send` or `Sync`. The caller's thread-locals
//! and tracing span are not on that thread. The worker has its own
//! single-threaded Tokio runtime: `Handle::current()` and `tokio::spawn` use
//! that runtime, and `block_on` panics there. Do not spawn work from
//! `Serialize`, and do not wait there for another streaming body.
//!
//! `T` is dropped on the worker, asynchronously, possibly after the body is
//! dropped or the response has arrived. At process exit a value still held by
//! a producer may never be dropped.
//!
//! `Drop` for `T` runs on a worker thread, including when the body is dropped
//! without being read. Worker stacks use Rust's default size for spawned
//! threads, not a platform default. It is normally 2 MiB, which can be smaller
//! than the main thread's stack, and `LocalPoolHandle` cannot set it. The
//! `RUST_MIN_STACK` environment variable changes it. Set that variable before
//! the program starts, because later changes may be ignored. A deeply nested
//! value that drops safely on the main thread can overflow a worker stack and
//! abort the process.
//!
//! A slow or blocking `Serialize` or `Drop` stalls every other producer on its
//! worker. Buffers already queued to those producers stay checked out until the
//! worker runs again, including buffers queued to bodies that have been
//! dropped.
//!
//! The first `poll_frame` that obtains a buffer normally returns `Pending`.
//!
//! The library starts background threads and never joins them. The shared worker
//! pool is created on the first one-shot call or the first [`BodySerializer::new`]
//! / [`BodySerializerBuilder::build`] that does not set a worker count, and it
//! lives until the process exits. Creating a pool blocks the caller, and
//! panics if a thread cannot be started. Do not use these types after
//! `fork()`: the child does not have the worker threads, and a body can stay
//! pending.
//!
//! This module does not support `wasm32`: the workers are operating-system
//! threads. A crate that also targets `wasm32` enables `stream` only for other
//! targets.

#![deny(unsafe_code)]

mod ser;

mod body;
mod worker;

pub use self::body::JsonBody;

use std::fmt;

/// The most chunks each body may have live at once, for the one-shot functions
/// and by default for a [`BodySerializer`].
pub const DEFAULT_BUFFER_COUNT: usize = 2;

/// Bytes reserved for each of those chunks.
pub const DEFAULT_BUFFER_SIZE: usize = 32 * 1024;

/// Cap on the process-wide shared worker pool.
pub const MAX_DEFAULT_WORKER_COUNT: usize = 4;

/// Failure while streaming a JSON body.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum StreamError {
    /// A sized body's value serialized to a different length than its
    /// [`serialized_len`] pass.
    ///
    /// The value changed while the body was written, or did not serialize to
    /// the same bytes twice. Both break
    /// [the value contract](crate::stream#the-value-must-not-change-while-it-is-written).
    LengthMismatch {
        /// Byte count from the upfront [`serialized_len`] pass.
        expected: u64,
        /// Bytes the second pass produced when the mismatch was detected. This
        /// includes the chunk that revealed the mismatch, which is not sent, so
        /// the peer received fewer bytes than this. A short output is counted
        /// in full; a long one is counted up to the end of the first chunk that
        /// passes `expected`.
        actual: u64,
    },
    /// The producer ended before finishing.
    ///
    /// A `Serialize` impl panicked, or its worker stopped. Callers cannot tell
    /// those apart: the panic message goes only to the panic hook, and this
    /// variant carries no cause.
    SerializerStopped,
}

impl fmt::Display for StreamError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::LengthMismatch { expected, actual } => write!(
                f,
                "JSON stream length mismatch: expected {expected} bytes, produced {actual}; \
                 the value must not change while its body is written and must \
                 serialize to the same bytes every time"
            ),
            Self::SerializerStopped => {
                f.write_str("JSON serializer stopped before the body was complete")
            }
        }
    }
}

impl std::error::Error for StreamError {}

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

/// Stream `value` as a [`JsonBody`].
///
/// The body owns `value`. Pass [`crate::Shared`]`(Arc::new(value))` to share it.
/// Chunks (up to [`DEFAULT_BUFFER_COUNT`] of [`DEFAULT_BUFFER_SIZE`]) are
/// allocated when a poll needs them, so a payload that fits in one chunk
/// allocates one.
///
/// The body has no exact size hint, so an HTTP/1.1 transport sends it chunked.
/// See [Chunked or sized](crate::stream#chunked-or-sized).
///
/// # Panics
///
/// Panics if the shared worker pool cannot be created. Creating that pool
/// blocks the caller while its threads start.
pub fn to_body<T>(value: T) -> JsonBody
where
    T: miniserde::Serialize + Send + 'static,
{
    JsonBody::spawn(
        value,
        DEFAULT_BUFFER_COUNT,
        DEFAULT_BUFFER_SIZE,
        None,
        worker::shared_workers(),
    )
}

/// Like [`to_body`], but has an exact size hint from an upfront [`serialized_len`] pass, so the transport sets `Content-Length`.
///
/// See [Chunked or sized](crate::stream#chunked-or-sized).
/// The value is walked twice. Wrap construction in `tokio::task::spawn_blocking`
/// when that pre-scan is large enough to matter. The value must serialize to
/// the same bytes both times. A length change ends the body with
/// [`StreamError::LengthMismatch`]; see
/// [the value must not change](crate::stream#the-value-must-not-change-while-it-is-written).
///
/// # Panics
///
/// Panics if the shared worker pool cannot be created. Creating that pool
/// blocks the caller while its threads start.
pub fn to_sized_body<T>(value: T) -> JsonBody
where
    T: miniserde::Serialize + Send + 'static,
{
    let len = serialized_len(&value);
    JsonBody::spawn(
        value,
        DEFAULT_BUFFER_COUNT,
        DEFAULT_BUFFER_SIZE,
        Some(len),
        worker::shared_workers(),
    )
}

/// Reusable, shareable settings and worker threads for streaming bodies.
///
/// Use one instead of the one-shot functions for custom settings, dedicated
/// workers, or a serializer the application keeps and clones.
///
/// It holds no output buffers: each body it builds has its own. Clones share
/// the settings and the workers.
///
/// ```
/// use midiserde::stream::BodySerializer;
///
/// let ser = BodySerializer::new();
/// let _body = ser.to_body(vec![1_u32, 2, 3]);
/// ```
#[derive(Clone)]
pub struct BodySerializer {
    buffer_count: usize,
    buffer_size: usize,
    workers: tokio_util::task::LocalPoolHandle,
}

impl fmt::Debug for BodySerializer {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("BodySerializer")
            .field("buffer_count", &self.buffer_count)
            .field("buffer_size", &self.buffer_size)
            .finish_non_exhaustive()
    }
}

impl Default for BodySerializer {
    /// Same as [`BodySerializer::new`]. Panics if a worker thread cannot be created.
    fn default() -> Self {
        Self::new()
    }
}

impl BodySerializer {
    /// The most chunks each body may have live at once is
    /// [`DEFAULT_BUFFER_COUNT`], each of [`DEFAULT_BUFFER_SIZE`]. No chunks are
    /// allocated here. Resolving the worker pool can block the caller while its
    /// threads start.
    ///
    /// # Panics
    ///
    /// Panics if a worker thread cannot be created. [`Default`] does the same.
    pub fn new() -> Self {
        Self::builder().build()
    }

    /// Configure buffer count and size.
    pub fn builder() -> BodySerializerBuilder {
        BodySerializerBuilder {
            buffer_count: DEFAULT_BUFFER_COUNT,
            buffer_size: DEFAULT_BUFFER_SIZE,
            worker_count: None,
        }
    }

    /// Stream `value` using these settings and workers.
    ///
    /// The body has no exact size hint, so an HTTP/1.1 transport sends it chunked.
    /// See [Chunked or sized](crate::stream#chunked-or-sized).
    pub fn to_body<T>(&self, value: T) -> JsonBody
    where
        T: miniserde::Serialize + Send + 'static,
    {
        JsonBody::spawn(
            value,
            self.buffer_count,
            self.buffer_size,
            None,
            self.workers.clone(),
        )
    }

    /// Like [`Self::to_body`], but has an exact size hint from an upfront [`serialized_len`] pass, so the transport sets `Content-Length`.
    ///
    /// See [Chunked or sized](crate::stream#chunked-or-sized).
    pub fn to_sized_body<T>(&self, value: T) -> JsonBody
    where
        T: miniserde::Serialize + Send + 'static,
    {
        let len = serialized_len(&value);
        JsonBody::spawn(
            value,
            self.buffer_count,
            self.buffer_size,
            Some(len),
            self.workers.clone(),
        )
    }
}

/// Builder for [`BodySerializer`].
#[derive(Clone, Copy, Debug)]
pub struct BodySerializerBuilder {
    buffer_count: usize,
    buffer_size: usize,
    worker_count: Option<usize>,
}

impl BodySerializerBuilder {
    /// The most output chunks each body may have live at once. Each chunk is a
    /// new allocation, and its permit returns when the frame that owns it is
    /// dropped. [`BodySerializerBuilder::build`] panics if this is `0`.
    pub fn buffer_count(mut self, count: usize) -> Self {
        self.buffer_count = count;
        self
    }

    /// Capacity in bytes of each buffer, which is also the size of each frame
    /// except the last. The default is 32 KiB.
    ///
    /// The worker thread fills one buffer per handoff; `poll_frame` only
    /// exchanges buffers with it, so this does not change how long a poll
    /// takes. A larger buffer means fewer frames and handoffs, and more memory
    /// per body (`buffer_count × buffer_size`).
    ///
    /// [`BodySerializerBuilder::build`] panics if this is `0` or above `isize::MAX`.
    pub fn buffer_size(mut self, bytes: usize) -> Self {
        self.buffer_size = bytes;
        self
    }

    /// Dedicated worker threads for the bodies this serializer builds.
    ///
    /// Unset, [`build`](Self::build) uses the process-wide shared worker pool.
    ///
    /// # Panics
    ///
    /// [`build`](Self::build) panics if `count` is `0`, or if a worker thread
    /// cannot be created.
    pub fn worker_count(mut self, count: usize) -> Self {
        self.worker_count = Some(count);
        self
    }

    /// Create the serializer. No chunks are allocated here: each body allocates
    /// up to `buffer_count` chunks of `buffer_size` bytes as it needs them.
    /// Resolving the worker pool can block the caller while its threads start.
    ///
    /// # Panics
    ///
    /// Panics if `buffer_count`, `buffer_size`, or `worker_count` is `0`, if
    /// `buffer_size` is above `isize::MAX`, or if a worker thread cannot be
    /// created.
    pub fn build(self) -> BodySerializer {
        assert!(self.buffer_count > 0, "buffer_count must be non-zero");
        assert!(self.buffer_size > 0, "buffer_size must be non-zero");
        // `Vec::with_capacity` in `poll_frame` would otherwise panic on the
        // transport's task instead of here.
        assert!(
            self.buffer_size <= isize::MAX as usize,
            "buffer_size must be at most isize::MAX"
        );
        assert!(
            self.worker_count != Some(0),
            "worker_count must be non-zero"
        );
        let workers = match self.worker_count {
            Some(count) => worker::dedicated_workers(count),
            None => worker::shared_workers(),
        };
        BodySerializer {
            buffer_count: self.buffer_count,
            buffer_size: self.buffer_size,
            workers,
        }
    }
}

const _: fn() = || {
    fn assert_share<T: Send + Sync + Clone>() {}
    assert_share::<BodySerializer>();
};

#[cfg(all(test, feature = "macros", feature = "base64"))]
mod fuzz;

#[cfg(test)]
mod tests;
