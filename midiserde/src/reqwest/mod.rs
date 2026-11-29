//! Streaming JSON serialization for [`reqwest::Body`].
//!
//! Requires the `reqwest` feature and Rust 1.85. Any
//! [`Serialize`](miniserde::Serialize) `+ Send + 'static` value can be streamed.
//! `Serialize` and `Drop` for that value run on a worker thread, so the
//! iterator they build does not have to be `Send` or `Sync`. The caller's
//! thread-locals and tracing span are not on that thread. The worker has its
//! own single-threaded Tokio runtime: `Handle::current()` and `tokio::spawn`
//! use that runtime, and `block_on` panics there. Do not spawn work from
//! `Serialize`, and do not wait there for another streaming body.
//!
//! `T` is dropped on the worker, asynchronously, possibly after the body is
//! dropped or the response has arrived. At process exit a value still held by
//! a producer may never be dropped.
//!
//! A panic while streaming becomes [`StreamError::SerializerStopped`] on the
//! body. A panic during the [`serialized_len`] pre-pass still reaches the
//! caller. The first `poll_frame` that obtains a buffer normally returns
//! `Pending`. For a sized body the length pass and the stream run on different
//! threads. Only a length change is detected, and it ends in
//! [`StreamError::LengthMismatch`]. Output that changes but keeps the same
//! length is not.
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
//! The library starts background threads and never joins them. The shared worker
//! pool is created on the first one-shot call or the first [`BodySerializer::new`]
//! / [`BodySerializerBuilder::build`] that does not set a worker count, and it
//! lives until the process exits. Creating a pool blocks the caller, and
//! panics if a thread cannot be started. Do not use these types after
//! `fork()`: the child does not have the worker threads, and a body can stay
//! pending.
//!
//! # Framing
//!
//! [`to_body`] / [`RequestBuilderExt::json_stream`] omit an upfront length, so
//! HTTP/1.1 uses `Transfer-Encoding: chunked`. [`to_sized_body`] /
//! [`RequestBuilderExt::json_stream_sized`] measure the payload first and set
//! `Content-Length`. The sized constructors walk the value twice
//! (`skip_serializing_if` and `with` adapters run twice). If the second pass
//! has a different length, the stream ends with [`StreamError::LengthMismatch`]
//! instead of a short body. A change that keeps the same length is not
//! reported.
//!
//! A streaming body from [`reqwest::Body::wrap`] cannot be cloned, so
//! `RequestBuilder::try_clone` is `None` after it is attached, `307`/`308`
//! redirects cannot replay it, and `reqwest` retry policies will not retry it.
//!
//! # Output buffers and memory
//!
//! Each body has its own output buffers, so no body waits for a buffer that
//! another body, or another body's frames, holds. A body allocates a buffer
//! only when it needs one and has none free, and reuses its buffers for the
//! rest of its stream. For each transfer,
//! [`BodySerializerBuilder::buffer_count`] sets the most buffers it may
//! allocate, and [`BodySerializerBuilder::buffer_size`] sets their size. Output
//! buffers therefore use at most `buffer_count × buffer_size` per body, which
//! is 64 KiB (2 × 32 KiB) by default. The one-shot functions use the defaults.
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
//! A frame owns its buffer. The body can reuse the buffer only after every
//! holder of the frame's `Bytes` has dropped it. A body that is not polled can
//! also keep one filled buffer until it is polled or dropped.
//!
//! Holding all of a body's buffers stalls **that body**. So `Body::collect`,
//! which holds every frame, waits forever when the output needs more than
//! `buffer_count` frames. This includes bodies from [`to_body`]. The same
//! applies to middleware or tests that buffer a whole request body.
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
//! where the server stops reading but keeps the socket open, `reqwest` and
//! `hyper` may keep both. The value, which may be far larger than the buffers,
//! is kept if the last chunk has not been produced. So limiting only the
//! requests in flight does not limit memory. This is behavior observed in the
//! transport over plain HTTP/1.1; HTTP/2 and TLS were not tested. A larger
//! `buffer_count` raises how much buffer memory a slow upload can keep.

#![deny(unsafe_code)]

mod ser;

mod body;
mod pool;
mod worker;

pub use self::body::JsonBody;

use std::fmt;

pub use crate::Shared;

/// The most output buffers each body may allocate, for the one-shot functions
/// and by default for a [`BodySerializer`].
pub const DEFAULT_BUFFER_COUNT: usize = 2;

/// Bytes reserved for each of those buffers.
pub const DEFAULT_BUFFER_SIZE: usize = 32 * 1024;

/// Cap on the process-wide shared worker pool.
pub const MAX_DEFAULT_WORKER_COUNT: usize = 4;

/// Failure while streaming a JSON body.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum StreamError {
    /// A sized body did not match its [`serialized_len`] pre-pass.
    LengthMismatch {
        /// Byte count from the upfront [`serialized_len`] pass.
        expected: u64,
        /// Bytes written before the mismatch was detected.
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
                "JSON stream length mismatch: expected {expected} bytes, streamed {actual}"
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

/// Stream `value` as a [`reqwest::Body`].
///
/// The body owns `value`. Pass [`Shared`]`(Arc::new(value))` to share it.
/// Buffers (up to [`DEFAULT_BUFFER_COUNT`] of [`DEFAULT_BUFFER_SIZE`]) are
/// allocated when a poll needs them, so a payload that fits in one buffer
/// allocates one.
///
/// On HTTP/1.1 this is `Transfer-Encoding: chunked`.
///
/// # Panics
///
/// Panics if the shared worker pool cannot be created. Creating that pool
/// blocks the caller while its threads start.
pub fn to_body<T>(value: T) -> reqwest::Body
where
    T: miniserde::Serialize + Send + 'static,
{
    let pool = pool::BufferPool::lazy(DEFAULT_BUFFER_COUNT, DEFAULT_BUFFER_SIZE);
    reqwest::Body::wrap(JsonBody::spawn(value, pool, None, worker::shared_workers()))
}

/// Like [`to_body`], but sets `Content-Length` from an upfront [`serialized_len`] pass.
///
/// The value is walked twice. Wrap construction in `tokio::task::spawn_blocking`
/// when that pre-scan is large enough to matter. A value whose second pass has
/// a different length fails with [`StreamError::LengthMismatch`] instead of
/// truncating the JSON. A change that keeps the same length is not detected.
///
/// # Panics
///
/// Panics if the shared worker pool cannot be created. Creating that pool
/// blocks the caller while its threads start.
pub fn to_sized_body<T>(value: T) -> reqwest::Body
where
    T: miniserde::Serialize + Send + 'static,
{
    let len = serialized_len(&value);
    let pool = pool::BufferPool::lazy(DEFAULT_BUFFER_COUNT, DEFAULT_BUFFER_SIZE);
    reqwest::Body::wrap(JsonBody::spawn(
        value,
        pool,
        Some(len),
        worker::shared_workers(),
    ))
}

/// Reusable, shareable settings and worker threads for streaming bodies.
///
/// It holds no output buffers: each body it builds has its own. Clones share
/// the settings and the workers.
#[derive(Clone)]
pub struct BodySerializer {
    buffer_count: usize,
    buffer_size: usize,
    /// Test counters only.
    stats: std::sync::Arc<pool::Stats>,
    workers: tokio_util::task::LocalPoolHandle,
}

impl fmt::Debug for BodySerializer {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("BodySerializer")
            .field("buffer_count", &self.buffer_count)
            .field("buffer_size", &self.buffer_size)
            .field("pending_count", &self.__pending_count())
            .field("alloc_count", &self.__alloc_count())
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
    /// Each body may allocate up to [`DEFAULT_BUFFER_COUNT`] buffers of
    /// [`DEFAULT_BUFFER_SIZE`]. No buffers are allocated here. Resolving the
    /// worker pool can block the caller while its threads start.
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
    pub fn to_body<T>(&self, value: T) -> reqwest::Body
    where
        T: miniserde::Serialize + Send + 'static,
    {
        reqwest::Body::wrap(self.to_http_body(value))
    }

    /// Like [`Self::to_body`], with an upfront [`serialized_len`] pass.
    pub fn to_sized_body<T>(&self, value: T) -> reqwest::Body
    where
        T: miniserde::Serialize + Send + 'static,
    {
        reqwest::Body::wrap(self.to_sized_http_body(value))
    }

    /// Lower-level constructor returning the [`http_body::Body`] implementation.
    pub fn to_http_body<T>(&self, value: T) -> JsonBody
    where
        T: miniserde::Serialize + Send + 'static,
    {
        JsonBody::spawn(value, self.new_pool(), None, self.workers.clone())
    }

    /// Like [`Self::to_http_body`], with an exact size hint and a runtime length check.
    pub fn to_sized_http_body<T>(&self, value: T) -> JsonBody
    where
        T: miniserde::Serialize + Send + 'static,
    {
        let len = serialized_len(&value);
        JsonBody::spawn(value, self.new_pool(), Some(len), self.workers.clone())
    }

    /// Times a buffer acquire returned `Pending`: a running total over every
    /// body built by this serializer and its clones.
    #[doc(hidden)]
    pub fn __pending_count(&self) -> usize {
        self.stats.pending()
    }

    /// Buffers ever allocated: a running total over every body built by this
    /// serializer and its clones. It is not a count of live buffers, and it
    /// never goes down.
    #[doc(hidden)]
    pub fn __alloc_count(&self) -> usize {
        self.stats.alloc()
    }

    /// The buffer pool for one body. No two bodies share one.
    fn new_pool(&self) -> std::sync::Arc<pool::BufferPool> {
        pool::BufferPool::lazy_with_stats(
            self.buffer_count,
            self.buffer_size,
            std::sync::Arc::clone(&self.stats),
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
    /// The most output buffers each body may allocate. A body allocates one
    /// only when it needs it and has none free, and reuses them for its whole
    /// stream. [`BodySerializerBuilder::build`] panics if this is `0`.
    pub fn buffer_count(mut self, count: usize) -> Self {
        self.buffer_count = count;
        self
    }

    /// Capacity in bytes of each buffer. [`BodySerializerBuilder::build`] panics if this is `0`.
    ///
    /// Each `poll_frame` fills up to one buffer before yielding. `16 KiB..=256 KiB`
    /// keeps a single poll from stalling a cooperative task. The default is 32 KiB.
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

    /// Create the serializer. No buffers are allocated here: each body
    /// allocates up to `buffer_count` buffers of `buffer_size` bytes as it
    /// needs them. Resolving the worker pool can block the caller while its
    /// threads start.
    ///
    /// # Panics
    ///
    /// Panics if `buffer_count`, `buffer_size`, or `worker_count` is `0`, or if
    /// a worker thread cannot be created.
    pub fn build(self) -> BodySerializer {
        assert!(self.buffer_count > 0, "buffer_count must be non-zero");
        assert!(self.buffer_size > 0, "buffer_size must be non-zero");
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
            stats: std::sync::Arc::default(),
            workers,
        }
    }
}

const _: fn() = || {
    fn assert_share<T: Send + Sync + Clone>() {}
    assert_share::<BodySerializer>();
};

/// Attach a streaming JSON body to a [`reqwest::RequestBuilder`].
///
/// If the builder already holds an error (for example an invalid URL), the
/// value is dropped and that error is left in place. [`serialized_len`] does
/// not run in that case. An existing body is replaced. `Content-Length` and
/// `Transfer-Encoding` left by that body (or set by hand) are removed, so
/// they cannot truncate or stall the new stream. `Content-Type` becomes
/// `application/json` unless every existing value is one JSON media type:
/// `application/json`, or `type/subtype` whose subtype ends in `+json` and has
/// a name before that suffix (`application/vnd.custom+json`,
/// `application/json; charset=utf-8`). A list such as
/// `text/plain, application/x+json`, or a bare `+json`, is replaced.
/// `RequestBuilder::form` and `RequestBuilder::multipart` leave a form type,
/// and that is replaced.
pub trait RequestBuilderExt: Sized {
    /// `Transfer-Encoding: chunked` on HTTP/1.1, using a fresh lazy buffer pool.
    ///
    /// # Panics
    ///
    /// Panics if the shared worker pool cannot be created.
    fn json_stream<T>(self, value: T) -> Self
    where
        T: miniserde::Serialize + Send + 'static;

    /// `Content-Length` from an upfront [`serialized_len`] pass.
    ///
    /// # Panics
    ///
    /// Panics if the shared worker pool cannot be created.
    fn json_stream_sized<T>(self, value: T) -> Self
    where
        T: miniserde::Serialize + Send + 'static;

    /// [`BodySerializer::to_body`].
    fn json_stream_with<T>(self, value: T, serializer: &BodySerializer) -> Self
    where
        T: miniserde::Serialize + Send + 'static;

    /// [`BodySerializer::to_sized_body`].
    fn json_stream_sized_with<T>(self, value: T, serializer: &BodySerializer) -> Self
    where
        T: miniserde::Serialize + Send + 'static;
}

impl RequestBuilderExt for reqwest::RequestBuilder {
    fn json_stream<T>(self, value: T) -> Self
    where
        T: miniserde::Serialize + Send + 'static,
    {
        attach_json(self, value, to_body)
    }

    fn json_stream_sized<T>(self, value: T) -> Self
    where
        T: miniserde::Serialize + Send + 'static,
    {
        attach_json(self, value, to_sized_body)
    }

    fn json_stream_with<T>(self, value: T, serializer: &BodySerializer) -> Self
    where
        T: miniserde::Serialize + Send + 'static,
    {
        attach_json(self, value, |value| serializer.to_body(value))
    }

    fn json_stream_sized_with<T>(self, value: T, serializer: &BodySerializer) -> Self
    where
        T: miniserde::Serialize + Send + 'static,
    {
        attach_json(self, value, |value| serializer.to_sized_body(value))
    }
}

/// One JSON media type: `application/json`, or `type/subtype` whose subtype
/// ends in `+json` and has a name before that suffix. Comparison ignores ASCII
/// case and `;` parameters. A comma-separated list, a bare `+json`, and a
/// value that is not UTF-8 are not JSON.
fn is_json_media_type(value: &reqwest::header::HeaderValue) -> bool {
    let Ok(text) = value.to_str() else {
        return false;
    };
    let Some(media) = text.split(';').next() else {
        return false;
    };
    let media = media.trim();
    if media.bytes().filter(|b| *b == b'/').count() != 1 {
        return false;
    }
    let Some((ty, subtype)) = media.split_once('/') else {
        return false;
    };
    if !is_mime_token(ty) || !is_mime_token(subtype) {
        return false;
    }
    if ty.eq_ignore_ascii_case("application") && subtype.eq_ignore_ascii_case("json") {
        return true;
    }
    let Some(name) = subtype.get(..subtype.len().saturating_sub(5)) else {
        return false;
    };
    !name.is_empty() && subtype[name.len()..].eq_ignore_ascii_case("+json")
}

/// RFC 9110 `token`.
fn is_mime_token(value: &str) -> bool {
    !value.is_empty()
        && value.bytes().all(|b| {
            b.is_ascii_alphanumeric()
                || matches!(
                    b,
                    b'!' | b'#'
                        | b'$'
                        | b'%'
                        | b'&'
                        | b'\''
                        | b'*'
                        | b'+'
                        | b'-'
                        | b'.'
                        | b'^'
                        | b'_'
                        | b'`'
                        | b'|'
                        | b'~'
                )
        })
}

fn set_json_content_type(headers: &mut reqwest::header::HeaderMap) {
    let keep = {
        let mut values = headers.get_all(reqwest::header::CONTENT_TYPE).iter();
        match values.next() {
            Some(first) if is_json_media_type(first) => values.all(is_json_media_type),
            _ => false,
        }
    };
    if keep {
        return;
    }
    headers.remove(reqwest::header::CONTENT_TYPE);
    headers.insert(
        reqwest::header::CONTENT_TYPE,
        reqwest::header::HeaderValue::from_static("application/json"),
    );
}

fn attach_json<T, F>(
    builder: reqwest::RequestBuilder,
    value: T,
    make_body: F,
) -> reqwest::RequestBuilder
where
    F: FnOnce(T) -> reqwest::Body,
{
    // An empty reusable body makes `try_clone` succeed for a healthy builder
    // and is a no-op when the builder already holds an error. It also drops a
    // previous streaming body, which `try_clone` cannot clone.
    let builder = builder.body(reqwest::Body::default());
    if builder.try_clone().is_none() {
        drop(value);
        return builder;
    }
    let body = make_body(value);
    let (client, Ok(mut req)) = builder.build_split() else {
        unreachable!("try_clone succeeded, so the builder holds a request");
    };
    let headers = req.headers_mut();
    // These describe the previous body. Leaving them in place makes hyper
    // truncate the new stream or wait for bytes that will never arrive.
    headers.remove(reqwest::header::CONTENT_LENGTH);
    headers.remove(reqwest::header::TRANSFER_ENCODING);
    set_json_content_type(headers);
    *req.body_mut() = Some(body);
    reqwest::RequestBuilder::from_parts(client, req)
}

#[cfg(all(test, feature = "macros", feature = "base64"))]
mod fuzz;

#[cfg(test)]
mod tests;
