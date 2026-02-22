use midiserde::Serialize;

#[derive(Serialize)]
struct S {
    #[mini(tag = "type")]
    x: i32,
}

fn main() {}
