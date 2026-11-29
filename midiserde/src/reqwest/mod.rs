//! Streaming JSON serialization for [`reqwest::Body`](::reqwest::Body).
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
//! without being read. Those threads use the platform's default stack, which
//! is smaller than the main thread on some systems, and `LocalPoolHandle`
//! cannot set a stack size. A deeply nested value that drops safely on the
//! main thread can overflow the worker stack and abort the process.
//!
//! Output buffering is capped at `buffer_count × buffer_size` (default 2 × 32
//! KiB). That cap does not include one `Box<dyn Seq>` or `Box<dyn Map>` per
//! nesting level, nor the per-body cost of the task and its two channels. A
//! prototype measured on the order of 5 KiB per live body before the value
//! itself. A body that is not polled can hold one filled buffer until it is
//! polled or dropped, and a frame the consumer still holds does too. Holding
//! every chunk, as `Body::collect` does, can pin
//! the whole pool. A large body then waits forever for a buffer that its own
//! chunks still occupy. The same applies to middleware or tests that buffer a
//! whole request body.
//!
//! Allow at least one buffer for each upload that will run at the same time
//! on a shared [`BodySerializer`]. The default pool has two. With fewer
//! buffers than concurrent uploads, one upload can send nothing until another
//! finishes and returns a buffer, and a request timeout can fire while it
//! waits. A slow `Serialize` or `Drop` stalls every other producer on that
//! worker, and leases already queued to its bodies stay checked out, including
//! ones whose bodies have been dropped. One-shot [`to_body`] uses its own
//! buffer pool.
//!
//! The library starts background threads and never joins them. The shared pool
//! is created on the first one-shot call or the first [`BodySerializer::new`]
//! / [`BodySerializerBuilder::build`] that does not set a worker count, and it
//! lives until the process exits. Creating a pool blocks the caller, and
//! panics if a thread cannot be started. Do not use these types after
//! `fork()`: the child does not have the worker threads, and a body can stay
//! pending.
//!
//! On `wasm32` (browser or `none`), `reqwest::Body` has no streaming wrapper.
//! [`to_body`], [`to_sized_body`], and [`RequestBuilderExt`] then buffer the
//! JSON with [`reqwest::Body::from`] and `Content-Length`. [`BodySerializer`]
//! is a config stub there; [`BodySerializer::__pending_count`] returns `0`.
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
//! Cloning a [`BodySerializer`] shares its buffer pool. One pool can serve
//! requests one after another with no further buffer allocation, or several
//! requests at once under the same buffer ceiling. When a chunk is returned
//! to the pool every waiter is woken, so a cancelled body cannot keep the
//! buffer from the others.

#![deny(unsafe_code)]

mod ser;

#[cfg(not(all(target_arch = "wasm32", any(target_os = "unknown", target_os = "none"))))]
mod body;
#[cfg(not(all(target_arch = "wasm32", any(target_os = "unknown", target_os = "none"))))]
mod pool;
#[cfg(not(all(target_arch = "wasm32", any(target_os = "unknown", target_os = "none"))))]
mod worker;

#[cfg(not(all(target_arch = "wasm32", any(target_os = "unknown", target_os = "none"))))]
pub use self::body::JsonBody;

use std::fmt;

pub use crate::Shared;

/// Buffers kept in a [`BodySerializer`] built with [`BodySerializer::new`].
pub const DEFAULT_BUFFER_COUNT: usize = 2;

/// Bytes reserved for each buffer in that pool.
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
    #[cfg(not(all(target_arch = "wasm32", any(target_os = "unknown", target_os = "none"))))]
    {
        let pool = pool::BufferPool::lazy(DEFAULT_BUFFER_COUNT, DEFAULT_BUFFER_SIZE);
        reqwest::Body::wrap(JsonBody::spawn(value, pool, None, worker::shared_workers()))
    }
    #[cfg(all(target_arch = "wasm32", any(target_os = "unknown", target_os = "none")))]
    {
        reqwest::Body::from(ser::to_string(&value))
    }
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
    #[cfg(not(all(target_arch = "wasm32", any(target_os = "unknown", target_os = "none"))))]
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
    #[cfg(all(target_arch = "wasm32", any(target_os = "unknown", target_os = "none")))]
    {
        reqwest::Body::from(ser::to_string(&value))
    }
}

/// Reusable, shareable pool of JSON output buffers.
#[cfg(not(all(target_arch = "wasm32", any(target_os = "unknown", target_os = "none"))))]
#[derive(Clone)]
pub struct BodySerializer {
    pool: std::sync::Arc<pool::BufferPool>,
    workers: tokio_util::task::LocalPoolHandle,
}

/// Config stub. Streaming buffers are not available on `wasm32`.
///
/// The builder records `buffer_count` and `buffer_size`. They are unused on
/// this target, which builds the body from the serialized string.
#[cfg(all(target_arch = "wasm32", any(target_os = "unknown", target_os = "none")))]
#[derive(Clone, Debug)]
pub struct BodySerializer {
    #[allow(dead_code)]
    buffer_count: usize,
    #[allow(dead_code)]
    buffer_size: usize,
}

#[cfg(not(all(target_arch = "wasm32", any(target_os = "unknown", target_os = "none"))))]
impl fmt::Debug for BodySerializer {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("BodySerializer")
            .field("buffer_size", &self.pool.buffer_size)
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
    /// Eagerly allocates [`DEFAULT_BUFFER_COUNT`] buffers of [`DEFAULT_BUFFER_SIZE`].
    ///
    /// On `wasm32` this records that configuration and allocates nothing.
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

    /// Stream `value` using this pool.
    pub fn to_body<T>(&self, value: T) -> reqwest::Body
    where
        T: miniserde::Serialize + Send + 'static,
    {
        #[cfg(not(all(target_arch = "wasm32", any(target_os = "unknown", target_os = "none"))))]
        {
            reqwest::Body::wrap(self.to_http_body(value))
        }
        #[cfg(all(target_arch = "wasm32", any(target_os = "unknown", target_os = "none")))]
        {
            let _ = self;
            reqwest::Body::from(ser::to_string(&value))
        }
    }

    /// Like [`Self::to_body`], with an upfront [`serialized_len`] pass.
    pub fn to_sized_body<T>(&self, value: T) -> reqwest::Body
    where
        T: miniserde::Serialize + Send + 'static,
    {
        #[cfg(not(all(target_arch = "wasm32", any(target_os = "unknown", target_os = "none"))))]
        {
            reqwest::Body::wrap(self.to_sized_http_body(value))
        }
        #[cfg(all(target_arch = "wasm32", any(target_os = "unknown", target_os = "none")))]
        {
            let _ = self;
            reqwest::Body::from(ser::to_string(&value))
        }
    }

    /// Lower-level constructor returning the [`http_body::Body`] implementation.
    #[cfg(not(all(target_arch = "wasm32", any(target_os = "unknown", target_os = "none"))))]
    pub fn to_http_body<T>(&self, value: T) -> JsonBody
    where
        T: miniserde::Serialize + Send + 'static,
    {
        JsonBody::spawn(
            value,
            std::sync::Arc::clone(&self.pool),
            None,
            self.workers.clone(),
        )
    }

    /// Like [`Self::to_http_body`], with an exact size hint and a runtime length check.
    #[cfg(not(all(target_arch = "wasm32", any(target_os = "unknown", target_os = "none"))))]
    pub fn to_sized_http_body<T>(&self, value: T) -> JsonBody
    where
        T: miniserde::Serialize + Send + 'static,
    {
        let len = serialized_len(&value);
        JsonBody::spawn(
            value,
            std::sync::Arc::clone(&self.pool),
            Some(len),
            self.workers.clone(),
        )
    }

    /// Times a buffer acquire returned `Pending`. Always `0` on `wasm32`.
    #[doc(hidden)]
    pub fn __pending_count(&self) -> usize {
        #[cfg(not(all(target_arch = "wasm32", any(target_os = "unknown", target_os = "none"))))]
        {
            self.pool.pending_count()
        }
        #[cfg(all(target_arch = "wasm32", any(target_os = "unknown", target_os = "none")))]
        {
            let _ = self;
            0
        }
    }

    /// Heap buffers created for this pool. `0` on `wasm32`.
    #[doc(hidden)]
    pub fn __alloc_count(&self) -> usize {
        #[cfg(not(all(target_arch = "wasm32", any(target_os = "unknown", target_os = "none"))))]
        {
            self.pool.alloc_count()
        }
        #[cfg(all(target_arch = "wasm32", any(target_os = "unknown", target_os = "none")))]
        {
            let _ = self;
            0
        }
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
    /// Number of buffers in the pool. [`BodySerializerBuilder::build`] panics if this is `0`.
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
    /// Unset, [`build`](Self::build) uses the process-wide shared pool. On
    /// `wasm32` the count is checked and otherwise ignored.
    ///
    /// # Panics
    ///
    /// [`build`](Self::build) panics if `count` is `0`, or if a worker thread
    /// cannot be created.
    pub fn worker_count(mut self, count: usize) -> Self {
        self.worker_count = Some(count);
        self
    }

    /// Allocate `buffer_count` buffers of `buffer_size` bytes (no allocation on `wasm32`).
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
        #[cfg(not(all(target_arch = "wasm32", any(target_os = "unknown", target_os = "none"))))]
        {
            let workers = match self.worker_count {
                Some(count) => worker::dedicated_workers(count),
                None => worker::shared_workers(),
            };
            BodySerializer {
                pool: pool::BufferPool::eager(self.buffer_count, self.buffer_size),
                workers,
            }
        }
        #[cfg(all(target_arch = "wasm32", any(target_os = "unknown", target_os = "none")))]
        {
            BodySerializer {
                buffer_count: self.buffer_count,
                buffer_size: self.buffer_size,
            }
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
