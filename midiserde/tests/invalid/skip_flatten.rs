use midiserde::{Deserialize, Serialize};

#[derive(Debug, Deserialize, Serialize)]
struct Inner {
    x: i32,
}

#[derive(Debug, Deserialize, Serialize)]
struct Outer {
    #[mini(skip, flatten)]
    inner: Inner,
}

fn main() {}
