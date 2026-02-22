use midiserde::MidiSerialize;

#[derive(MidiSerialize)]
struct S {
    #[mini(tag = "type")]
    x: i32,
}

fn main() {}
