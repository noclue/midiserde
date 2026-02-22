use midiserde::{MidiDeserialize, MidiSerialize};

#[derive(Debug, MidiDeserialize, MidiSerialize)]
struct Inner {
    x: i32,
}

#[derive(Debug, MidiDeserialize, MidiSerialize)]
struct Outer {
    #[mini(flatten, rename = "nested")]
    inner: Inner,
}

fn main() {}
