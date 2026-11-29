//! One body's bounded pool of reusable output buffers.
//!
//! Each body has its own pool, so no body waits for a buffer that another body,
//! or another body's frames, holds. The pool lives in an [`Arc`]: a
//! [`ChunkLease`] returns its buffer from whichever thread drops it, and a
//! frame may outlive its body. The pool and its buffers are freed when the
//! body and all its leases are gone.
//!
//! Dropping a [`ChunkLease`] returns its `Vec` to the pool and wakes every
//! waiter. Waking happens after the mutex is released. The pool still supports
//! several waiters, but only one body now uses each pool.

use std::collections::VecDeque;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::task::Waker;

struct PoolState {
    /// `(buffer, capacity at allocation)`.
    free: Vec<(Vec<u8>, usize)>,
    /// Buffers not yet created.
    unallocated: usize,
    waiters: VecDeque<(u64, Waker)>,
}

pub(crate) struct BufferPool {
    pub(crate) buffer_size: usize,
    state: Mutex<PoolState>,
    next_body_id: AtomicU64,
    stats: Arc<Stats>,
}

/// Running totals for tests. A [`super::BodySerializer`] and its clones share
/// one across the pools of all their bodies.
#[derive(Default)]
pub(crate) struct Stats {
    pending: AtomicUsize,
    alloc: AtomicUsize,
}

impl Stats {
    /// Calls to [`BufferPool::acquire`] that returned `None`.
    pub(crate) fn pending(&self) -> usize {
        self.pending.load(Ordering::Relaxed)
    }

    /// Buffers ever allocated. Not a count of live buffers.
    pub(crate) fn alloc(&self) -> usize {
        self.alloc.load(Ordering::Relaxed)
    }
}

pub(crate) struct ChunkLease {
    pub(crate) buf: Vec<u8>,
    initial_cap: usize,
    pool: Arc<BufferPool>,
}

impl BufferPool {
    /// A pool with its own new [`Stats`].
    pub(crate) fn lazy(count: usize, size: usize) -> Arc<Self> {
        Self::lazy_with_stats(count, size, Arc::default())
    }

    /// A pool that adds to `stats`. It allocates nothing until a buffer is
    /// acquired. The free list starts empty, so a large `count` costs nothing
    /// before it is used.
    pub(crate) fn lazy_with_stats(count: usize, size: usize, stats: Arc<Stats>) -> Arc<Self> {
        Arc::new(Self {
            buffer_size: size,
            state: Mutex::new(PoolState {
                free: Vec::new(),
                unallocated: count,
                waiters: VecDeque::new(),
            }),
            next_body_id: AtomicU64::new(1),
            stats,
        })
    }

    pub(crate) fn alloc_body_id(&self) -> u64 {
        self.next_body_id.fetch_add(1, Ordering::Relaxed)
    }

    #[cfg(test)]
    pub(crate) fn pending_count(&self) -> usize {
        self.stats.pending()
    }

    #[cfg(test)]
    pub(crate) fn alloc_count(&self) -> usize {
        self.stats.alloc()
    }

    fn lock(&self) -> MutexGuard<'_, PoolState> {
        self.state.lock().unwrap_or_else(|err| err.into_inner())
    }

    pub(crate) fn acquire(self: &Arc<Self>, body_id: u64, waker: &Waker) -> Option<ChunkLease> {
        let mut state = self.lock();
        if let Some((buf, initial_cap)) = state.free.pop() {
            state.waiters.retain(|(id, _)| *id != body_id);
            drop(state);
            return Some(ChunkLease {
                buf,
                initial_cap,
                pool: Arc::clone(self),
            });
        }
        if state.unallocated > 0 {
            state.unallocated -= 1;
            state.waiters.retain(|(id, _)| *id != body_id);
            drop(state);
            // Allocate outside the lock. OOM aborts; nothing to roll back.
            self.stats.alloc.fetch_add(1, Ordering::Relaxed);
            let (buf, initial_cap) = allocated_buffer(self.buffer_size);
            return Some(ChunkLease {
                buf,
                initial_cap,
                pool: Arc::clone(self),
            });
        }
        if let Some((_, slot)) = state.waiters.iter_mut().find(|(id, _)| *id == body_id) {
            slot.clone_from(waker);
        } else {
            state.waiters.push_back((body_id, waker.clone()));
        }
        self.stats.pending.fetch_add(1, Ordering::Relaxed);
        None
    }

    pub(crate) fn deregister(&self, body_id: u64) {
        let mut state = self.lock();
        state.waiters.retain(|(id, _)| *id != body_id);
    }
}

fn allocated_buffer(buffer_size: usize) -> (Vec<u8>, usize) {
    let buf = Vec::with_capacity(buffer_size);
    let cap = buf.capacity();
    debug_assert!(cap >= buffer_size);
    (buf, cap)
}

impl AsRef<[u8]> for ChunkLease {
    fn as_ref(&self) -> &[u8] {
        &self.buf
    }
}

impl ChunkLease {
    /// The configured chunk limit. Not the `Vec` capacity.
    pub(crate) fn buffer_size(&self) -> usize {
        self.pool.buffer_size
    }
}

impl Drop for ChunkLease {
    fn drop(&mut self) {
        let mut buf = std::mem::take(&mut self.buf);
        debug_assert_eq!(buf.capacity(), self.initial_cap);
        buf.clear();
        let mut state = self.pool.lock();
        state.free.push((buf, self.initial_cap));
        let first = state.waiters.pop_front().map(|(_, waker)| waker);
        let rest: Vec<Waker> = if state.waiters.is_empty() {
            Vec::new()
        } else {
            state.waiters.drain(..).map(|(_, waker)| waker).collect()
        };
        drop(state);
        // One waiter: wake it directly. Several: if one `wake` panics, still
        // wake the others before the panic continues.
        if rest.is_empty() {
            if let Some(waker) = first {
                waker.wake();
            }
            return;
        }
        let mut wakers = VecDeque::with_capacity(rest.len() + usize::from(first.is_some()));
        if let Some(waker) = first {
            wakers.push_back(waker);
        }
        wakers.extend(rest);
        while let Some(waker) = wakers.pop_front() {
            let mut guard = WakeRest {
                rest: &mut wakers,
                armed: true,
            };
            waker.wake();
            guard.armed = false;
        }
    }
}

/// If `wake` panics, finish waking whoever is left.
struct WakeRest<'a> {
    rest: &'a mut VecDeque<Waker>,
    armed: bool,
}

impl Drop for WakeRest<'_> {
    fn drop(&mut self) {
        if !(self.armed && std::thread::panicking()) {
            return;
        }
        while let Some(waker) = self.rest.pop_front() {
            let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| waker.wake()));
        }
    }
}

#[cfg(test)]
mod tests {
    use std::panic::{catch_unwind, AssertUnwindSafe};
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::Arc;
    use std::task::{Wake, Waker};

    use super::BufferPool;

    struct WakeState {
        panic: bool,
        hit: AtomicBool,
    }

    impl Wake for WakeState {
        fn wake(self: Arc<Self>) {
            if self.panic {
                panic!("waker");
            }
            self.hit.store(true, Ordering::SeqCst);
        }
    }

    fn waker(state: &Arc<WakeState>) -> Waker {
        Waker::from(Arc::clone(state))
    }

    #[test]
    fn panicking_waker_does_not_strand_the_others() {
        let pool = BufferPool::lazy(1, 8);
        let holder = pool.alloc_body_id();
        let first = pool.alloc_body_id();
        let second = pool.alloc_body_id();
        let quiet = Arc::new(WakeState {
            panic: false,
            hit: AtomicBool::new(false),
        });
        let lease = pool.acquire(holder, &waker(&quiet)).unwrap();
        let panics = Arc::new(WakeState {
            panic: true,
            hit: AtomicBool::new(false),
        });
        let survives = Arc::new(WakeState {
            panic: false,
            hit: AtomicBool::new(false),
        });
        assert!(pool.acquire(first, &waker(&panics)).is_none());
        assert!(pool.acquire(second, &waker(&survives)).is_none());

        let panicked = catch_unwind(AssertUnwindSafe(|| drop(lease)));
        assert!(panicked.is_err());
        assert!(survives.hit.load(Ordering::SeqCst));
        assert!(pool.acquire(holder, &waker(&quiet)).is_some());
    }
}
