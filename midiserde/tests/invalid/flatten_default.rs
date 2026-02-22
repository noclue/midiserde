use midiserde::{Deserialize, Serialize};

#[derive(Debug, Default, Deserialize, Serialize)]
struct Inner {
    x: i32,
}

#[derive(Debug, Deserialize, Serialize)]
struct Outer {
    #[mini(flatten, default)]
    inner: Inner,
}

fn main() {}
