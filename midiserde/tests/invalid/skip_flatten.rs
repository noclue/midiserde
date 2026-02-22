use midiserde::{MidiDeserialize, MidiSerialize};

#[derive(Debug, MidiDeserialize, MidiSerialize)]
struct Inner {
    x: i32,
}

#[derive(Debug, MidiDeserialize, MidiSerialize)]
struct Outer {
    #[mini(skip, flatten)]
    inner: Inner,
}

fn main() {}
