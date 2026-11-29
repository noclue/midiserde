//! A derived struct that contains `Rc` is not `Send`, so `to_body` rejects it.
use std::rc::Rc;

#[derive(midiserde::Serialize)]
struct Holds {
    n: u32,
    #[mini(skip_serializing)]
    rc: Rc<u8>,
}

fn main() {
    let _ = midiserde::reqwest::to_body(Holds {
        n: 1,
        rc: Rc::new(1),
    });
}
