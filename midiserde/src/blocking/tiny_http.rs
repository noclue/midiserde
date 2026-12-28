//! [`tiny_http`] helpers for a JSON response.
//!
//! [`json_response`] builds a 200 response with `Content-Type: application/json`.
//! Add headers or change the status with tiny_http's `with_header` and
//! `with_status_code`, then pass it to `request.respond`. [`respond_json`] does
//! that send itself.
//!
//! There is no default framing. Pass [`Framing`] every time.
//!
//! - [`Framing::Chunked`] does not walk the value twice. A failure is hard for
//!   the client to see: tiny_http's chunked encoder writes the end marker when
//!   it is dropped, including after an error and while unwinding, so the client
//!   receives a finished chunked body of truncated JSON. HTTP still reports
//!   success.
//! - [`Framing::Sized`] walks the value once for `Content-Length` and again to
//!   send it. A panic or a length change leaves the body shorter than
//!   `Content-Length`. Prefer sized responses when the client must be able to
//!   tell a failure from success. That is not a complete guarantee: tiny_http
//!   keeps the socket open, and the next response on it can be written into
//!   the gap (see below).
//!
//! The sized guarantee has one exception. If the request's `TE` header names
//! `chunked`, tiny_http sends a chunked response even when this helper set a
//! length. The reader stays sized, so a length change is still an error, and
//! the end marker is still written.
//!
//! # Empty statuses
//!
//! [`respond_json`] with status 1xx, 204 or 304 sends `Response::empty` and
//! does not walk the value. [`json_response`] cannot do that, because the
//! caller sets the status after it returns. For 1xx, 204 and 304, build the
//! response with `Response::empty`. What tiny_http does instead depends on
//! the framing:
//!
//! - [`Framing::Chunked`] has no length, and tiny_http forces identity for
//!   1xx and 204. It buffers the whole JSON with `read_to_end`, discards it,
//!   and sends a `Content-Length` for that buffer. RFC 7230 forbids
//!   `Content-Length` on 1xx and 204.
//! - [`Framing::Sized`] already has a length, so the body is not buffered
//!   again. tiny_http still sends that `Content-Length` on the 1xx or 204
//!   response, which RFC 7230 forbids, and then discards the body.
//!
//! If [`respond_json`] returns an error before responding, it drops the
//! `Request`, and tiny_http sends an empty 500. Do not try to respond a second
//! time.
//!
//! # `ResponseBox`
//!
//! Handlers that return `Response<Box<dyn Read + Send>>` cannot box a
//! [`JsonReader`]. The reader is not [`Send`].
//! Take the `Request` and call [`respond_json`], or build the response with
//! [`json_response`] and call `respond`, instead of boxing it.
//!
//! # Behaviours to know when skipping these helpers
//!
//! A [`JsonReader`] is any other `Read`, and it
//! works as a tiny_http body without this module. The helper exists because a
//! few of tiny_http's choices are easy to miss:
//!
//! - The chunked threshold defaults to 32 KiB. `data_length: Some(len)` does
//!   not produce a `Content-Length` header for a body of 32 KiB or more.
//!   `with_chunked_threshold(usize::MAX)` does.
//! - An identity body with no length makes tiny_http buffer the whole body
//!   with `read_to_end` before sending. That is HTTP/1.0, a `TE` header that
//!   resolves to `identity`, and a 1xx or 204 status with no length. For
//!   `HEAD`, and for that 1xx or 204, the buffer is then thrown away, and
//!   tiny_http still sends `Content-Length`. A 1xx or 204 that already has a
//!   length is not buffered, but the `Content-Length` is still sent, which
//!   RFC 7230 forbids. [`Framing::Chunked`] switches to a sized body for
//!   HTTP/1.0 and for `TE: identity`, which is the case this helper can see.
//!   It does not do that for 1xx or 204: [`respond_json`] sends an empty
//!   response instead, and [`json_response`] cannot, because the status is
//!   set afterwards.
//! - An identity body is copied until end of file. tiny_http does not stop at
//!   `Content-Length`. A reader that produces too many bytes corrupts the
//!   connection, and one that produces too few leaves the client waiting.
//! - The chunked encoder writes `0\r\n\r\n` in `Drop`, including after a
//!   failed `read` and while unwinding.
//! - Dropping a `Request` without responding sends an empty 500.
//! - After `respond` returns an error other than a closed connection, tiny_http
//!   0.12 keeps the socket and will read another request on it. A
//!   `Connection: close` response header does not change that: tiny_http drops
//!   `Connection` headers on a response. The failed response is not flushed:
//!   `respond` returns before `flush`, and the writer's `Drop` does not flush,
//!   so the bytes stay in the 1 KiB buffer until a later flush or until the
//!   connection is dropped. A client waiting on `Content-Length` sees a stall
//!   while the connection is idle. If the client pipelined another request,
//!   tiny_http writes that response into the same buffer. The client counts
//!   those bytes toward the short `Content-Length`, so the first body can look
//!   complete and be corrupt, and the next response is lost or desynchronised.
//! - Both the identity and the chunked path read the body in 8 KiB pieces.
//!   That is `std::io::copy`'s buffer. The 1 KiB `BufWriter` underneath does
//!   not shrink it.
//!
//! Requires the `tiny_http` feature and Rust 1.78. It does not support `wasm32`.

#![deny(unsafe_code)]

use std::io::{self, ErrorKind};

use miniserde::ser::Serialize;

use super::JsonReader;

/// How a tiny_http JSON response is framed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Framing {
    /// No `Content-Length`. The value is walked once, while the response is
    /// sent. On HTTP/1.0, and when the request's `TE` header resolves to
    /// `identity` the way tiny_http 0.12 does, this helper switches to
    /// [`Framing::Sized`]. An unsized identity body makes tiny_http buffer the
    /// whole JSON.
    Chunked,
    /// `Content-Length` from one length pass, and tiny_http's chunked threshold
    /// raised so the length is actually sent. The value is walked again while
    /// the response is sent.
    Sized,
}

/// A 200 response with `Content-Type: application/json` and `framing`.
///
/// The request is borrowed to read its HTTP version and `TE` header. The
/// method is not consulted: a `HEAD` is still given a reader, and tiny_http
/// drops that reader unread when the response has a length. The response
/// borrows `value`, so the caller can move `request` into `respond` afterwards.
///
/// `T: Sized` for the same reason as [`JsonReader::new`]: the reader stores
/// `&dyn Serialize`. A caller holding `s: &str`, a slice or `&dyn Serialize`
/// passes `json_response(request, &s, framing)`. [`respond_json`] accepts
/// `T: ?Sized`.
///
/// For status 1xx, 204 and 304 use `Response::empty` instead. The caller sets
/// the status after this returns. With [`Framing::Chunked`], tiny_http then
/// buffers the whole JSON for 1xx and 204, discards it, and sends a
/// `Content-Length`. With [`Framing::Sized`] it does not buffer again, but it
/// still sends `Content-Length` on the 1xx or 204 response. RFC 7230 forbids
/// that header on those statuses.
///
/// # Errors
///
/// On HTTP/1.0, and when `TE` resolves to `identity`, a sized body whose
/// length is `usize::MAX` or more returns
/// [`ErrorKind::InvalidInput`]. tiny_http
/// would buffer that body. On HTTP/1.1 without that `TE` the same length is
/// sent chunked, with the reader still sized. This only comes up on 32-bit
/// targets.
pub fn json_response<'v, T: Serialize>(
    request: &::tiny_http::Request,
    value: &'v T,
    framing: Framing,
) -> io::Result<::tiny_http::Response<JsonReader<'v>>> {
    let http10 = *request.http_version() <= ::tiny_http::HTTPVersion(1, 0);
    // tiny_http picks identity for HTTP/1.0 and for a `TE` header whose
    // highest-priority known encoding is `identity`. An identity body with no
    // length is buffered with `read_to_end` before any byte is sent.
    let forces_identity = http10 || te_requests_identity(request.headers());
    let sized = match framing {
        Framing::Sized => true,
        Framing::Chunked => forces_identity,
    };
    if !sized {
        return Ok(assemble(JsonReader::new(value), None, false));
    }
    let reader = JsonReader::sized(value);
    let len = reader
        .content_length()
        .expect("a sized reader has a content length");
    if len >= usize::MAX as u64 {
        if forces_identity {
            return Err(io::Error::new(
                ErrorKind::InvalidInput,
                "JSON length does not fit in a Content-Length, and tiny_http would buffer the body",
            ));
        }
        return Ok(assemble(reader, None, false));
    }
    Ok(assemble(reader, Some(len as usize), true))
}

/// [`json_response`] with `status`, then `request.respond`.
///
/// Status 1xx, 204 and 304 send an empty response and do not walk `value`.
///
/// # Errors
///
/// The [`json_response`] errors, plus whatever `respond` returns. An error
/// before the response is sent drops `request`, and tiny_http answers with an
/// empty 500.
pub fn respond_json<T: Serialize + ?Sized>(
    request: ::tiny_http::Request,
    status: impl Into<::tiny_http::StatusCode>,
    value: &T,
    framing: Framing,
) -> io::Result<()> {
    let status = status.into();
    if is_bodyless(status) {
        return request.respond(::tiny_http::Response::empty(status));
    }
    let value = &value;
    let response = json_response(&request, value, framing)?.with_status_code(status);
    request.respond(response)
}

/// `true` when tiny_http 0.12 would choose identity because of `TE`.
///
/// Same rules as `choose_transfer_encoding`: split on commas, honour `q`,
/// ignore `q=0`, skip names other than `identity` and `chunked`, and take the
/// first remaining name in descending `q` order. `sort_by` is stable, so equal
/// `q` values keep their original order.
///
/// Any `q=NaN` counts as identity. `"NaN".parse::<f32>()` succeeds, and NaN has
/// no order: `slice::sort_by` can panic on a long header, and tiny_http's choice
/// for a short one is arbitrary. A sized body is safe whichever it picks.
/// tiny_http 0.12 panics on such a long header too, but only that request's
/// thread unwinds. A panic here first would drop the unanswered `Request`,
/// panic again in its `Drop`, and abort the process.
fn te_requests_identity(headers: &[::tiny_http::Header]) -> bool {
    let Some(value) = headers
        .iter()
        .find(|header| header.field.equiv("TE"))
        .map(|header| header.value.as_str())
    else {
        return false;
    };
    let mut parsed: Vec<(&str, f32)> = value
        .split(',')
        .filter_map(|element| {
            let mut params = element.split(';');
            let name = params.next()?.trim();
            let mut q = 1.0_f32;
            for param in params {
                let param = param.trim_start();
                if let Some(number) = param.strip_prefix("q=") {
                    if let Ok(parsed) = number.trim().parse::<f32>() {
                        q = parsed;
                        break;
                    }
                }
            }
            Some((name, q))
        })
        .collect();
    if parsed.iter().any(|(_, q)| q.is_nan()) {
        return true;
    }
    parsed.sort_by(|left, right| right.1.total_cmp(&left.1));
    for (name, q) in parsed {
        if q <= 0.0 {
            continue;
        }
        if name.eq_ignore_ascii_case("identity") {
            return true;
        }
        if name.eq_ignore_ascii_case("chunked") {
            return false;
        }
    }
    false
}

fn is_bodyless(status: ::tiny_http::StatusCode) -> bool {
    let code = status.0;
    (100..200).contains(&code) || code == 204 || code == 304
}

fn assemble<'v>(
    reader: JsonReader<'v>,
    data_length: Option<usize>,
    raise_threshold: bool,
) -> ::tiny_http::Response<JsonReader<'v>> {
    let response = ::tiny_http::Response::new(
        ::tiny_http::StatusCode(200),
        vec![content_type()],
        reader,
        data_length,
        None,
    );
    if raise_threshold {
        response.with_chunked_threshold(usize::MAX)
    } else {
        response
    }
}

fn content_type() -> ::tiny_http::Header {
    ::tiny_http::Header::from_bytes(&b"Content-Type"[..], &b"application/json"[..])
        .expect("Content-Type: application/json is valid")
}

#[cfg(test)]
mod tests {
    use super::te_requests_identity;

    fn te(value: &str) -> ::tiny_http::Header {
        ::tiny_http::Header::from_bytes(&b"TE"[..], value.as_bytes()).expect("TE header")
    }

    #[test]
    fn nan_q_is_identity_and_infinite_q_sorts_first() {
        assert!(te_requests_identity(&[te("identity;q=NaN")]));
        assert!(te_requests_identity(&[te("chunked;q=NaN")]));
        assert!(te_requests_identity(&[te("identity;q=NaN, chunked;q=2")]));
        assert!(te_requests_identity(&[te("identity;q=inf")]));
        assert!(te_requests_identity(&[te("chunked, identity;q=inf")]));
        assert!(te_requests_identity(&[te("chunked;q=2.0, identity;q=inf")]));
        assert!(!te_requests_identity(&[te("identity, chunked;q=inf")]));

        // Alternating valid q and NaN. 21 items is enough for driftsort to
        // panic when NaN is ordered with `partial_cmp`.
        let mut parts = Vec::new();
        for i in 0..21 {
            match i % 3 {
                0 => parts.push("identity;q=1.0"),
                1 => parts.push("gzip;q=NaN"),
                _ => parts.push("chunked;q=0.5"),
            }
        }
        assert!(te_requests_identity(&[te(&parts.join(","))]));
    }
}
