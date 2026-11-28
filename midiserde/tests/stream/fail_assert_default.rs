//! `AssertSend` has no `Default`, so the unsafe constructor cannot be skipped.
fn main() {
    let _ = midiserde::AssertSend::<u32>::default();
}
