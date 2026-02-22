use midiserde::MidiDeserialize;

#[derive(Debug, MidiDeserialize)]
struct Inner {
    x: i32,
}

#[derive(Debug, MidiDeserialize)]
struct Outer {
    #[mini(flatten, with = "crate::dummy")]
    inner: Inner,
}

fn main() {}
