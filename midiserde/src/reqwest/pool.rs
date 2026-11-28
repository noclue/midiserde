//! Fixed pool of reusable output buffers.
//!
//! Dropping a [`ChunkLease`] returns its `Vec` to the pool and wakes every
//! body waiting on a buffer. Waking happens after the mutex is released.
//! With `W` bodies sharing one pool, each returned chunk wakes up to `W`
//! tasks (`O(W²)` wakeups across a burst). That is negligible at the pool
//! sizes this type is built for.

use std::collections::VecDeque;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::task::Waker;

struct PoolState {
    /// `(buffer, capacity at allocation)`.
    free: Vec<(Vec<u8>, usize)>,
    /// Buffers not yet created. `0` for an eager [`super::BodySerializer`].
    unallocated: usize,
    waiters: VecDeque<(u64, Waker)>,
}

pub(crate) struct BufferPool {
    pub(crate) buffer_size: usize,
    state: Mutex<PoolState>,
    next_body_id: AtomicU64,
    pending_count: AtomicUsize,
    alloc_count: AtomicUsize,
}

pub(crate) struct ChunkLease {
    pub(crate) buf: Vec<u8>,
    initial_cap: usize,
    pool: Arc<BufferPool>,
}

impl BufferPool {
    pub(crate) fn eager(buffer_count: usize, buffer_size: usize) -> Arc<Self> {
        Self::create(buffer_count, buffer_size, true)
    }

    pub(crate) fn lazy(buffer_count: usize, buffer_size: usize) -> Arc<Self> {
        Self::create(buffer_count, buffer_size, false)
    }

    fn create(buffer_count: usize, buffer_size: usize, eager: bool) -> Arc<Self> {
        let mut free = Vec::with_capacity(buffer_count);
        let (unallocated, alloc_count) = if eager {
            for _ in 0..buffer_count {
                free.push(allocated_buffer(buffer_size));
            }
            (0, buffer_count)
        } else {
            (buffer_count, 0)
        };
        Arc::new(Self {
            buffer_size,
            state: Mutex::new(PoolState {
                free,
                unallocated,
                waiters: VecDeque::new(),
            }),
            next_body_id: AtomicU64::new(1),
            pending_count: AtomicUsize::new(0),
            alloc_count: AtomicUsize::new(alloc_count),
        })
    }

    pub(crate) fn alloc_body_id(&self) -> u64 {
        self.next_body_id.fetch_add(1, Ordering::Relaxed)
    }

    pub(crate) fn pending_count(&self) -> usize {
        self.pending_count.load(Ordering::Relaxed)
    }

    pub(crate) fn alloc_count(&self) -> usize {
        self.alloc_count.load(Ordering::Relaxed)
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
            self.alloc_count.fetch_add(1, Ordering::Relaxed);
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
        self.pending_count.fetch_add(1, Ordering::Relaxed);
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
    use std::task::{RawWaker, RawWakerVTable, Waker};

    use super::BufferPool;

    struct Wake {
        panic: bool,
        hit: AtomicBool,
    }

    fn waker(state: &Arc<Wake>) -> Waker {
        unsafe fn clone(ptr: *const ()) -> RawWaker {
            let arc = Arc::from_raw(ptr.cast::<Wake>());
            let cloned = Arc::clone(&arc);
            std::mem::forget(arc);
            RawWaker::new(Arc::into_raw(cloned).cast(), &VTABLE)
        }
        unsafe fn wake(ptr: *const ()) {
            let arc = Arc::from_raw(ptr.cast::<Wake>());
            wake_by_ref(Arc::as_ptr(&arc).cast());
        }
        unsafe fn wake_by_ref(ptr: *const ()) {
            let state = &*ptr.cast::<Wake>();
            if state.panic {
                panic!("waker");
            }
            state.hit.store(true, Ordering::SeqCst);
        }
        unsafe fn drop_waker(ptr: *const ()) {
            drop(Arc::from_raw(ptr.cast::<Wake>()));
        }
        static VTABLE: RawWakerVTable = RawWakerVTable::new(clone, wake, wake_by_ref, drop_waker);
        let raw = RawWaker::new(Arc::into_raw(Arc::clone(state)).cast(), &VTABLE);
        unsafe { Waker::from_raw(raw) }
    }

    #[test]
    fn panicking_waker_does_not_strand_the_others() {
        let pool = BufferPool::eager(1, 8);
        let holder = pool.alloc_body_id();
        let first = pool.alloc_body_id();
        let second = pool.alloc_body_id();
        let quiet = Arc::new(Wake {
            panic: false,
            hit: AtomicBool::new(false),
        });
        let lease = pool.acquire(holder, &waker(&quiet)).unwrap();
        let panics = Arc::new(Wake {
            panic: true,
            hit: AtomicBool::new(false),
        });
        let survives = Arc::new(Wake {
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
