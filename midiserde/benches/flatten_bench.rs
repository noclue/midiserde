use criterion::{criterion_group, criterion_main, Criterion};
use midiserde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::hint::black_box;

// --- Types ---

#[derive(Debug, Deserialize, Serialize)]
struct Plain {
    users: Vec<String>,
    limit: u64,
    offset: u64,
    total: u64,
}

#[derive(Debug, Deserialize, Serialize)]
struct Pagination {
    limit: u64,
    offset: u64,
    total: u64,
}

#[derive(Debug, Deserialize, Serialize)]
struct FlattenStruct {
    users: Vec<String>,
    #[mini(flatten)]
    pagination: Pagination,
}

#[derive(Debug, Deserialize, Serialize)]
struct FlattenCombo {
    users: Vec<String>,
    #[mini(flatten)]
    pagination: Pagination,
    #[mini(flatten)]
    extra: HashMap<String, miniserde::json::Value>,
}

// --- JSON payloads ---

const JSON_SMALL: &str = r#"{"users":["alice","bob"],"limit":10,"offset":0,"total":42}"#;

const JSON_MEDIUM: &str = r#"{"users":["alice","bob","charlie","dave","eve","frank","grace","heidi","ivan","judy"],"limit":25,"offset":50,"total":1000}"#;

const JSON_COMBO: &str =
    r#"{"users":["alice","bob"],"limit":10,"offset":0,"total":42,"mascot":"Ferris","score":99}"#;

// --- Deserialization benchmarks ---

fn deser_plain_small(c: &mut Criterion) {
    c.bench_function("deser/plain/small", |b| {
        b.iter(|| midiserde::json::from_str::<Plain>(black_box(JSON_SMALL)).unwrap())
    });
}

fn deser_plain_medium(c: &mut Criterion) {
    c.bench_function("deser/plain/medium", |b| {
        b.iter(|| midiserde::json::from_str::<Plain>(black_box(JSON_MEDIUM)).unwrap())
    });
}

fn deser_flatten_struct_small(c: &mut Criterion) {
    c.bench_function("deser/flatten_struct/small", |b| {
        b.iter(|| midiserde::json::from_str::<FlattenStruct>(black_box(JSON_SMALL)).unwrap())
    });
}

fn deser_flatten_struct_medium(c: &mut Criterion) {
    c.bench_function("deser/flatten_struct/medium", |b| {
        b.iter(|| midiserde::json::from_str::<FlattenStruct>(black_box(JSON_MEDIUM)).unwrap())
    });
}

fn deser_flatten_combo(c: &mut Criterion) {
    c.bench_function("deser/flatten_combo", |b| {
        b.iter(|| midiserde::json::from_str::<FlattenCombo>(black_box(JSON_COMBO)).unwrap())
    });
}

// --- Serialization benchmarks ---

fn ser_plain_small(c: &mut Criterion) {
    let val: Plain = midiserde::json::from_str(JSON_SMALL).unwrap();
    c.bench_function("ser/plain/small", |b| {
        b.iter(|| midiserde::json::to_string(black_box(&val)))
    });
}

fn ser_plain_medium(c: &mut Criterion) {
    let val: Plain = midiserde::json::from_str(JSON_MEDIUM).unwrap();
    c.bench_function("ser/plain/medium", |b| {
        b.iter(|| midiserde::json::to_string(black_box(&val)))
    });
}

fn ser_flatten_struct_small(c: &mut Criterion) {
    let val: FlattenStruct = midiserde::json::from_str(JSON_SMALL).unwrap();
    c.bench_function("ser/flatten_struct/small", |b| {
        b.iter(|| midiserde::json::to_string(black_box(&val)))
    });
}

fn ser_flatten_struct_medium(c: &mut Criterion) {
    let val: FlattenStruct = midiserde::json::from_str(JSON_MEDIUM).unwrap();
    c.bench_function("ser/flatten_struct/medium", |b| {
        b.iter(|| midiserde::json::to_string(black_box(&val)))
    });
}

fn ser_flatten_combo(c: &mut Criterion) {
    let val: FlattenCombo = midiserde::json::from_str(JSON_COMBO).unwrap();
    c.bench_function("ser/flatten_combo", |b| {
        b.iter(|| midiserde::json::to_string(black_box(&val)))
    });
}

criterion_group!(
    benches,
    deser_plain_small,
    deser_plain_medium,
    deser_flatten_struct_small,
    deser_flatten_struct_medium,
    deser_flatten_combo,
    ser_plain_small,
    ser_plain_medium,
    ser_flatten_struct_small,
    ser_flatten_struct_medium,
    ser_flatten_combo,
);
criterion_main!(benches);
