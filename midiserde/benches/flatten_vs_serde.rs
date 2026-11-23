use criterion::{criterion_group, criterion_main, Criterion};
use std::hint::black_box;

// ---------------------------------------------------------------------------
// Equivalent types for serde and midiserde
// ---------------------------------------------------------------------------

mod serde_types {
    use serde::{Deserialize, Serialize};
    use std::collections::HashMap;

    #[derive(Debug, Deserialize, Serialize)]
    pub struct Pagination {
        pub limit: u64,
        pub offset: u64,
        pub total: u64,
    }

    #[derive(Debug, Deserialize, Serialize)]
    pub struct FlattenStruct {
        pub users: Vec<String>,
        #[serde(flatten)]
        pub pagination: Pagination,
    }

    #[derive(Debug, Deserialize, Serialize)]
    pub struct FlattenCombo {
        pub users: Vec<String>,
        #[serde(flatten)]
        pub pagination: Pagination,
        #[serde(flatten)]
        pub extra: HashMap<String, serde_json::Value>,
    }

    #[derive(Debug, Deserialize, Serialize)]
    pub struct Plain {
        pub users: Vec<String>,
        pub limit: u64,
        pub offset: u64,
        pub total: u64,
    }
}

mod midi_types {
    use midiserde::{Deserialize, Serialize};
    use std::collections::HashMap;

    #[derive(Debug, Deserialize, Serialize)]
    pub struct Pagination {
        pub limit: u64,
        pub offset: u64,
        pub total: u64,
    }

    #[derive(Debug, Deserialize, Serialize)]
    pub struct FlattenStruct {
        pub users: Vec<String>,
        #[mini(flatten)]
        pub pagination: Pagination,
    }

    #[derive(Debug, Deserialize, Serialize)]
    pub struct FlattenCombo {
        pub users: Vec<String>,
        #[mini(flatten)]
        pub pagination: Pagination,
        #[mini(flatten)]
        pub extra: HashMap<String, miniserde::json::Value>,
    }

    #[derive(Debug, Deserialize, Serialize)]
    pub struct Plain {
        pub users: Vec<String>,
        pub limit: u64,
        pub offset: u64,
        pub total: u64,
    }
}

// ---------------------------------------------------------------------------
// JSON payloads
// ---------------------------------------------------------------------------

const JSON_SMALL: &str = r#"{"users":["alice","bob"],"limit":10,"offset":0,"total":42}"#;

const JSON_MEDIUM: &str = r#"{"users":["alice","bob","charlie","dave","eve","frank","grace","heidi","ivan","judy"],"limit":25,"offset":50,"total":1000}"#;

const JSON_COMBO: &str =
    r#"{"users":["alice","bob"],"limit":10,"offset":0,"total":42,"mascot":"Ferris","score":99}"#;

// ---------------------------------------------------------------------------
// Deserialization: plain (no flatten) baseline
// ---------------------------------------------------------------------------

fn deser_plain(c: &mut Criterion) {
    let mut g = c.benchmark_group("deser/plain");
    g.bench_function("midiserde", |b| {
        b.iter(|| midiserde::json::from_str::<midi_types::Plain>(black_box(JSON_SMALL)).unwrap())
    });
    g.bench_function("serde_json", |b| {
        b.iter(|| serde_json::from_str::<serde_types::Plain>(black_box(JSON_SMALL)).unwrap())
    });
    g.finish();
}

// ---------------------------------------------------------------------------
// Deserialization: struct flatten
// ---------------------------------------------------------------------------

fn deser_flatten_struct(c: &mut Criterion) {
    let mut g = c.benchmark_group("deser/flatten_struct");

    g.bench_function("midiserde/small", |b| {
        b.iter(|| {
            midiserde::json::from_str::<midi_types::FlattenStruct>(black_box(JSON_SMALL)).unwrap()
        })
    });
    g.bench_function("serde_json/small", |b| {
        b.iter(|| {
            serde_json::from_str::<serde_types::FlattenStruct>(black_box(JSON_SMALL)).unwrap()
        })
    });

    g.bench_function("midiserde/medium", |b| {
        b.iter(|| {
            midiserde::json::from_str::<midi_types::FlattenStruct>(black_box(JSON_MEDIUM)).unwrap()
        })
    });
    g.bench_function("serde_json/medium", |b| {
        b.iter(|| {
            serde_json::from_str::<serde_types::FlattenStruct>(black_box(JSON_MEDIUM)).unwrap()
        })
    });

    g.finish();
}

// ---------------------------------------------------------------------------
// Deserialization: struct + HashMap flatten combo
// ---------------------------------------------------------------------------

fn deser_flatten_combo(c: &mut Criterion) {
    let mut g = c.benchmark_group("deser/flatten_combo");
    g.bench_function("midiserde", |b| {
        b.iter(|| {
            midiserde::json::from_str::<midi_types::FlattenCombo>(black_box(JSON_COMBO)).unwrap()
        })
    });
    g.bench_function("serde_json", |b| {
        b.iter(|| serde_json::from_str::<serde_types::FlattenCombo>(black_box(JSON_COMBO)).unwrap())
    });
    g.finish();
}

// ---------------------------------------------------------------------------
// Serialization: plain (no flatten) baseline
// ---------------------------------------------------------------------------

fn ser_plain(c: &mut Criterion) {
    let midi_val: midi_types::Plain = midiserde::json::from_str(JSON_SMALL).unwrap();
    let serde_val: serde_types::Plain = serde_json::from_str(JSON_SMALL).unwrap();
    let mut g = c.benchmark_group("ser/plain");
    g.bench_function("midiserde", |b| {
        b.iter(|| midiserde::json::to_string(black_box(&midi_val)))
    });
    g.bench_function("serde_json", |b| {
        b.iter(|| serde_json::to_string(black_box(&serde_val)).unwrap())
    });
    g.finish();
}

// ---------------------------------------------------------------------------
// Serialization: struct flatten
// ---------------------------------------------------------------------------

fn ser_flatten_struct(c: &mut Criterion) {
    let midi_small: midi_types::FlattenStruct = midiserde::json::from_str(JSON_SMALL).unwrap();
    let serde_small: serde_types::FlattenStruct = serde_json::from_str(JSON_SMALL).unwrap();
    let midi_medium: midi_types::FlattenStruct = midiserde::json::from_str(JSON_MEDIUM).unwrap();
    let serde_medium: serde_types::FlattenStruct = serde_json::from_str(JSON_MEDIUM).unwrap();

    let mut g = c.benchmark_group("ser/flatten_struct");
    g.bench_function("midiserde/small", |b| {
        b.iter(|| midiserde::json::to_string(black_box(&midi_small)))
    });
    g.bench_function("serde_json/small", |b| {
        b.iter(|| serde_json::to_string(black_box(&serde_small)).unwrap())
    });
    g.bench_function("midiserde/medium", |b| {
        b.iter(|| midiserde::json::to_string(black_box(&midi_medium)))
    });
    g.bench_function("serde_json/medium", |b| {
        b.iter(|| serde_json::to_string(black_box(&serde_medium)).unwrap())
    });
    g.finish();
}

// ---------------------------------------------------------------------------
// Serialization: struct + HashMap flatten combo
// ---------------------------------------------------------------------------

fn ser_flatten_combo(c: &mut Criterion) {
    let midi_val: midi_types::FlattenCombo = midiserde::json::from_str(JSON_COMBO).unwrap();
    let serde_val: serde_types::FlattenCombo = serde_json::from_str(JSON_COMBO).unwrap();

    let mut g = c.benchmark_group("ser/flatten_combo");
    g.bench_function("midiserde", |b| {
        b.iter(|| midiserde::json::to_string(black_box(&midi_val)))
    });
    g.bench_function("serde_json", |b| {
        b.iter(|| serde_json::to_string(black_box(&serde_val)).unwrap())
    });
    g.finish();
}

criterion_group!(
    benches,
    deser_plain,
    deser_flatten_struct,
    deser_flatten_combo,
    ser_plain,
    ser_flatten_struct,
    ser_flatten_combo,
);
criterion_main!(benches);
