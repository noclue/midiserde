use criterion::{criterion_group, criterion_main, Criterion};
use midiserde::{from_value, json, to_value, transcode, Deserialize, Serialize};
use std::collections::BTreeMap;
use std::hint::black_box;

#[derive(Clone, Deserialize, Serialize)]
struct Flat {
    name: String,
    n: u64,
    flag: bool,
}

#[derive(Clone, Deserialize, Serialize)]
struct BaseError {
    kind: String,
    message: String,
    #[mini(flatten)]
    extra: BTreeMap<String, json::Value>,
}

#[derive(Clone, Deserialize, Serialize)]
struct Child {
    kind: String,
    message: String,
    challenge: String,
    nested: Nested,
    #[mini(flatten)]
    extra: BTreeMap<String, json::Value>,
}

#[derive(Clone, Deserialize, Serialize)]
struct Nested {
    z: Vec<Item>,
}

#[derive(Clone, Deserialize, Serialize)]
struct Item {
    id: u64,
    label: String,
}

#[derive(Clone, Deserialize, Serialize)]
struct Row {
    id: u64,
    name: String,
    ok: bool,
}

fn flat() -> Flat {
    Flat {
        name: "api".into(),
        n: 8080,
        flag: true,
    }
}

fn base_error() -> BaseError {
    json::from_str(
        r#"{"kind":"invalid_client","message":"no","challenge":"abc","nested":{"z":[{"id":1,"label":"a"},{"id":2,"label":"b"}]},"hint":"later","e0":{"items":[0,{"k":"v0","n":-1}],"flag":true},"e1":{"items":[1,{"k":"v1","n":-2}],"flag":false},"e2":{"items":[2,{"k":"v2","n":-3}],"flag":true},"e3":{"items":[3,{"k":"v3","n":-4}],"flag":false},"e4":{"items":[4,{"k":"v4","n":-5}],"flag":true},"e5":{"items":[5,{"k":"v5","n":-6}],"flag":false},"e6":{"items":[6,{"k":"v6","n":-7}],"flag":true},"e7":{"items":[7,{"k":"v7","n":-8}],"flag":false}}"#,
    )
    .unwrap()
}

fn string_map() -> BTreeMap<String, String> {
    (0..1000)
        .map(|i| (format!("k{i:04}"), format!("v{i:04}")))
        .collect()
}

fn object_array() -> Vec<Row> {
    (0..1000)
        .map(|i| Row {
            id: i,
            name: format!("n{i}"),
            ok: i % 2 == 0,
        })
        .collect()
}

fn validate() {
    let source = flat();
    let direct: Flat = transcode(&source).unwrap();
    let text: Flat = json::from_str(&json::to_string(&source)).unwrap();
    let tree: Flat = from_value(&to_value(&source).unwrap()).unwrap();
    assert_eq!(direct.name, text.name);
    assert_eq!(direct.n, tree.n);

    let source = base_error();
    let direct: Child = transcode(&source).unwrap();
    let text: Child = json::from_str(&json::to_string(&source)).unwrap();
    assert_eq!(direct.challenge, text.challenge);
    assert_eq!(direct.nested.z.len(), 2);
    assert_eq!(direct.extra.len(), 9);
    assert!(direct.extra.contains_key("e7"));

    let source = string_map();
    let direct: BTreeMap<String, String> = transcode(&source).unwrap();
    assert_eq!(direct.len(), 1000);

    let source = object_array();
    let direct: Vec<Row> = transcode(&source).unwrap();
    assert_eq!(direct.len(), 1000);
}

fn bench_flat(c: &mut Criterion) {
    validate();
    let source = flat();
    let mut g = c.benchmark_group("flat");
    g.bench_function("text", |b| {
        b.iter(|| {
            let text = json::to_string(black_box(&source));
            let out: Flat = json::from_str(&text).unwrap();
            black_box(out);
        })
    });
    g.bench_function("tree", |b| {
        b.iter(|| {
            let value = to_value(black_box(&source)).unwrap();
            let out: Flat = from_value(&value).unwrap();
            black_box(out);
        })
    });
    g.bench_function("direct", |b| {
        b.iter(|| {
            let out: Flat = transcode(black_box(&source)).unwrap();
            black_box(out);
        })
    });
    g.finish();
}

fn bench_base_child(c: &mut Criterion) {
    let source = base_error();
    let mut g = c.benchmark_group("base_child");
    g.bench_function("text", |b| {
        b.iter(|| {
            let text = json::to_string(black_box(&source));
            let out: Child = json::from_str(&text).unwrap();
            black_box(out);
        })
    });
    g.bench_function("tree", |b| {
        b.iter(|| {
            let value = to_value(black_box(&source)).unwrap();
            let out: Child = from_value(&value).unwrap();
            black_box(out);
        })
    });
    g.bench_function("direct", |b| {
        b.iter(|| {
            let out: Child = transcode(black_box(&source)).unwrap();
            black_box(out);
        })
    });
    g.bench_function("member", |b| {
        b.iter(|| {
            let challenge: String = from_value(black_box(&source.extra["challenge"])).unwrap();
            black_box(challenge);
        })
    });
    g.finish();
}

fn bench_string_map(c: &mut Criterion) {
    let source = string_map();
    let mut g = c.benchmark_group("string_map");
    g.bench_function("text", |b| {
        b.iter(|| {
            let text = json::to_string(black_box(&source));
            let out: BTreeMap<String, String> = json::from_str(&text).unwrap();
            black_box(out);
        })
    });
    g.bench_function("tree", |b| {
        b.iter(|| {
            let value = to_value(black_box(&source)).unwrap();
            let out: BTreeMap<String, String> = from_value(&value).unwrap();
            black_box(out);
        })
    });
    g.bench_function("direct", |b| {
        b.iter(|| {
            let out: BTreeMap<String, String> = transcode(black_box(&source)).unwrap();
            black_box(out);
        })
    });
    g.finish();
}

fn bench_object_array(c: &mut Criterion) {
    let source = object_array();
    let mut g = c.benchmark_group("object_array");
    g.bench_function("text", |b| {
        b.iter(|| {
            let text = json::to_string(black_box(&source));
            let out: Vec<Row> = json::from_str(&text).unwrap();
            black_box(out);
        })
    });
    g.bench_function("tree", |b| {
        b.iter(|| {
            let value = to_value(black_box(&source)).unwrap();
            let out: Vec<Row> = from_value(&value).unwrap();
            black_box(out);
        })
    });
    g.bench_function("direct", |b| {
        b.iter(|| {
            let out: Vec<Row> = transcode(black_box(&source)).unwrap();
            black_box(out);
        })
    });
    g.finish();
}

criterion_group!(
    benches,
    bench_flat,
    bench_base_child,
    bench_string_map,
    bench_object_array
);
criterion_main!(benches);
