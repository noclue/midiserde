//! [`JsonBody`] exchanges empty and filled chunks with one pinned producer.

use std::fmt;
use std::pin::Pin;
use std::sync::Arc;
use std::task::{Context, Poll};

use bytes::Bytes;
use http_body::{Frame, SizeHint};
use miniserde::ser::Serialize;
use tokio::sync::mpsc;
use tokio::sync::mpsc::error::TrySendError;
use tokio::sync::{OwnedSemaphorePermit, Semaphore};
use tokio_util::sync::PollSemaphore;
use tokio_util::task::LocalPoolHandle;

use super::worker::{self, Filled};
use super::{LengthMismatch, StreamError};

/// One chunk of output. Its permit returns when the frame that owns it is dropped.
pub(crate) struct Chunk {
    pub(crate) buf: Vec<u8>,
    _permit: OwnedSemaphorePermit,
}

impl AsRef<[u8]> for Chunk {
    fn as_ref(&self) -> &[u8] {
        &self.buf
    }
}

impl Chunk {
    /// Takes one permit and allocates a chunk. The caller must hold a free permit.
    #[cfg(test)]
    pub(crate) fn for_test(permits: &Arc<Semaphore>, size: usize) -> Self {
        let permit = Arc::clone(permits)
            .try_acquire_owned()
            .expect("test permit");
        Self {
            buf: Vec::with_capacity(size),
            _permit: permit,
        }
    }
}

/// Streaming JSON body.
///
/// Attach it as in the [quick start](crate::stream#quick-start).
/// The value is owned by a producer task pinned to one worker thread.
/// `poll_frame` only exchanges chunks with that task.
pub struct JsonBody {
    /// `None` once the body has ended, so a parked producer exits and drops the value.
    jobs: Option<mpsc::Sender<Chunk>>,
    replies: mpsc::Receiver<Filled>,
    permits: PollSemaphore,
    buffer_size: usize,
    /// Defensive. `None` only in hand-polled unit tests.
    _workers: Option<LocalPoolHandle>,
    expected_total: Option<u64>,
    emitted_bytes: u64,
    in_flight: bool,
    done: bool,
}

impl JsonBody {
    pub(crate) fn spawn<T>(
        value: T,
        count: usize,
        size: usize,
        expected_total: Option<u64>,
        workers: LocalPoolHandle,
    ) -> Self
    where
        T: Serialize + Send + 'static,
    {
        let (jobs_tx, jobs_rx) = mpsc::channel(1);
        let (replies_tx, replies_rx) = mpsc::channel(1);
        let permits = semaphore(count);
        drop(workers.spawn_pinned(move || worker::produce(value, size, jobs_rx, replies_tx)));
        Self::from_channels(
            jobs_tx,
            replies_rx,
            permits,
            size,
            Some(workers),
            expected_total,
        )
    }

    /// Body plus the producer future, with no worker thread.
    ///
    /// Tests poll both on one thread. The future is `!Send` and `'static`.
    #[cfg(test)]
    pub(crate) fn detached<T>(
        value: T,
        count: usize,
        size: usize,
        expected_total: Option<u64>,
    ) -> (Self, Pin<Box<dyn std::future::Future<Output = ()>>>)
    where
        T: Serialize + 'static,
    {
        let (jobs_tx, jobs_rx) = mpsc::channel(1);
        let (replies_tx, replies_rx) = mpsc::channel(1);
        let permits = semaphore(count);
        let producer = Box::pin(worker::produce(value, size, jobs_rx, replies_tx));
        let body = Self::from_channels(jobs_tx, replies_rx, permits, size, None, expected_total);
        (body, producer)
    }

    /// The semaphore that limits this body's live chunks.
    ///
    /// Take it before dropping the body. Permits return when the frames are dropped.
    #[cfg(test)]
    pub(crate) fn permits(&self) -> Arc<Semaphore> {
        self.permits.clone_inner()
    }

    fn from_channels(
        jobs: mpsc::Sender<Chunk>,
        replies: mpsc::Receiver<Filled>,
        permits: PollSemaphore,
        buffer_size: usize,
        workers: Option<LocalPoolHandle>,
        expected_total: Option<u64>,
    ) -> Self {
        Self {
            jobs: Some(jobs),
            replies,
            permits,
            buffer_size,
            _workers: workers,
            expected_total,
            emitted_bytes: 0,
            in_flight: false,
            done: false,
        }
    }
}

fn semaphore(count: usize) -> PollSemaphore {
    PollSemaphore::new(Arc::new(Semaphore::new(count.min(Semaphore::MAX_PERMITS))))
}

impl fmt::Debug for JsonBody {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("JsonBody")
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

impl JsonBody {
    /// Ends the body with `err`. Dropping the job sender lets a producer parked
    /// on it exit and drop the value now, not when the body is dropped.
    fn fail(&mut self, err: StreamError) -> Poll<Option<Result<Frame<Bytes>, StreamError>>> {
        self.done = true;
        self.jobs = None;
        Poll::Ready(Some(Err(err)))
    }
}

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
            let permit = std::task::ready!(this.permits.poll_acquire(cx))
                .expect("the body never closes its semaphore");
            let chunk = Chunk {
                buf: Vec::with_capacity(this.buffer_size),
                _permit: permit,
            };
            let jobs = this
                .jobs
                .as_ref()
                .expect("jobs is present until the body ends");
            match jobs.try_send(chunk) {
                Ok(()) => {}
                Err(TrySendError::Closed(_)) => {
                    return this.fail(StreamError::SerializerStopped);
                }
                Err(TrySendError::Full(_)) => {
                    debug_assert!(false, "job channel full");
                    return this.fail(StreamError::SerializerStopped);
                }
            }
            this.in_flight = true;
        }
        match this.replies.poll_recv(cx) {
            Poll::Pending => Poll::Pending,
            Poll::Ready(None) => {
                this.in_flight = false;
                this.fail(StreamError::SerializerStopped)
            }
            Poll::Ready(Some(filled)) => {
                this.in_flight = false;
                this.done = filled.last;
                let total = this.emitted_bytes + filled.chunk.buf.len() as u64;
                debug_assert!(
                    !filled.chunk.buf.is_empty(),
                    "fill_chunk returned an empty chunk before the body finished"
                );
                if let Some(expected) = this.expected_total {
                    // Once an `Ok` frame brings the total to `expected`, hyper
                    // is at EOF and drops the body without polling again.
                    if total > expected || (total == expected) != this.done {
                        // `actual` counts the withheld chunk. A too-long output
                        // found exactly at `expected` still has at least one
                        // more byte, so report that lower bound as `expected + 1`.
                        let actual = if total == expected {
                            expected + 1
                        } else {
                            total
                        };
                        return this.fail(StreamError::LengthMismatch(LengthMismatch {
                            expected,
                            actual,
                        }));
                    }
                }
                this.emitted_bytes = total;
                if this.done {
                    this.jobs = None;
                }
                Poll::Ready(Some(Ok(Frame::data(Bytes::from_owner(filled.chunk)))))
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
