# Blocking streaming

`midiserde::blocking` writes a `Serialize` value as JSON through `std::io::Read`. [`JsonReader`](https://docs.rs/midiserde/latest/midiserde/blocking/struct.JsonReader.html) borrows the value and fills the buffer passed to `read`, on the caller's thread. It starts no threads, keeps no output buffer of its own, and does not require `Send` or `'static`.

For async transports (reqwest, axum, hyper), see [Streaming JSON over HTTP](./stream.md).

`to_reader` walks the value once, while it is read. `to_sized_reader` walks it once up front, reports that length from `content_length`, and walks it again while it is read. The `ureq` and `tiny_http` features are helpers around that reader. Anything else that takes a `Read` can use the reader directly.

The feature needs Rust 1.78. It supports `wasm32`.

## The value must not change while it is written

A reader assumes two things. Breaking either is a bug in the caller.

- **The value does not change while the body is written.** The reader borrows it, so Rust already forbids changes except through interior mutability. A value another thread mutates can mix two states into one document, and nothing detects that. Stream an immutable snapshot.
- **Serializing it again produces the same bytes.** A sized reader walks once for the length and once to send. A `Serialize` that reads the clock, draws random numbers, or reruns a query breaks this, and so do `skip_serializing_if` and `with` adapters whose answers change.

If the second pass has a different length, `read` returns `ErrorKind::InvalidData` carrying a [`LengthMismatch`](https://docs.rs/midiserde/latest/midiserde/blocking/struct.LengthMismatch.html), instead of the bytes that would make a wrong body look complete. When the body is too short, `actual` is the full short length. When it is too long, `actual` is a lower bound, and a mismatch found exactly at the declared length reports `actual == expected + 1`. A change that keeps the same length is not detected. `to_reader` walks once and checks nothing.

```rust
let mismatch = err
    .get_ref()
    .and_then(|inner| inner.downcast_ref::<midiserde::blocking::LengthMismatch>());
```

A panic in `Serialize` during `read` unwinds to the caller. The reader is then poisoned: every later `read` returns an error, including `read(&mut [])`, because `Ok(0)` would look like a clean end of file and the body would be silently truncated. The reader is not `UnwindSafe`. A panic in the length pass of `to_sized_reader` leaves the constructor before any bytes are sent.

## ureq

```toml
midiserde = { version = "0.1", features = ["ureq"] }
```

The feature needs Rust 1.85, because that is ureq 3.6's own minimum, and it depends on ureq 3.6 or newer. It does not build on `wasm32`. midiserde builds ureq with `default-features = false`, so TLS and the other defaults stay in the application's `Cargo.toml`.

`send_json_stream` sends a chunked body. `send_json_stream_sized` sets `Content-Length` from one length pass, and that pass runs before the connection is opened. Both set `Content-Type: application/json` when that header is absent. A `Content-Length` or `Transfer-Encoding` already on the builder is an error, returned before any walk and before any connection. The helpers own the framing. Set the headers by hand, and pass `ureq::SendBody::from_reader`, when the framing has to be something else.

```rust,ignore
{{#include ../../midiserde_examples/examples/blocking_ureq.rs:send}}
```

ureq does not follow a 307 or 308 for a request that has a body. The caller gets `Error::RedirectFailed`, and the value is not read again. A length change reaches the caller as `ureq::Error::Io` with `ErrorKind::InvalidData`.

These measurements are for ureq 3.6.0. That version keeps calling `read` if a reader returns `Ok(0)` before a `Content-Length` the caller set. A reader that ended after one byte of a declared length of 100 was called more than 1,000 times inside 200 ms. The helpers never do this: a sized reader fails before it would hand over the last declared byte, and a caller-supplied length is rejected. A hand-built `SendBody::from_reader` with a short length can spin on 3.6.0; ureq 3.6.1 returns an error instead. After a read error or a panic in `read`, ureq 3.6.0 drops the connection, so the next request opens a new one.

## tiny_http

```toml
midiserde = { version = "0.1", features = ["tiny_http"] }
```

The feature needs Rust 1.78. It does not build on `wasm32`. midiserde builds tiny_http with `default-features = false`.

There is no default framing. Pass [`Framing`](https://docs.rs/midiserde/latest/midiserde/blocking/tiny_http/enum.Framing.html) every time. Prefer `Framing::Sized` when the client must be able to tell a failure from success.

```rust,ignore
{{#include ../../midiserde_examples/examples/blocking_tiny_http.rs:respond}}
```

`respond_json` with status 1xx, 204, or 304 sends an empty response and does not walk the value. `json_response` cannot do that, because the caller sets the status after it returns. For those statuses, build the response with `Response::empty`. What tiny_http does otherwise depends on the framing. With `Framing::Chunked` it buffers the whole JSON for 1xx and 204, discards it, and sends a `Content-Length` for that buffer. With `Framing::Sized` it does not buffer again, but it still sends `Content-Length` on the 1xx or 204 response. RFC 7230 forbids that header on those statuses.

On HTTP/1.0, including `HEAD`, `Framing::Chunked` is sent as a sized body. The same switch happens when the request's `TE` header resolves to `identity` the way tiny_http 0.12 does: highest `q` first, `q=0` ignored, names other than `identity` and `chunked` skipped. An unsized identity body would make tiny_http buffer the whole JSON with `read_to_end` before sending any of it, including a `HEAD`, where the buffer is then thrown away.

### What a client sees when sending fails

| Failure | Chunked | Sized, identity framing |
|---|---|---|
| `Serialize` panics | Unwinds through tiny_http. The chunked encoder's `Drop` writes `0\r\n\r\n`, so the client sees a correctly ended body of truncated JSON. HTTP still reports success. | Unwinds. There is no end marker. The body is shorter than `Content-Length`. |
| Second pass has a different length | Not checked. | `read` returns `InvalidData` before the last declared bytes, and `respond` returns that error. The body is shorter than `Content-Length`. |

The sized column has one exception. If the request's `TE` header names `chunked`, tiny_http sends a chunked response even when the helper set a length. The reader stays sized, so a length change is still an error, and the end marker is still written.

tiny_http 0.12 does not close the connection when `respond` returns `InvalidData`. It will read and can answer the next request on that socket. A `Connection: close` header on the response does not help: tiny_http drops `Connection` headers when it builds the response, and the helper has no other way to close the socket. The failed response is also not flushed: `respond` returns before `flush`, and the writer's `Drop` does not flush, so the bytes stay in the 1 KiB buffer until a later flush or until the connection is dropped. A client blocked on `Content-Length` sees a stall while the connection is idle. If it pipelined a second request, that response is written into the same buffer. The client counts those bytes toward the remaining `Content-Length`, so the first body can look complete and be corrupt, and the second response is lost or desynchronised.

### `ResponseBox`

Handlers that return `Response<Box<dyn Read + Send>>` cannot box a `JsonReader`. The reader is not `Send`: it holds the iterators `Serialize` builds, and those may be `!Send`. Making it `Send` would require every `Serialize` impl to build only `Send` iterators, which is the constraint blocking I/O avoids. Take the `Request` and call `respond_json`, or build the response with `json_response` and call `respond`.

### tiny_http behaviours to know

A `JsonReader` is any other `Read`, and it works as a tiny_http body without the helper. The helper exists because a few of tiny_http's choices are easy to miss:

- The chunked threshold defaults to 32 KiB. `data_length: Some(len)` does not produce a `Content-Length` for a body of 32 KiB or more. `with_chunked_threshold(usize::MAX)` does. The sized helper sets that.
- An identity body with no length makes tiny_http buffer the whole body with `read_to_end` before sending. That is HTTP/1.0, a `TE` header that resolves to `identity`, and a 1xx or 204 status with no length. For `HEAD`, and for that 1xx or 204, the buffer is then thrown away, and tiny_http still sends `Content-Length`. A 1xx or 204 that already has a length is not buffered, but the `Content-Length` is still sent, which RFC 7230 forbids.
- An identity body is copied until end of file. tiny_http does not stop at `Content-Length`. A reader that produces too many bytes corrupts the connection, and one that produces too few leaves the client waiting.
- The chunked encoder writes `0\r\n\r\n` in `Drop`, including after a failed `read` and while unwinding.
- Dropping a `Request` without responding sends an empty 500. If `respond_json` returns an error before the response is sent, it has dropped the `Request`. Do not try to respond a second time.
- Both the identity path and the chunked path read the body in 8 KiB pieces. That is `std::io::copy`'s buffer. The 1 KiB `BufWriter` underneath does not shrink it: the copy goes through `writer.by_ref()`, and the chunked path also goes through `chunked_transfer::Encoder`. A body of a few thousand bytes is one 8 KiB read plus the read that returns 0.

## Examples

```text
cargo run -p midiserde_examples --example blocking_ureq
cargo run -p midiserde_examples --example blocking_tiny_http
```

`blocking_ureq` talks to `127.0.0.1` with ureq's default features off, so there is no TLS. A real client normally keeps them. The API docs are at [docs.rs](https://docs.rs/midiserde/latest/midiserde/blocking/index.html).
