//! Derived recursive and flattened types stream with no extra attributes.
use std::collections::BTreeMap;

#[derive(midiserde::Serialize)]
struct Node {
    name: String,
    child: Option<Box<Node>>,
}

#[derive(midiserde::Serialize)]
struct Foo {
    bar: Option<Box<Bar>>,
}

#[derive(midiserde::Serialize)]
struct Bar {
    foo: Option<Box<Foo>>,
}

#[derive(midiserde::Serialize)]
struct Extra {
    n: u32,
}

#[derive(midiserde::Serialize)]
struct Doc {
    id: u32,
    #[mini(flatten)]
    extra: Extra,
    #[mini(flatten)]
    tags: BTreeMap<String, i32>,
}

fn main() {
    let _ = midiserde::reqwest::to_body(Node {
        name: "a".into(),
        child: None,
    });
    let _ = midiserde::reqwest::to_body(Foo { bar: None });
    let _ = midiserde::reqwest::to_body(Doc {
        id: 1,
        extra: Extra { n: 2 },
        tags: BTreeMap::new(),
    });
}
