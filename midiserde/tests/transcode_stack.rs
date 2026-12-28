#![cfg(not(target_arch = "wasm32"))]

//! Stack budget for `transcode` at depth 128.
//!
//! The parent re-executes this binary so a stack overflow kills only the child.

use midiserde::protocol::{de, make_place, ser, Result};
use midiserde::{Deserialize, Serialize};
use std::env;
use std::hint::black_box;
use std::process::Command;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::thread;

const FLAG: &str = "MIDISERDE_TRANSCODE_STACK_CHILD";
const BUDGET: usize = 192 * 1024;
const STACK: usize = 256 * 1024;

static LEAF_ADDR: AtomicUsize = AtomicUsize::new(0);

make_place!(Place);

struct Nested {
    remaining: usize,
}

impl Serialize for Nested {
    fn begin(&self) -> ser::Fragment<'_> {
        if self.remaining == 0 {
            let marker = 0u8;
            let addr = black_box(&marker as *const u8 as usize);
            LEAF_ADDR.store(addr, Ordering::SeqCst);
            ser::Fragment::Null
        } else {
            ser::Fragment::Seq(Box::new(NestedIter {
                done: false,
                child: Nested {
                    remaining: self.remaining - 1,
                },
            }))
        }
    }
}

struct NestedIter {
    done: bool,
    child: Nested,
}

impl ser::Seq for NestedIter {
    fn next(&mut self) -> Option<&dyn Serialize> {
        if self.done {
            None
        } else {
            self.done = true;
            Some(&self.child)
        }
    }
}

struct IgnoreAll;

impl Deserialize for IgnoreAll {
    fn begin(out: &mut Option<Self>) -> &mut dyn de::Visitor {
        Place::new(out)
    }
}

impl de::Visitor for Place<IgnoreAll> {
    fn null(&mut self) -> Result<()> {
        self.out = Some(IgnoreAll);
        Ok(())
    }
    fn boolean(&mut self, _b: bool) -> Result<()> {
        self.out = Some(IgnoreAll);
        Ok(())
    }
    fn string(&mut self, _s: &str) -> Result<()> {
        self.out = Some(IgnoreAll);
        Ok(())
    }
    fn negative(&mut self, _n: i64) -> Result<()> {
        self.out = Some(IgnoreAll);
        Ok(())
    }
    fn nonnegative(&mut self, _n: u64) -> Result<()> {
        self.out = Some(IgnoreAll);
        Ok(())
    }
    fn float(&mut self, _n: f64) -> Result<()> {
        self.out = Some(IgnoreAll);
        Ok(())
    }
    fn seq(&mut self) -> Result<Box<dyn de::Seq + '_>> {
        Ok(Box::new(IgnoreSeq { out: &mut self.out }))
    }
    fn map(&mut self) -> Result<Box<dyn de::Map + '_>> {
        Ok(Box::new(IgnoreMap { out: &mut self.out }))
    }
}

struct IgnoreSeq<'a> {
    out: &'a mut Option<IgnoreAll>,
}

impl de::Seq for IgnoreSeq<'_> {
    fn element(&mut self) -> Result<&mut dyn de::Visitor> {
        Ok(IgnoreAll::begin(self.out))
    }
    fn finish(&mut self) -> Result<()> {
        if self.out.is_none() {
            *self.out = Some(IgnoreAll);
        }
        Ok(())
    }
}

struct IgnoreMap<'a> {
    out: &'a mut Option<IgnoreAll>,
}

impl de::Map for IgnoreMap<'_> {
    fn key(&mut self, _k: &str) -> Result<&mut dyn de::Visitor> {
        Ok(IgnoreAll::begin(self.out))
    }
    fn finish(&mut self) -> Result<()> {
        if self.out.is_none() {
            *self.out = Some(IgnoreAll);
        }
        Ok(())
    }
}

fn child_body() {
    let handle = thread::Builder::new()
        .stack_size(STACK)
        .spawn(|| {
            let top = 0u8;
            let top_addr = black_box(&top as *const u8 as usize);
            LEAF_ADDR.store(0, Ordering::SeqCst);
            midiserde::transcode::<IgnoreAll>(&Nested { remaining: 128 }).unwrap();
            let leaf_addr = black_box(LEAF_ADDR.load(Ordering::SeqCst));
            let used = top_addr
                .checked_sub(leaf_addr)
                .expect("stack grew toward higher addresses");
            println!("transcode stack bytes at depth 128: {used}");
            assert!(used <= BUDGET, "used {used} bytes, budget {BUDGET}");
            let err = midiserde::transcode::<IgnoreAll>(&Nested { remaining: 129 });
            assert!(err.is_err());
        })
        .expect("spawn stack thread");
    handle.join().expect("stack thread");
}

#[test]
fn stack_budget() {
    if env::var_os(FLAG).is_some() {
        child_body();
        return;
    }
    let exe = env::current_exe().expect("current_exe");
    let status = Command::new(exe)
        .env(FLAG, "1")
        .arg("--exact")
        .arg("stack_budget")
        .arg("--nocapture")
        .status()
        .expect("re-exec stack test");
    assert!(status.success(), "stack child failed: {status}");
}
