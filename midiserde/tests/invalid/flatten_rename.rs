use midiserde::{Deserialize, Serialize};

#[derive(Debug, Deserialize, Serialize)]
struct Inner {
    x: i32,
}

#[derive(Debug, Deserialize, Serialize)]
struct Outer {
    #[mini(flatten, rename = "nested")]
    inner: Inner,
}

fn main() {}
