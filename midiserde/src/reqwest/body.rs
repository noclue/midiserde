//! [`JsonBody`] owns the value it serializes and yields one pool buffer per poll.

use std::fmt;
use std::marker::PhantomData;
use std::pin::Pin;
use std::ptr::NonNull;
use std::sync::Arc;
use std::task::{Context, Poll};

use bytes::Bytes;
use http_body::{Frame, SizeHint};
use miniserde::ser::Serialize;
use sync_wrapper::SyncWrapper;

use super::pool::BufferPool;
use super::ser::SerializerState;
use super::StreamError;
use crate::SendSerialize;

/// Streaming JSON body.
///
/// `T` is stored once, as a single shared borrow captured when the body is
/// built. Polls only advance [`SerializerState`]; they do not re-borrow `T`.
/// The serializer is dropped before `T`, including when a `Serialize` impl
/// panics. It is stored in a [`Box`], so `drop(body)` and other by-value
/// calls do not keep its borrows of `T` alive across the call.
pub struct JsonBody<T> {
    inner: SyncWrapper<BodyInner<T>>,
    pool: Arc<BufferPool>,
    body_id: u64,
    expected_total: Option<u64>,
    emitted_bytes: u64,
    done: bool,
}

/// `serializer` is declared first so it drops before `value`.
///
/// The state sits behind a `Box`. `SerializerState` holds fake-`'static`
/// borrows of `T`. If those borrows were stored inline, moving `JsonBody`
/// (including `drop(body)` or `fn consume(body: JsonBody<T>)`) would protect
/// them for the whole call, and freeing `T` during that call would be
/// undefined behavior. Moving the box only moves a pointer.
struct BodyInner<T> {
    serializer: Box<SerializerState<'static>>,
    /// Owns `T` for the serializer's borrow. Not read after construction;
    /// `Drop` is the use.
    #[allow(dead_code)]
    value: ValueBox<T>,
}

struct ValueBox<T> {
    ptr: NonNull<T>,
    /// `Box<T>` is `Unpin` even when `T` is not, and dropck still treats `T` as owned.
    _owned: PhantomData<Box<T>>,
}

impl<T> JsonBody<T> {
    pub(crate) fn new(value: T, pool: Arc<BufferPool>, expected_total: Option<u64>) -> Self
    where
        T: Serialize + 'static,
    {
        let raw = Box::into_raw(Box::new(value));
        // SAFETY: `raw` owns `T` until `ValueBox` drops, which happens after
        // the boxed serializer (field order). This is the only shared borrow
        // of `T`; later polls touch the serializer and not the pointer. `T`
        // is not moved for the borrow's lifetime. The borrow lives in the
        // box, so moving `JsonBody` does not retag it.
        let root: &'static dyn Serialize = unsafe { &*raw.cast::<T>() };
        let body_id = pool.alloc_body_id();
        Self {
            inner: SyncWrapper::new(BodyInner {
                serializer: Box::new(SerializerState::new(root)),
                value: ValueBox {
                    ptr: unsafe { NonNull::new_unchecked(raw) },
                    _owned: PhantomData,
                },
            }),
            pool,
            body_id,
            expected_total,
            emitted_bytes: 0,
            done: false,
        }
    }
}

impl<T> Drop for ValueBox<T> {
    fn drop(&mut self) {
        // SAFETY: the pointer came from `Box::into_raw` and has not been used
        // to build another box. The boxed serializer has already been dropped,
        // so no borrow of `T` remains.
        drop(unsafe { Box::from_raw(self.ptr.as_ptr()) });
    }
}

impl<T> Drop for JsonBody<T> {
    fn drop(&mut self) {
        self.pool.deregister(self.body_id);
    }
}

impl<T> fmt::Debug for JsonBody<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("JsonBody")
            .field("body_id", &self.body_id)
            .field("expected_total", &self.expected_total)
            .field("emitted_bytes", &self.emitted_bytes)
            .field("done", &self.done)
            .finish_non_exhaustive()
    }
}

unsafe impl<T> Send for BodyInner<T> where T: SendSerialize + Send + Sync {}

impl<T> http_body::Body for JsonBody<T>
where
    T: SendSerialize + Send + Sync,
{
    type Data = Bytes;
    type Error = StreamError;

    fn poll_frame(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
    ) -> Poll<Option<Result<Frame<Self::Data>, Self::Error>>> {
        let this = self.get_mut();
        if this.done {
            return Poll::Ready(None);
        }
        let Some(mut lease) = this.pool.acquire(this.body_id, cx.waker()) else {
            return Poll::Pending;
        };
        let buffer_size = this.pool.buffer_size;

        struct OnUnwind<'a>(&'a mut bool);
        impl Drop for OnUnwind<'_> {
            fn drop(&mut self) {
                if std::thread::panicking() {
                    *self.0 = true;
                }
            }
        }

        {
            let done = &mut this.done;
            let serializer = &mut this.inner.get_mut().serializer;
            let guard = OnUnwind(done);
            serializer.fill_chunk(&mut lease.buf, buffer_size);
            drop(guard);
        }

        this.done = this.inner.get_mut().serializer.is_finished();
        this.emitted_bytes += lease.buf.len() as u64;
        debug_assert!(
            !lease.buf.is_empty(),
            "fill_chunk returned an empty chunk before the body finished"
        );

        if let Some(expected) = this.expected_total {
            // `emitted == expected && !done` must fail on this chunk. Once an
            // `Ok` frame of that length is returned, hyper treats the body as
            // EOF and will not poll again.
            if this.emitted_bytes > expected || (this.emitted_bytes == expected) != this.done {
                this.done = true;
                return Poll::Ready(Some(Err(StreamError::length_mismatch(
                    expected,
                    this.emitted_bytes,
                ))));
            }
        }

        Poll::Ready(Some(Ok(Frame::data(Bytes::from_owner(lease)))))
    }

    fn is_end_stream(&self) -> bool {
        self.done
    }

    fn size_hint(&self) -> SizeHint {
        if self.done {
            SizeHint::with_exact(0)
        } else if let Some(expected) = self.expected_total {
            SizeHint::with_exact(expected - self.emitted_bytes)
        } else {
            SizeHint::default()
        }
    }
}
