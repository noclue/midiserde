//! Streaming JSON serialization for [`reqwest::Body`](::reqwest::Body).
//!
//! Requires the `reqwest` feature. Output buffering is capped at
//! `buffer_count × buffer_size` (default 2 × 32 KiB). The value is still walked
//! with the usual per-nesting-level `Box<dyn Seq>` / `Box<dyn Map>` allocations.
//! A `#[mini(with)]` adapter that returns a sequence or map is collected into
//! an owned tree for that one field. The same collection runs for
//! [`json::to_string`](crate::json::to_string), with no depth limit. See the
//! crate docs.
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
//! (`skip_serializing_if` and `with` adapters run twice). If the two passes
//! disagree, the stream ends with [`StreamError`] instead of a short body.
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

mod ser;

#[cfg(not(all(
    target_arch = "wasm32",
    any(target_os = "unknown", target_os = "none")
)))]
mod body;
#[cfg(not(all(
    target_arch = "wasm32",
    any(target_os = "unknown", target_os = "none")
)))]
mod pool;

#[cfg(not(all(
    target_arch = "wasm32",
    any(target_os = "unknown", target_os = "none")
)))]
pub use self::body::JsonBody;

use std::fmt;

pub use crate::{AssertSend, SendSerialize, Shared};

/// Buffers kept in a [`BodySerializer`] built with [`BodySerializer::new`].
pub const DEFAULT_BUFFER_COUNT: usize = 2;

/// Bytes reserved for each buffer in that pool.
pub const DEFAULT_BUFFER_SIZE: usize = 32 * 1024;

/// A sized stream produced a different number of bytes than [`serialized_len`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StreamError {
    expected: u64,
    actual: u64,
}

impl StreamError {
    /// The native body reports this when the sized stream disagrees with the
    /// upfront length. The wasm fallback buffers the whole string and never
    /// calls it.
    #[cfg_attr(
        all(
            target_arch = "wasm32",
            any(target_os = "unknown", target_os = "none")
        ),
        allow(dead_code)
    )]
    pub(crate) fn length_mismatch(expected: u64, actual: u64) -> Self {
        Self { expected, actual }
    }

    /// Byte count from the upfront [`serialized_len`] pass.
    pub fn expected(&self) -> u64 {
        self.expected
    }

    /// Bytes actually written before the mismatch was detected.
    pub fn actual(&self) -> u64 {
        self.actual
    }
}

impl fmt::Display for StreamError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "JSON stream length mismatch: expected {} bytes, streamed {}",
            self.expected, self.actual
        )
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
pub fn to_body<T>(value: T) -> reqwest::Body
where
    T: SendSerialize + Send + Sync + 'static,
{
    #[cfg(not(all(
        target_arch = "wasm32",
        any(target_os = "unknown", target_os = "none")
    )))]
    {
        let pool = pool::BufferPool::lazy(DEFAULT_BUFFER_COUNT, DEFAULT_BUFFER_SIZE);
        reqwest::Body::wrap(JsonBody::new(value, pool, None))
    }
    #[cfg(all(
        target_arch = "wasm32",
        any(target_os = "unknown", target_os = "none")
    ))]
    {
        reqwest::Body::from(ser::to_string(&value))
    }
}

/// Like [`to_body`], but sets `Content-Length` from an upfront [`serialized_len`] pass.
///
/// The value is walked twice. Wrap construction in `tokio::task::spawn_blocking`
/// when that pre-scan is large enough to matter. A value whose serialization
/// changes between the two passes fails with [`StreamError`] instead of
/// truncating the JSON.
pub fn to_sized_body<T>(value: T) -> reqwest::Body
where
    T: SendSerialize + Send + Sync + 'static,
{
    #[cfg(not(all(
        target_arch = "wasm32",
        any(target_os = "unknown", target_os = "none")
    )))]
    {
        let len = serialized_len(&value);
        let pool = pool::BufferPool::lazy(DEFAULT_BUFFER_COUNT, DEFAULT_BUFFER_SIZE);
        reqwest::Body::wrap(JsonBody::new(value, pool, Some(len)))
    }
    #[cfg(all(
        target_arch = "wasm32",
        any(target_os = "unknown", target_os = "none")
    ))]
    {
        reqwest::Body::from(ser::to_string(&value))
    }
}

/// Reusable, shareable pool of JSON output buffers.
#[cfg(not(all(
    target_arch = "wasm32",
    any(target_os = "unknown", target_os = "none")
)))]
#[derive(Clone)]
pub struct BodySerializer {
    pool: std::sync::Arc<pool::BufferPool>,
}

/// Config stub. Streaming buffers are not available on `wasm32`.
///
/// The builder records `buffer_count` and `buffer_size`. They are unused on
/// this target, which builds the body from the serialized string.
#[cfg(all(
    target_arch = "wasm32",
    any(target_os = "unknown", target_os = "none")
))]
#[derive(Clone, Debug)]
pub struct BodySerializer {
    #[allow(dead_code)]
    buffer_count: usize,
    #[allow(dead_code)]
    buffer_size: usize,
}

#[cfg(not(all(
    target_arch = "wasm32",
    any(target_os = "unknown", target_os = "none")
)))]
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
    fn default() -> Self {
        Self::new()
    }
}

impl BodySerializer {
    /// Eagerly allocates [`DEFAULT_BUFFER_COUNT`] buffers of [`DEFAULT_BUFFER_SIZE`].
    ///
    /// On `wasm32` this records that configuration and allocates nothing.
    pub fn new() -> Self {
        Self::builder().build()
    }

    /// Configure buffer count and size.
    pub fn builder() -> BodySerializerBuilder {
        BodySerializerBuilder {
            buffer_count: DEFAULT_BUFFER_COUNT,
            buffer_size: DEFAULT_BUFFER_SIZE,
        }
    }

    /// Stream `value` using this pool.
    pub fn to_body<T>(&self, value: T) -> reqwest::Body
    where
        T: SendSerialize + Send + Sync + 'static,
    {
        #[cfg(not(all(
            target_arch = "wasm32",
            any(target_os = "unknown", target_os = "none")
        )))]
        {
            reqwest::Body::wrap(self.to_http_body(value))
        }
        #[cfg(all(
            target_arch = "wasm32",
            any(target_os = "unknown", target_os = "none")
        ))]
        {
            let _ = self;
            reqwest::Body::from(ser::to_string(&value))
        }
    }

    /// Like [`Self::to_body`], with an upfront [`serialized_len`] pass.
    pub fn to_sized_body<T>(&self, value: T) -> reqwest::Body
    where
        T: SendSerialize + Send + Sync + 'static,
    {
        #[cfg(not(all(
            target_arch = "wasm32",
            any(target_os = "unknown", target_os = "none")
        )))]
        {
            reqwest::Body::wrap(self.to_sized_http_body(value))
        }
        #[cfg(all(
            target_arch = "wasm32",
            any(target_os = "unknown", target_os = "none")
        ))]
        {
            let _ = self;
            reqwest::Body::from(ser::to_string(&value))
        }
    }

    /// Lower-level constructor returning the [`http_body::Body`] implementation.
    #[cfg(not(all(
        target_arch = "wasm32",
        any(target_os = "unknown", target_os = "none")
    )))]
    pub fn to_http_body<T>(&self, value: T) -> JsonBody<T>
    where
        T: SendSerialize + Send + Sync + 'static,
    {
        JsonBody::new(value, std::sync::Arc::clone(&self.pool), None)
    }

    /// Like [`Self::to_http_body`], with an exact size hint and a runtime length check.
    #[cfg(not(all(
        target_arch = "wasm32",
        any(target_os = "unknown", target_os = "none")
    )))]
    pub fn to_sized_http_body<T>(&self, value: T) -> JsonBody<T>
    where
        T: SendSerialize + Send + Sync + 'static,
    {
        let len = serialized_len(&value);
        JsonBody::new(value, std::sync::Arc::clone(&self.pool), Some(len))
    }

    /// Times [`BufferPool::acquire`](self) returned `Pending`. Always `0` on `wasm32`.
    #[doc(hidden)]
    pub fn __pending_count(&self) -> usize {
        #[cfg(not(all(
            target_arch = "wasm32",
            any(target_os = "unknown", target_os = "none")
        )))]
        {
            self.pool.pending_count()
        }
        #[cfg(all(
            target_arch = "wasm32",
            any(target_os = "unknown", target_os = "none")
        ))]
        {
            let _ = self;
            0
        }
    }

    /// Heap buffers created for this pool. `0` on `wasm32`.
    #[doc(hidden)]
    pub fn __alloc_count(&self) -> usize {
        #[cfg(not(all(
            target_arch = "wasm32",
            any(target_os = "unknown", target_os = "none")
        )))]
        {
            self.pool.alloc_count()
        }
        #[cfg(all(
            target_arch = "wasm32",
            any(target_os = "unknown", target_os = "none")
        ))]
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

    /// Allocate `buffer_count` buffers of `buffer_size` bytes (no allocation on `wasm32`).
    ///
    /// # Panics
    ///
    /// Panics if `buffer_count` or `buffer_size` is `0`.
    pub fn build(self) -> BodySerializer {
        assert!(self.buffer_count > 0, "buffer_count must be non-zero");
        assert!(self.buffer_size > 0, "buffer_size must be non-zero");
        #[cfg(not(all(
            target_arch = "wasm32",
            any(target_os = "unknown", target_os = "none")
        )))]
        {
            BodySerializer {
                pool: pool::BufferPool::eager(self.buffer_count, self.buffer_size),
            }
        }
        #[cfg(all(
            target_arch = "wasm32",
            any(target_os = "unknown", target_os = "none")
        ))]
        {
            BodySerializer {
                buffer_count: self.buffer_count,
                buffer_size: self.buffer_size,
            }
        }
    }
}

/// Attach a streaming JSON body to a [`reqwest::RequestBuilder`].
///
/// If the builder already holds an error (for example an invalid URL), the
/// value is dropped and that error is left in place. [`serialized_len`] does
/// not run in that case. An existing body is replaced. `Content-Length` and
/// `Transfer-Encoding` left by that body (or set by hand) are removed, so
/// they cannot truncate or stall the new stream. `Content-Type` becomes
/// `application/json` unless every existing value is already a JSON media
/// type: `application/json`, or a type whose subtype ends in `+json`,
/// parameters included (`application/vnd.custom+json`,
/// `application/json; charset=utf-8`). `RequestBuilder::form` and
/// `RequestBuilder::multipart` leave a form type, and that is replaced.
pub trait RequestBuilderExt: Sized {
    /// `Transfer-Encoding: chunked` on HTTP/1.1, using a fresh lazy buffer pool.
    fn json_stream<T>(self, value: T) -> Self
    where
        T: SendSerialize + Send + Sync + 'static;

    /// `Content-Length` from an upfront [`serialized_len`] pass.
    fn json_stream_sized<T>(self, value: T) -> Self
    where
        T: SendSerialize + Send + Sync + 'static;

    /// [`BodySerializer::to_body`].
    fn json_stream_with<T>(self, value: T, serializer: &BodySerializer) -> Self
    where
        T: SendSerialize + Send + Sync + 'static;

    /// [`BodySerializer::to_sized_body`].
    fn json_stream_sized_with<T>(self, value: T, serializer: &BodySerializer) -> Self
    where
        T: SendSerialize + Send + Sync + 'static;
}

impl RequestBuilderExt for reqwest::RequestBuilder {
    fn json_stream<T>(self, value: T) -> Self
    where
        T: SendSerialize + Send + Sync + 'static,
    {
        attach_json(self, value, to_body)
    }

    fn json_stream_sized<T>(self, value: T) -> Self
    where
        T: SendSerialize + Send + Sync + 'static,
    {
        attach_json(self, value, to_sized_body)
    }

    fn json_stream_with<T>(self, value: T, serializer: &BodySerializer) -> Self
    where
        T: SendSerialize + Send + Sync + 'static,
    {
        attach_json(self, value, |value| serializer.to_body(value))
    }

    fn json_stream_sized_with<T>(self, value: T, serializer: &BodySerializer) -> Self
    where
        T: SendSerialize + Send + Sync + 'static,
    {
        attach_json(self, value, |value| serializer.to_sized_body(value))
    }
}

/// `application/json` and `*/*+json` are JSON. Comparison ignores ASCII case
/// and any `;` parameters. Anything else, including a value that is not UTF-8,
/// is not.
fn is_json_media_type(value: &reqwest::header::HeaderValue) -> bool {
    let Ok(text) = value.to_str() else {
        return false;
    };
    let Some(media) = text.split(';').next() else {
        return false;
    };
    let media = media.trim();
    media.eq_ignore_ascii_case("application/json")
        || media
            .get(media.len().saturating_sub(5)..)
            .is_some_and(|tail| tail.eq_ignore_ascii_case("+json"))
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

#[cfg(test)]
mod tests;
