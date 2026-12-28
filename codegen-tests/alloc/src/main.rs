//! Heap traffic per JSON document. Not a timing run.
use std::alloc::{GlobalAlloc, Layout, System};
use std::collections::{BTreeMap, HashMap};
use std::hint::black_box;
use std::sync::atomic::{AtomicBool, AtomicI64, AtomicU64, Ordering};

use midiserde::{from_value, to_value, transcode, Deserialize, Serialize};

const BATCH: u64 = 1000;
const JSON_PLAIN: &str = r#"{"users":["alice","bob"],"limit":10,"offset":0,"total":42}"#;
const JSON_COMBO: &str =
    r#"{"users":["alice","bob"],"limit":10,"offset":0,"total":42,"mascot":"Ferris","score":99}"#;
const JSON_JOB: &str = r#"{"jobId":1,"state":"queued"}"#;
const JSON_JOB_FUTURE: &str = r#"{"jobId":42,"state":"paused","retry":{"afterSeconds":30}}"#;

struct CountingAllocator;

static OPS: AtomicU64 = AtomicU64::new(0);
static BYTES: AtomicU64 = AtomicU64::new(0);
static LIVE: AtomicI64 = AtomicI64::new(0);
static PEAK: AtomicI64 = AtomicI64::new(0);
static LIVE_NEGATIVE: AtomicBool = AtomicBool::new(false);

fn note(size: usize) {
    OPS.fetch_add(1, Ordering::Relaxed);
    BYTES.fetch_add(size as u64, Ordering::Relaxed);
}

fn add_live(delta: i64) {
    let live = LIVE.fetch_add(delta, Ordering::Relaxed) + delta;
    if live < 0 {
        LIVE_NEGATIVE.store(true, Ordering::Relaxed);
    }
    let mut peak = PEAK.load(Ordering::Relaxed);
    while live > peak {
        match PEAK.compare_exchange(peak, live, Ordering::Relaxed, Ordering::Relaxed) {
            Ok(_) => break,
            Err(current) => peak = current,
        }
    }
}

unsafe impl GlobalAlloc for CountingAllocator {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        note(layout.size());
        add_live(layout.size() as i64);
        unsafe { System.alloc(layout) }
    }
    unsafe fn alloc_zeroed(&self, layout: Layout) -> *mut u8 {
        note(layout.size());
        add_live(layout.size() as i64);
        unsafe { System.alloc_zeroed(layout) }
    }
    unsafe fn realloc(&self, ptr: *mut u8, layout: Layout, new_size: usize) -> *mut u8 {
        note(new_size);
        add_live(new_size as i64);
        let result = unsafe { System.realloc(ptr, layout, new_size) };
        add_live(-(layout.size() as i64));
        result
    }
    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        add_live(-(layout.size() as i64));
        unsafe { System.dealloc(ptr, layout) }
    }
}

#[global_allocator]
static ALLOC: CountingAllocator = CountingAllocator;

#[derive(Deserialize, Serialize)]
struct Plain {
    users: Vec<String>,
    limit: u64,
    offset: u64,
    total: u64,
}

#[derive(Deserialize, Serialize)]
struct Pagination {
    limit: u64,
    offset: u64,
    total: u64,
}

#[derive(Deserialize, Serialize)]
struct FlattenStruct {
    users: Vec<String>,
    #[mini(flatten)]
    pagination: Pagination,
}

#[derive(Deserialize, Serialize)]
struct FlattenCombo {
    users: Vec<String>,
    #[mini(flatten)]
    pagination: Pagination,
    #[mini(flatten)]
    extra: HashMap<String, midiserde::json::Value>,
}

#[derive(Deserialize, Serialize)]
struct Sparse {
    #[mini(skip_serializing_if = "Option::is_none")]
    a: Option<String>,
    #[mini(skip_serializing_if = "Option::is_none")]
    b: Option<String>,
    #[mini(skip_serializing_if = "Option::is_none")]
    c: Option<String>,
    #[mini(skip_serializing_if = "Option::is_none")]
    d: Option<String>,
    #[mini(skip_serializing_if = "Option::is_none")]
    e: Option<String>,
    #[mini(skip_serializing_if = "Option::is_none")]
    f: Option<String>,
    #[mini(skip_serializing_if = "Option::is_none")]
    g: Option<String>,
    #[mini(skip_serializing_if = "Option::is_none")]
    h: Option<String>,
    id: u64,
}

struct PlainGen {
    users: Vec<String>,
    limit: u64,
    offset: u64,
    total: u64,
}

struct SparseGen {
    a: Option<String>,
    b: Option<String>,
    c: Option<String>,
    d: Option<String>,
    e: Option<String>,
    f: Option<String>,
    g: Option<String>,
    h: Option<String>,
    id: u64,
}

struct JobGen {
    id: u64,
    state: String,
    note: Option<String>,
    extra: std::collections::BTreeMap<String, midiserde::json::Value>,
}

include!(concat!(env!("OUT_DIR"), "/impls.rs"));

fn snap() -> (u64, u64) {
    (OPS.load(Ordering::Relaxed), BYTES.load(Ordering::Relaxed))
}

fn reset_live() {
    LIVE.store(0, Ordering::Relaxed);
    PEAK.store(0, Ordering::Relaxed);
    LIVE_NEGATIVE.store(false, Ordering::Relaxed);
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Sample {
    ops: u64,
    bytes: u64,
    peak: u64,
}

fn measure_once<T>(convert: &mut impl FnMut() -> T) -> Sample {
    reset_live();
    let (ops0, bytes0) = snap();
    let result = convert();
    let (ops1, bytes1) = snap();
    let peak = PEAK.load(Ordering::Relaxed);
    assert!(
        !LIVE_NEGATIVE.load(Ordering::Relaxed),
        "live bytes went negative"
    );
    assert!(peak >= 0, "peak underflow");
    drop(result);
    assert_eq!(LIVE.load(Ordering::Relaxed), 0, "live bytes after drop");
    assert!(
        !LIVE_NEGATIVE.load(Ordering::Relaxed),
        "live bytes went negative"
    );
    Sample {
        ops: ops1 - ops0,
        bytes: bytes1 - bytes0,
        peak: peak as u64,
    }
}

fn stable_peak<T>(name: &str, direction: &str, mut convert: impl FnMut() -> T) -> Sample {
    for _ in 0..8 {
        drop(convert());
    }
    let first = measure_once(&mut convert);
    let second = measure_once(&mut convert);
    let third = measure_once(&mut convert);
    if first != second || second != third {
        eprintln!("inconclusive {name} {direction}: {first:?} {second:?} {third:?}");
        std::process::exit(2);
    }
    first
}

fn batch(mut op: impl FnMut()) -> (u64, u64) {
    for _ in 0..16 {
        op();
    }
    let (ops0, bytes0) = snap();
    for _ in 0..BATCH {
        op();
    }
    let (ops1, bytes1) = snap();
    (ops1 - ops0, bytes1 - bytes0)
}

fn stable(name: &str, direction: &str, mut op: impl FnMut()) -> (u64, u64) {
    let first = batch(&mut op);
    let second = batch(&mut op);
    let third = batch(&mut op);
    if first != second || second != third {
        eprintln!("inconclusive {name} {direction}: {first:?} {second:?} {third:?}");
        std::process::exit(2);
    }
    first
}

fn main() {
    let (ops0, bytes0) = snap();
    for _ in 0..BATCH {
        black_box(0u64);
    }
    let (ops1, bytes1) = snap();
    assert_eq!((ops1 - ops0, bytes1 - bytes0), (0, 0), "empty loop");

    let before = snap();
    let mut grown = Vec::<u8>::with_capacity(8);
    grown.reserve(64);
    drop(grown);
    let after = snap();
    assert!(after.0 > before.0, "controlled alloc ops");
    assert!(after.1 > before.1, "controlled bytes");

    let mut cases = Vec::new();
    let record = |cases: &mut Vec<String>, name: &str, direction: &str, sample: (u64, u64)| {
        cases.push(format!(
            r#"{{"name":"{name}","direction":"{direction}","alloc_ops":{},"requested_bytes":{},"raw_alloc_ops":{},"raw_requested_bytes":{}}}"#,
            sample.0 / BATCH,
            sample.1 / BATCH,
            sample.0,
            sample.1
        ));
    };

    record(
        &mut cases,
        "derived_plain",
        "from_str",
        stable("derived_plain", "from_str", || {
            black_box(midiserde::json::from_str::<Plain>(black_box(JSON_PLAIN)).unwrap());
        }),
    );
    let plain: Plain = midiserde::json::from_str(JSON_PLAIN).unwrap();
    record(
        &mut cases,
        "derived_plain",
        "to_string",
        stable("derived_plain", "to_string", || {
            black_box(midiserde::json::to_string(black_box(&plain)));
        }),
    );
    record(
        &mut cases,
        "derived_flatten",
        "from_str",
        stable("derived_flatten", "from_str", || {
            black_box(midiserde::json::from_str::<FlattenStruct>(black_box(JSON_PLAIN)).unwrap());
        }),
    );
    let flattened: FlattenStruct = midiserde::json::from_str(JSON_PLAIN).unwrap();
    record(
        &mut cases,
        "derived_flatten",
        "to_string",
        stable("derived_flatten", "to_string", || {
            black_box(midiserde::json::to_string(black_box(&flattened)));
        }),
    );
    record(
        &mut cases,
        "derived_flatten_capture",
        "from_str",
        stable("derived_flatten_capture", "from_str", || {
            black_box(midiserde::json::from_str::<FlattenCombo>(black_box(JSON_COMBO)).unwrap());
        }),
    );
    let captured: FlattenCombo = midiserde::json::from_str(JSON_COMBO).unwrap();
    record(
        &mut cases,
        "derived_flatten_capture",
        "to_string",
        stable("derived_flatten_capture", "to_string", || {
            black_box(midiserde::json::to_string(black_box(&captured)));
        }),
    );
    record(
        &mut cases,
        "derived_sparse",
        "from_str",
        stable("derived_sparse", "from_str", || {
            black_box(midiserde::json::from_str::<Sparse>(black_box(r#"{"id":1}"#)).unwrap());
        }),
    );
    let sparse_derived: Sparse = midiserde::json::from_str(r#"{"id":1}"#).unwrap();
    record(
        &mut cases,
        "derived_sparse",
        "to_string",
        stable("derived_sparse", "to_string", || {
            black_box(midiserde::json::to_string(black_box(&sparse_derived)));
        }),
    );
    record(
        &mut cases,
        "generated_plain",
        "from_str",
        stable("generated_plain", "from_str", || {
            black_box(midiserde::json::from_str::<PlainGen>(black_box(JSON_PLAIN)).unwrap());
        }),
    );
    let generated: PlainGen = midiserde::json::from_str(JSON_PLAIN).unwrap();
    record(
        &mut cases,
        "generated_plain",
        "to_string",
        stable("generated_plain", "to_string", || {
            black_box(midiserde::json::to_string(black_box(&generated)));
        }),
    );
    record(
        &mut cases,
        "generated_sparse",
        "from_str",
        stable("generated_sparse", "from_str", || {
            black_box(midiserde::json::from_str::<SparseGen>(black_box(r#"{"id":1}"#)).unwrap());
        }),
    );
    let sparse: SparseGen = midiserde::json::from_str(r#"{"id":1}"#).unwrap();
    record(
        &mut cases,
        "generated_sparse",
        "to_string",
        stable("generated_sparse", "to_string", || {
            black_box(midiserde::json::to_string(black_box(&sparse)));
        }),
    );
    record(
        &mut cases,
        "generated_job",
        "from_str",
        stable("generated_job", "from_str", || {
            black_box(midiserde::json::from_str::<JobGen>(black_box(JSON_JOB)).unwrap());
        }),
    );
    let job: JobGen = midiserde::json::from_str(JSON_JOB).unwrap();
    record(
        &mut cases,
        "generated_job",
        "to_string",
        stable("generated_job", "to_string", || {
            black_box(midiserde::json::to_string(black_box(&job)));
        }),
    );
    record(
        &mut cases,
        "generated_job_future",
        "from_str",
        stable("generated_job_future", "from_str", || {
            black_box(midiserde::json::from_str::<JobGen>(black_box(JSON_JOB_FUTURE)).unwrap());
        }),
    );
    let future: JobGen = midiserde::json::from_str(JSON_JOB_FUTURE).unwrap();
    record(
        &mut cases,
        "generated_job_future",
        "to_string",
        stable("generated_job_future", "to_string", || {
            black_box(midiserde::json::to_string(black_box(&future)));
        }),
    );

    let transcode_samples = record_transcode_cases(&mut cases);

    let rustc = option_env!("RUSTC_VERSION").unwrap_or("unknown");
    let target = option_env!("ALLOC_TARGET").unwrap_or("unknown");
    let revision = std::env::var("ALLOC_REVISION")
        .or_else(|_| std::env::var("GITHUB_SHA"))
        .unwrap_or_else(|_| "local".into());
    let report = format!(
        r#"{{"tool":"midiserde-alloc-compare","profile":"release","allocator":"system","fixture":"codegen-tests/alloc","iterations":{BATCH},"batches":3,"revision":"{revision}","rustc":"{rustc}","target":"{target}","cases":[{}]}}"#,
        cases.join(",")
    );
    println!("{report}");
    if let Ok(path) = std::env::var("ALLOC_REPORT") {
        std::fs::write(path, format!("{report}\n")).expect("write allocation report");
    }
    if let Ok(path) = std::env::var("ALLOC_BASELINE") {
        compare_baseline(&path, &report);
    }
    assert_transcode_cheaper(&transcode_samples);
}

#[derive(Deserialize, Serialize)]
struct FlatDto {
    name: String,
    n: u64,
    flag: bool,
}

#[derive(Deserialize, Serialize)]
struct BaseError {
    kind: String,
    message: String,
    #[mini(flatten)]
    extra: BTreeMap<String, midiserde::json::Value>,
}

#[derive(Deserialize, Serialize)]
struct ChildError {
    kind: String,
    message: String,
    challenge: String,
    nested: NestedExtra,
    #[mini(flatten)]
    extra: BTreeMap<String, midiserde::json::Value>,
}

#[derive(Deserialize, Serialize)]
struct NestedExtra {
    z: Vec<ExtraItem>,
}

#[derive(Deserialize, Serialize)]
struct ExtraItem {
    id: u64,
    label: String,
}

#[derive(Deserialize, Serialize)]
struct Row {
    id: u64,
    name: String,
    ok: bool,
}

fn record_transcode_cases(cases: &mut Vec<String>) -> Vec<(String, Sample, Sample, Sample)> {
    let mut ranked = Vec::new();
    let record = |cases: &mut Vec<String>, name: &str, direction: &str, sample: Sample| {
        cases.push(format!(
            r#"{{"name":"{name}","direction":"{direction}","alloc_ops":{},"requested_bytes":{},"peak_bytes":{},"raw_alloc_ops":{},"raw_requested_bytes":{},"raw_peak_bytes":{}}}"#,
            sample.ops,
            sample.bytes,
            sample.peak,
            sample.ops,
            sample.bytes,
            sample.peak
        ));
    };

    let flat = FlatDto {
        name: "api".into(),
        n: 8080,
        flag: true,
    };
    let text = stable_peak("transcode_flat", "text", || {
        let raw = midiserde::json::to_string(black_box(&flat));
        black_box(midiserde::json::from_str::<FlatDto>(&raw).unwrap())
    });
    let tree = stable_peak("transcode_flat", "tree", || {
        let value = to_value(black_box(&flat)).unwrap();
        black_box(from_value::<FlatDto>(&value).unwrap())
    });
    let direct = stable_peak("transcode_flat", "direct", || {
        black_box(transcode::<FlatDto>(black_box(&flat)).unwrap())
    });
    record(cases, "transcode_flat", "text", text);
    record(cases, "transcode_flat", "tree", tree);
    record(cases, "transcode_flat", "direct", direct);
    ranked.push(("transcode_flat".into(), text, tree, direct));

    let base: BaseError = midiserde::json::from_str(
        r#"{"kind":"invalid_client","message":"no","challenge":"abc","nested":{"z":[{"id":1,"label":"a"},{"id":2,"label":"b"}]},"hint":"later","e0":{"items":[0,{"k":"v0","n":-1}],"flag":true},"e1":{"items":[1,{"k":"v1","n":-2}],"flag":false},"e2":{"items":[2,{"k":"v2","n":-3}],"flag":true},"e3":{"items":[3,{"k":"v3","n":-4}],"flag":false},"e4":{"items":[4,{"k":"v4","n":-5}],"flag":true},"e5":{"items":[5,{"k":"v5","n":-6}],"flag":false},"e6":{"items":[6,{"k":"v6","n":-7}],"flag":true},"e7":{"items":[7,{"k":"v7","n":-8}],"flag":false}}"#,
    )
    .unwrap();
    let text = stable_peak("transcode_base_child", "text", || {
        let raw = midiserde::json::to_string(black_box(&base));
        black_box(midiserde::json::from_str::<ChildError>(&raw).unwrap())
    });
    let tree = stable_peak("transcode_base_child", "tree", || {
        let value = to_value(black_box(&base)).unwrap();
        black_box(from_value::<ChildError>(&value).unwrap())
    });
    let direct = stable_peak("transcode_base_child", "direct", || {
        black_box(transcode::<ChildError>(black_box(&base)).unwrap())
    });
    let member = stable_peak("transcode_base_child", "member", || {
        black_box(from_value::<String>(black_box(&base.extra["challenge"])).unwrap())
    });
    record(cases, "transcode_base_child", "text", text);
    record(cases, "transcode_base_child", "tree", tree);
    record(cases, "transcode_base_child", "direct", direct);
    record(cases, "transcode_base_child", "member", member);
    ranked.push(("transcode_base_child".into(), text, tree, direct));

    let map: BTreeMap<String, String> = (0..1000)
        .map(|i| (format!("k{i:04}"), format!("v{i:04}")))
        .collect();
    let text = stable_peak("transcode_string_map", "text", || {
        let raw = midiserde::json::to_string(black_box(&map));
        black_box(midiserde::json::from_str::<BTreeMap<String, String>>(&raw).unwrap())
    });
    let tree = stable_peak("transcode_string_map", "tree", || {
        let value = to_value(black_box(&map)).unwrap();
        black_box(from_value::<BTreeMap<String, String>>(&value).unwrap())
    });
    let direct = stable_peak("transcode_string_map", "direct", || {
        black_box(transcode::<BTreeMap<String, String>>(black_box(&map)).unwrap())
    });
    record(cases, "transcode_string_map", "text", text);
    record(cases, "transcode_string_map", "tree", tree);
    record(cases, "transcode_string_map", "direct", direct);
    ranked.push(("transcode_string_map".into(), text, tree, direct));

    let rows: Vec<Row> = (0..1000)
        .map(|i| Row {
            id: i,
            name: format!("n{i}"),
            ok: i % 2 == 0,
        })
        .collect();
    let text = stable_peak("transcode_object_array", "text", || {
        let raw = midiserde::json::to_string(black_box(&rows));
        black_box(midiserde::json::from_str::<Vec<Row>>(&raw).unwrap())
    });
    let tree = stable_peak("transcode_object_array", "tree", || {
        let value = to_value(black_box(&rows)).unwrap();
        black_box(from_value::<Vec<Row>>(&value).unwrap())
    });
    let direct = stable_peak("transcode_object_array", "direct", || {
        black_box(transcode::<Vec<Row>>(black_box(&rows)).unwrap())
    });
    record(cases, "transcode_object_array", "text", text);
    record(cases, "transcode_object_array", "tree", tree);
    record(cases, "transcode_object_array", "direct", direct);
    ranked.push(("transcode_object_array".into(), text, tree, direct));

    ranked
}

fn assert_transcode_cheaper(ranked: &[(String, Sample, Sample, Sample)]) {
    for (name, text, tree, direct) in ranked {
        for (label, other) in [("text", text), ("tree", tree)] {
            assert!(
                direct.ops <= other.ops,
                "{name} direct alloc_ops {} > {label} {}",
                direct.ops,
                other.ops
            );
            assert!(
                direct.bytes <= other.bytes,
                "{name} direct requested_bytes {} > {label} {}",
                direct.bytes,
                other.bytes
            );
            assert!(
                direct.peak <= other.peak,
                "{name} direct peak_bytes {} > {label} {}",
                direct.peak,
                other.peak
            );
        }
        println!(
            "transcode {name}: text {:?} tree {:?} direct {:?}",
            text, tree, direct
        );
    }
}

#[derive(Deserialize)]
struct Report {
    target: String,
    cases: Vec<Case>,
}

#[derive(Deserialize)]
struct Case {
    name: String,
    direction: String,
    raw_alloc_ops: u64,
    raw_requested_bytes: u64,
}

fn compare_baseline(path: &str, current_text: &str) {
    let baseline_text = std::fs::read_to_string(path).expect("read allocation baseline");
    let baseline: Report =
        midiserde::json::from_str(&baseline_text).expect("parse allocation baseline");
    let current: Report = midiserde::json::from_str(current_text).expect("parse allocation report");
    if baseline.target != current.target {
        let message = format!(
            "allocation baseline target {}, current target {}",
            baseline.target, current.target
        );
        if std::env::var_os("ALLOC_REQUIRE_MATCH").is_some() {
            panic!("{message}");
        }
        println!("skipping baseline comparison: {message}");
        return;
    }
    for case in &current.cases {
        let previous = baseline
            .cases
            .iter()
            .find(|entry| entry.name == case.name && entry.direction == case.direction)
            .unwrap_or_else(|| panic!("baseline missing {} {}", case.name, case.direction));
        print_delta(
            &case.name,
            &case.direction,
            "raw_alloc_ops",
            case.raw_alloc_ops,
            previous.raw_alloc_ops,
        );
        print_delta(
            &case.name,
            &case.direction,
            "raw_requested_bytes",
            case.raw_requested_bytes,
            previous.raw_requested_bytes,
        );
    }
}

fn print_delta(name: &str, direction: &str, metric: &str, current: u64, baseline: u64) {
    let delta = current as i64 - baseline as i64;
    if baseline == 0 {
        println!("delta {name} {direction} {metric}: {current} vs {baseline} ({delta:+})");
    } else {
        let pct = 100.0 * (current as f64 / baseline as f64 - 1.0);
        println!(
            "delta {name} {direction} {metric}: {current} vs {baseline} ({delta:+}, {pct:+.2}%)"
        );
    }
}
