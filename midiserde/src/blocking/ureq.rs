//! [`ureq`](::ureq) helpers for a JSON request body.
//!
//! [`RequestBuilderExt::send_json_stream`] sends a chunked body.
//! [`RequestBuilderExt::send_json_stream_sized`] sets `Content-Length` from one
//! length pass. Both set `Content-Type: application/json` when the builder does
//! not already have a `Content-Type`.
//!
//! The helpers set the framing themselves. A `Content-Length` or
//! `Transfer-Encoding` header already on the builder is an error, whatever its
//! value: ureq and the protocol crate do not parse those headers the same way,
//! so accepting a caller's value can produce a request both sides reject. Set
//! the headers by hand when the framing has to be something else:
//!
//! ```no_run
//! # fn send(agent: ureq::Agent, url: &str, value: &[u32]) -> Result<(), ureq::Error> {
//! let mut body = midiserde::blocking::to_reader(&value);
//! agent
//!     .post(url)
//!     .header("content-type", "application/json")
//!     .send(ureq::SendBody::from_reader(&mut body))?;
//! # Ok(())
//! # }
//! ```
//!
//! A length change on the sized helper reaches the caller as
//! [`ureq::Error::Io`](::ureq::Error::Io) with
//! [`ErrorKind::InvalidData`](std::io::ErrorKind::InvalidData). The inner error
//! downcasts to [`LengthMismatch`](crate::blocking::LengthMismatch). The length
//! pass runs before the connection is opened. A panic there leaves the call
//! before any I/O.
//!
//! The `ureq` feature depends on ureq 3.6 or newer. The send-loop behaviour
//! below was measured on ureq 3.6.0 and is not a promise about other 3.x
//! releases. That version keeps calling `read` if a reader returns `Ok(0)`
//! before a `Content-Length` the caller set by hand. These helpers never do
//! that: a sized reader fails before it would hand over the last declared
//! byte, and a caller-supplied length is rejected. After a read error or a
//! panic in `read`, ureq 3.6.0 drops the connection, so the next request opens
//! a new one.
//!
//! ureq does not follow a 307 or 308 for a request that has a body, so these
//! helpers do not read the value twice for a redirect. The caller gets
//! [`ureq::Error::RedirectFailed`](::ureq::Error::RedirectFailed).
//!
//! Requires the `ureq` feature and Rust 1.85. It does not support `wasm32`.

#![deny(unsafe_code)]

use std::io::{self, ErrorKind};

use miniserde::ser::Serialize;

use super::JsonReader;

/// Adds a JSON body to a [`ureq`](::ureq) request that already has a body.
pub trait RequestBuilderExt {
    /// Send `value` as a chunked JSON body.
    ///
    /// The value is not walked until ureq reads the body. A `Content-Length`
    /// or `Transfer-Encoding` header already set on the builder is an error,
    /// returned before that walk.
    fn send_json_stream<T: Serialize + ?Sized>(
        self,
        value: &T,
    ) -> Result<::ureq::http::Response<::ureq::Body>, ::ureq::Error>;

    /// Send `value` as a JSON body with `Content-Length`.
    ///
    /// The length comes from one pass over `value`, inside this call, before
    /// the request is sent. A panic in that pass leaves this function before
    /// any I/O. A `Content-Length` or `Transfer-Encoding` header already set
    /// on the builder is an error, returned before that pass.
    fn send_json_stream_sized<T: Serialize + ?Sized>(
        self,
        value: &T,
    ) -> Result<::ureq::http::Response<::ureq::Body>, ::ureq::Error>;
}

impl RequestBuilderExt for ::ureq::RequestBuilder<::ureq::typestate::WithBody> {
    fn send_json_stream<T: Serialize + ?Sized>(
        self,
        value: &T,
    ) -> Result<::ureq::http::Response<::ureq::Body>, ::ureq::Error> {
        let builder = match checked(self)? {
            Checked::Broken(builder) | Checked::Ready(builder) => builder,
        };
        let value = &value;
        let mut reader = JsonReader::new(value);
        builder.send(::ureq::SendBody::from_reader(&mut reader))
    }

    fn send_json_stream_sized<T: Serialize + ?Sized>(
        self,
        value: &T,
    ) -> Result<::ureq::http::Response<::ureq::Body>, ::ureq::Error> {
        let builder = match checked(self)? {
            Checked::Broken(builder) => {
                let value = &value;
                let mut reader = JsonReader::new(value);
                return builder.send(::ureq::SendBody::from_reader(&mut reader));
            }
            Checked::Ready(builder) => builder,
        };
        let value = &value;
        let mut reader = JsonReader::sized(value);
        let len = reader
            .content_length()
            .expect("a sized reader has a content length");
        builder
            .header("content-length", len.to_string())
            .send(::ureq::SendBody::from_reader(&mut reader))
    }
}

enum Checked {
    /// The builder already holds an error. Send it as it is, with no length pass.
    Broken(::ureq::RequestBuilder<::ureq::typestate::WithBody>),
    Ready(::ureq::RequestBuilder<::ureq::typestate::WithBody>),
}

fn checked(
    builder: ::ureq::RequestBuilder<::ureq::typestate::WithBody>,
) -> Result<Checked, ::ureq::Error> {
    let has_content_type = {
        let Some(headers) = builder.headers_ref() else {
            return Ok(Checked::Broken(builder));
        };
        if headers.contains_key(::ureq::http::header::CONTENT_LENGTH) {
            return Err(framing_error("content-length"));
        }
        if headers.contains_key(::ureq::http::header::TRANSFER_ENCODING) {
            return Err(framing_error("transfer-encoding"));
        }
        headers.contains_key(::ureq::http::header::CONTENT_TYPE)
    };
    let builder = if has_content_type {
        builder
    } else {
        builder.header("content-type", "application/json")
    };
    Ok(Checked::Ready(builder))
}

fn framing_error(header: &str) -> ::ureq::Error {
    ::ureq::Error::Io(io::Error::new(
        ErrorKind::InvalidInput,
        format!("request already has a {header} header"),
    ))
}
