use midiserde::Deserialize;

#[derive(Debug, Deserialize)]
struct Inner {
    x: i32,
}

#[derive(Debug, Deserialize)]
struct Outer {
    #[mini(flatten, with = "crate::dummy")]
    inner: Inner,
}

fn main() {}
