#![cfg(not(target_arch = "wasm32"))]

//! `to_value` at its 1024-container limit fits a 1 MiB stack, the smallest
//! default among the tested targets (the Windows main thread). Overflowing
//! aborts this test binary.

use midiserde::json::{self, Value};
use midiserde::to_value;
use std::thread;

fn on_small_stack(open: &'static str, close: &'static str, depth: usize) -> thread::Result<()> {
    thread::Builder::new()
        .stack_size(1024 * 1024)
        .spawn(move || {
            let text = format!("{}0{}", open.repeat(depth), close.repeat(depth));
            let value: Value = json::from_str(&text).unwrap();
            assert_eq!(json::to_string(&to_value(&value)), text);
        })
        .expect("spawn")
        .join()
}

#[test]
fn to_value_accepts_1024_containers() {
    on_small_stack("[", "]", 1024).unwrap();
    on_small_stack("{\"a\":", "}", 1024).unwrap();
}

#[test]
fn to_value_panics_at_1025_containers() {
    for (open, close) in [("[", "]"), ("{\"a\":", "}")] {
        let panic = on_small_stack(open, close, 1025).unwrap_err();
        let message = panic.downcast_ref::<String>().unwrap();
        assert_eq!(message, "to_value: more than 1024 nested containers");
    }
}
