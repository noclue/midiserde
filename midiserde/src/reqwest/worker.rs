//! One pinned producer task per streaming body.
//!
//! The future is intentionally `!Send`: it is created on a worker and never
//! leaves that thread. [`super::body`] spawns one per body.

use miniserde::ser::Serialize;
use tokio::sync::mpsc;
use tokio::sync::mpsc::error::TrySendError;

use super::pool::ChunkLease;
use super::ser::SerializerState;

pub(crate) struct Filled {
    pub(crate) lease: ChunkLease,
    pub(crate) last: bool,
}

/// Runs on one thread for its whole life.
pub(crate) async fn produce<T: Serialize>(
    value: T,
    mut jobs: mpsc::Receiver<ChunkLease>,
    replies: mpsc::Sender<Filled>,
) {
    let mut state = SerializerState::new(&value);
    while let Some(mut lease) = jobs.recv().await {
        // A job can still be queued after the body was dropped.
        if replies.is_closed() {
            break;
        }
        let limit = lease.buffer_size();
        state.fill_chunk(&mut lease.buf, limit);
        let last = state.is_finished();
        match replies.try_send(Filled { lease, last }) {
            Ok(()) => {}
            // The body is gone. The lease in the error returns to the pool.
            Err(TrySendError::Closed(_)) => break,
            // At most one lease is in the exchange.
            Err(TrySendError::Full(_)) => unreachable!("reply channel full"),
        }
        if last {
            break;
        }
        // Let other producers on this worker run.
        tokio::task::yield_now().await;
    }
}

pub(crate) fn shared_workers() -> tokio_util::task::LocalPoolHandle {
    use std::sync::OnceLock;
    static SHARED: OnceLock<tokio_util::task::LocalPoolHandle> = OnceLock::new();
    SHARED
        .get_or_init(|| tokio_util::task::LocalPoolHandle::new(default_worker_count()))
        .clone()
}

pub(crate) fn dedicated_workers(count: usize) -> tokio_util::task::LocalPoolHandle {
    tokio_util::task::LocalPoolHandle::new(count)
}

fn default_worker_count() -> usize {
    std::thread::available_parallelism()
        .map(|n| n.get().min(super::MAX_DEFAULT_WORKER_COUNT))
        .unwrap_or(1)
}

#[cfg(test)]
mod tests {
    use std::cell::Cell;
    use std::future::Future;
    use std::rc::Rc;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::Arc;
    use std::task::{Context, Wake, Waker};

    use miniserde::ser::{Fragment, Seq, Serialize};
    use tokio::sync::mpsc;

    use super::super::pool::BufferPool;
    use super::super::ser;
    use super::{produce, Filled};

    struct CountWake(AtomicUsize);

    impl Wake for CountWake {
        fn wake(self: Arc<Self>) {
            self.0.fetch_add(1, Ordering::SeqCst);
        }
    }

    fn noop() -> Waker {
        Waker::noop().clone()
    }

    fn acquire(pool: &Arc<BufferPool>) -> super::super::pool::ChunkLease {
        pool.acquire(pool.alloc_body_id(), &noop()).expect("buffer")
    }

    fn assert_pool_intact(pool: &Arc<BufferPool>, count: usize) {
        let mut held = Vec::with_capacity(count);
        for _ in 0..count {
            held.push(acquire(pool));
        }
    }

    /// Drive `produce` until it finishes. The caller owns both channel ends
    /// that a body would own.
    fn drain<T: Serialize>(value: T, buffer_size: usize) -> Vec<u8> {
        let pool = BufferPool::eager(2, buffer_size);
        let (jobs_tx, jobs_rx) = mpsc::channel(1);
        let (replies_tx, mut replies_rx) = mpsc::channel(1);
        let mut producer = Box::pin(produce(value, jobs_rx, replies_tx));
        let waker = noop();
        let mut out = Vec::new();
        loop {
            jobs_tx.try_send(acquire(&pool)).expect("job channel");
            let mut cx = Context::from_waker(&waker);
            let polled = producer.as_mut().poll(&mut cx);
            let Filled { lease, last } = replies_rx.try_recv().expect("reply");
            assert!(!lease.buf.is_empty(), "empty chunk");
            if last {
                assert!(polled.is_ready(), "final chunk must not yield");
            } else {
                assert!(polled.is_pending(), "non-final chunk must yield");
                assert_eq!(lease.buf.len(), buffer_size);
            }
            out.extend_from_slice(&lease.buf);
            drop(lease);
            if last {
                break;
            }
        }
        drop(producer);
        drop(jobs_tx);
        drop(replies_rx);
        assert_pool_intact(&pool, 2);
        out
    }

    #[test]
    fn producer_yields_after_non_final_chunk() {
        let pool = BufferPool::eager(1, 8);
        let (jobs_tx, jobs_rx) = mpsc::channel(1);
        let (replies_tx, mut replies_rx) = mpsc::channel(1);
        let mut producer = Box::pin(produce(
            "hello world, this is longer".to_owned(),
            jobs_rx,
            replies_tx,
        ));
        jobs_tx.try_send(acquire(&pool)).expect("queue job");

        let wakes = Arc::new(CountWake(AtomicUsize::new(0)));
        let waker = Waker::from(Arc::clone(&wakes));
        let mut cx = Context::from_waker(&waker);
        let polled = producer.as_mut().poll(&mut cx);

        assert!(polled.is_pending(), "yield_now returns Pending");
        assert!(
            wakes.0.load(Ordering::SeqCst) >= 1,
            "yield_now must wake; Pending alone is also what recv does"
        );
        let filled = replies_rx.try_recv().expect("non-final reply");
        assert!(!filled.last);
        assert_eq!(filled.lease.buf.len(), 8);
    }

    /// `!Send` iterator: it holds an `Rc` and yields a `BorrowPoint` stored
    /// inside its own `Box`. Child iterators keep references into that box
    /// across stack growth.
    struct Pit {
        slot: Box<BorrowPoint>,
    }

    #[derive(Clone)]
    struct BorrowPoint {
        text: String,
        deeper: Option<Box<BorrowPoint>>,
    }

    struct OwnedIter {
        rc: Rc<u8>,
        slot: Box<BorrowPoint>,
        step: u8,
    }

    struct BorrowIter<'a> {
        rc: Rc<u8>,
        text: &'a str,
        deeper: Option<&'a BorrowPoint>,
        step: u8,
    }

    impl Serialize for Pit {
        fn begin(&self) -> Fragment<'_> {
            Fragment::Seq(Box::new(OwnedIter {
                rc: Rc::new(1),
                slot: Box::new((*self.slot).clone()),
                step: 0,
            }))
        }
    }

    impl Seq for OwnedIter {
        fn next(&mut self) -> Option<&dyn Serialize> {
            let _ = self.rc.as_ref();
            if self.step == 0 {
                self.step = 1;
                Some(&*self.slot)
            } else {
                None
            }
        }
    }

    impl Serialize for BorrowPoint {
        fn begin(&self) -> Fragment<'_> {
            Fragment::Seq(Box::new(BorrowIter {
                rc: Rc::new(1),
                text: &self.text,
                deeper: self.deeper.as_deref(),
                step: 0,
            }))
        }
    }

    impl Seq for BorrowIter<'_> {
        fn next(&mut self) -> Option<&dyn Serialize> {
            let _ = self.rc.as_ref();
            match self.step {
                0 => {
                    self.step = 1;
                    Some(&self.text)
                }
                1 => {
                    self.step = 2;
                    self.deeper.map(|point| point as &dyn Serialize)
                }
                _ => None,
            }
        }
    }

    fn chain(depth: usize) -> BorrowPoint {
        let mut point = BorrowPoint {
            text: "a\"b".to_owned(),
            deeper: None,
        };
        for _ in 1..depth {
            point = BorrowPoint {
                text: "a\"b".to_owned(),
                deeper: Some(Box::new(point)),
            };
        }
        point
    }

    fn pit(depth: usize) -> Pit {
        Pit {
            slot: Box::new(chain(depth)),
        }
    }

    #[test]
    fn self_borrowing_nest_matches_to_string() {
        for buffer_size in [1usize, 7, 64] {
            let value = pit(40);
            let expected = ser::to_string(&value);
            let got = drain(value, buffer_size);
            assert_eq!(got, expected.as_bytes(), "buffer_size {buffer_size}");
        }
    }

    fn cancel_at(bytes_done: usize, drop_producer_first: bool) {
        let pool = BufferPool::eager(2, 1);
        let (jobs_tx, jobs_rx) = mpsc::channel(1);
        let (replies_tx, mut replies_rx) = mpsc::channel(1);
        let mut producer = Box::pin(produce(pit(40), jobs_rx, replies_tx));
        let waker = noop();
        let mut got = 0usize;
        while got < bytes_done {
            jobs_tx.try_send(acquire(&pool)).expect("job");
            let mut cx = Context::from_waker(&waker);
            let polled = producer.as_mut().poll(&mut cx);
            let filled = replies_rx.try_recv().expect("reply");
            got += filled.lease.buf.len();
            let last = filled.last;
            drop(filled);
            if last {
                assert!(polled.is_ready());
                break;
            }
        }
        if drop_producer_first {
            drop(producer);
            drop(jobs_tx);
            drop(replies_rx);
        } else {
            drop(jobs_tx);
            drop(replies_rx);
            drop(producer);
        }
        assert_pool_intact(&pool, 2);
    }

    #[test]
    fn cancel_live_stack_either_drop_order() {
        let expected = ser::to_string(&pit(40));
        let deepest = expected.rfind(r#"["a\"b"]"#).expect("leaf");
        let escape = expected.rfind('\\').expect("escape");
        let closing = expected.rfind(']').expect("close");
        let mid = expected.len() / 2;
        let offsets = [1usize, mid, deepest + 1, escape + 1, closing];
        for offset in offsets {
            cancel_at(offset, false);
            cancel_at(offset, true);
        }
    }

    struct Touch(Rc<Cell<bool>>);

    impl Serialize for Touch {
        fn begin(&self) -> Fragment<'_> {
            self.0.set(true);
            Fragment::Null
        }
    }

    #[test]
    fn queued_job_is_not_serialized_after_the_body_is_gone() {
        let pool = BufferPool::eager(1, 8);
        let (jobs_tx, jobs_rx) = mpsc::channel(1);
        let (replies_tx, replies_rx) = mpsc::channel(1);
        let touched = Rc::new(Cell::new(false));
        let mut producer = Box::pin(produce(Touch(Rc::clone(&touched)), jobs_rx, replies_tx));
        jobs_tx.try_send(acquire(&pool)).expect("queue job");
        drop(replies_rx);
        drop(jobs_tx);
        let waker = noop();
        let mut cx = Context::from_waker(&waker);
        assert!(producer.as_mut().poll(&mut cx).is_ready());
        assert!(!touched.get(), "fill must not run once replies are closed");
        drop(producer);
        assert_pool_intact(&pool, 1);
    }
}
