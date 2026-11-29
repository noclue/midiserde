//! [`JsonBody`] exchanges empty and filled buffers with one pinned producer.

use std::fmt;
use std::pin::Pin;
use std::sync::Arc;
use std::task::{Context, Poll};

use bytes::Bytes;
use http_body::{Frame, SizeHint};
use miniserde::ser::Serialize;
use tokio::sync::mpsc;
use tokio::sync::mpsc::error::TrySendError;
use tokio_util::task::LocalPoolHandle;

use super::pool::{BufferPool, ChunkLease};
use super::worker::{self, Filled};
use super::StreamError;

/// Streaming JSON body.
///
/// The value is owned by a producer task pinned to one worker thread.
/// `poll_frame` only exchanges buffers with that task.
pub struct JsonBody {
    jobs: mpsc::Sender<ChunkLease>,
    replies: mpsc::Receiver<Filled>,
    pool: Arc<BufferPool>,
    /// Defensive. `None` only in hand-polled unit tests.
    _workers: Option<LocalPoolHandle>,
    body_id: u64,
    expected_total: Option<u64>,
    emitted_bytes: u64,
    in_flight: bool,
    done: bool,
}

impl JsonBody {
    pub(crate) fn spawn<T>(
        value: T,
        pool: Arc<BufferPool>,
        expected_total: Option<u64>,
        workers: LocalPoolHandle,
    ) -> Self
    where
        T: Serialize + Send + 'static,
    {
        let (jobs_tx, jobs_rx) = mpsc::channel(1);
        let (replies_tx, replies_rx) = mpsc::channel(1);
        drop(workers.spawn_pinned(move || worker::produce(value, jobs_rx, replies_tx)));
        Self::from_channels(jobs_tx, replies_rx, pool, Some(workers), expected_total)
    }

    /// Body plus the producer future, with no worker thread.
    ///
    /// Tests poll both on one thread. The future is `!Send` and `'static`.
    #[cfg(test)]
    pub(crate) fn detached<T>(
        value: T,
        pool: Arc<BufferPool>,
        expected_total: Option<u64>,
    ) -> (Self, Pin<Box<dyn std::future::Future<Output = ()>>>)
    where
        T: Serialize + 'static,
    {
        let (jobs_tx, jobs_rx) = mpsc::channel(1);
        let (replies_tx, replies_rx) = mpsc::channel(1);
        let producer = Box::pin(worker::produce(value, jobs_rx, replies_tx));
        let body = Self::from_channels(jobs_tx, replies_rx, pool, None, expected_total);
        (body, producer)
    }

    fn from_channels(
        jobs: mpsc::Sender<ChunkLease>,
        replies: mpsc::Receiver<Filled>,
        pool: Arc<BufferPool>,
        workers: Option<LocalPoolHandle>,
        expected_total: Option<u64>,
    ) -> Self {
        let body_id = pool.alloc_body_id();
        Self {
            jobs,
            replies,
            pool,
            _workers: workers,
            body_id,
            expected_total,
            emitted_bytes: 0,
            in_flight: false,
            done: false,
        }
    }
}

impl Drop for JsonBody {
    fn drop(&mut self) {
        self.pool.deregister(self.body_id);
    }
}

impl fmt::Debug for JsonBody {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("JsonBody")
            .field("body_id", &self.body_id)
            .field("expected_total", &self.expected_total)
            .field("emitted_bytes", &self.emitted_bytes)
            .field("in_flight", &self.in_flight)
            .field("done", &self.done)
            .finish_non_exhaustive()
    }
}

const _: fn() = || {
    fn assert_auto<T: Send + Sync + Unpin>() {}
    assert_auto::<JsonBody>();
};

impl http_body::Body for JsonBody {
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
        if !this.in_flight {
            let Some(lease) = this.pool.acquire(this.body_id, cx.waker()) else {
                return Poll::Pending;
            };
            match this.jobs.try_send(lease) {
                Ok(()) => {}
                Err(TrySendError::Closed(_)) => {
                    this.done = true;
                    return Poll::Ready(Some(Err(StreamError::SerializerStopped)));
                }
                Err(TrySendError::Full(_)) => {
                    debug_assert!(false, "job channel full");
                    this.done = true;
                    return Poll::Ready(Some(Err(StreamError::SerializerStopped)));
                }
            }
            this.in_flight = true;
        }
        match this.replies.poll_recv(cx) {
            Poll::Pending => Poll::Pending,
            Poll::Ready(None) => {
                this.done = true;
                this.in_flight = false;
                Poll::Ready(Some(Err(StreamError::SerializerStopped)))
            }
            Poll::Ready(Some(filled)) => {
                this.in_flight = false;
                this.done = filled.last;
                this.emitted_bytes += filled.lease.buf.len() as u64;
                debug_assert!(
                    !filled.lease.buf.is_empty(),
                    "fill_chunk returned an empty chunk before the body finished"
                );
                if let Some(expected) = this.expected_total {
                    // Once an `Ok` frame brings the total to `expected`, hyper
                    // is at EOF and drops the body without polling again.
                    if this.emitted_bytes > expected
                        || (this.emitted_bytes == expected) != this.done
                    {
                        this.done = true;
                        let actual = this.emitted_bytes;
                        return Poll::Ready(Some(Err(StreamError::LengthMismatch {
                            expected,
                            actual,
                        })));
                    }
                }
                Poll::Ready(Some(Ok(Frame::data(Bytes::from_owner(filled.lease)))))
            }
        }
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
