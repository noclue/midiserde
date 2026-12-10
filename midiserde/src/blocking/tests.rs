//! `cargo +nightly miri test -p midiserde --features stream,blocking,macros,base64 --lib -- blocking::`

use std::borrow::Cow;
use std::io::{self, ErrorKind, Read};
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Instant;

use miniserde::json::{self, Value};
use miniserde::ser::{Fragment, Seq, Serialize};

use super::{to_reader, to_sized_reader, JsonReader, LengthMismatch};

#[cfg(all(feature = "macros", feature = "base64"))]
use crate::stream_fuzz_gen as gen;

fn drain(reader: &mut JsonReader<'_>, size: usize) -> io::Result<Vec<u8>> {
    let mut out = Vec::new();
    let mut buf = vec![0u8; size];
    loop {
        let n = reader.read(&mut buf)?;
        if n == 0 {
            assert_eq!(reader.read(&mut buf).unwrap(), 0);
            return Ok(out);
        }
        assert!(n >= 1, "a non-empty read returned 0 before the value ended");
        out.extend_from_slice(&buf[..n]);
    }
}

fn assert_reads_match(value: &dyn Serialize, size: usize) {
    let expected = json::to_string(value);
    let mut reader = to_reader(&value);
    assert_eq!(reader.read(&mut []).unwrap(), 0, "empty read must not fail");
    let got = drain(&mut reader, size).unwrap();
    assert_eq!(got, expected.as_bytes(), "read size {size}");

    let mut sized = to_sized_reader(&value);
    assert_eq!(sized.content_length(), Some(expected.len() as u64));
    assert_eq!(sized.read(&mut []).unwrap(), 0);
    let before = sized.content_length();
    let mut buf = vec![0u8; size.max(1)];
    let n = sized.read(&mut buf).unwrap();
    assert_eq!(sized.content_length(), before);
    let mut rest = buf[..n].to_vec();
    rest.extend(drain(&mut sized, size).unwrap());
    assert_eq!(sized.content_length(), before);
    assert_eq!(rest, expected.as_bytes(), "sized read size {size}");
}

struct Flip {
    long: AtomicBool,
}

impl Serialize for Flip {
    fn begin(&self) -> Fragment<'_> {
        if self.long.fetch_xor(true, Ordering::Relaxed) {
            Fragment::Str(Cow::Borrowed("hello"))
        } else {
            Fragment::Str(Cow::Borrowed("ab"))
        }
    }
}

fn length_mismatch(err: &io::Error) -> LengthMismatch {
    assert_eq!(err.kind(), ErrorKind::InvalidData);
    err.get_ref()
        .and_then(|inner| inner.downcast_ref::<LengthMismatch>().cloned())
        .unwrap_or_else(|| panic!("expected LengthMismatch, got {err}"))
}

fn assert_sized_mismatch(long_first: bool, read_size: usize, expected_len: u64, actual: u64) {
    let value = Flip {
        long: AtomicBool::new(long_first),
    };
    let mut reader = JsonReader::sized(&value);
    assert_eq!(reader.content_length(), Some(expected_len));
    let mut ok_bytes = 0u64;
    let mut buf = vec![0u8; read_size];
    let mismatch = loop {
        match reader.read(&mut buf) {
            Ok(0) => panic!("sized mismatch ended with Ok(0) after {ok_bytes} bytes"),
            Ok(n) => {
                ok_bytes += n as u64;
                assert!(
                    ok_bytes < expected_len,
                    "an Ok read reached the declared length while the value was unfinished"
                );
            }
            Err(err) => break length_mismatch(&err),
        }
    };
    assert_eq!(
        mismatch,
        LengthMismatch {
            expected: expected_len,
            actual,
        }
    );
    let again = length_mismatch(&reader.read(&mut buf).unwrap_err());
    assert_eq!(again, mismatch);
    assert_eq!(
        length_mismatch(&reader.read(&mut []).unwrap_err()),
        mismatch
    );
    assert_eq!(reader.content_length(), Some(expected_len));
}

struct Boom;

impl Serialize for Boom {
    fn begin(&self) -> Fragment<'_> {
        panic!("boom in begin");
    }
}

struct Pit {
    slot: Box<BorrowPoint>,
}

#[derive(Clone)]
struct BorrowPoint {
    text: String,
    deeper: Option<Box<BorrowPoint>>,
}

struct OwnedIter {
    rc: Rc<u8>,
    slot: Box<BorrowPoint>,
    step: u8,
}

struct BorrowIter<'a> {
    rc: Rc<u8>,
    text: &'a str,
    deeper: Option<&'a BorrowPoint>,
    step: u8,
}

impl Serialize for Pit {
    fn begin(&self) -> Fragment<'_> {
        Fragment::Seq(Box::new(OwnedIter {
            rc: Rc::new(1),
            slot: Box::new((*self.slot).clone()),
            step: 0,
        }))
    }
}

impl Seq for OwnedIter {
    fn next(&mut self) -> Option<&dyn Serialize> {
        let _ = self.rc.as_ref();
        if self.step == 0 {
            self.step = 1;
            Some(&*self.slot)
        } else {
            None
        }
    }
}

impl Serialize for BorrowPoint {
    fn begin(&self) -> Fragment<'_> {
        Fragment::Seq(Box::new(BorrowIter {
            rc: Rc::new(1),
            text: &self.text,
            deeper: self.deeper.as_deref(),
            step: 0,
        }))
    }
}

impl Seq for BorrowIter<'_> {
    fn next(&mut self) -> Option<&dyn Serialize> {
        let _ = self.rc.as_ref();
        match self.step {
            0 => {
                self.step = 1;
                Some(&self.text)
            }
            1 => {
                self.step = 2;
                self.deeper.map(|point| point as &dyn Serialize)
            }
            _ => None,
        }
    }
}

fn chain(depth: usize) -> BorrowPoint {
    let mut point = BorrowPoint {
        text: "a\"b".to_owned(),
        deeper: None,
    };
    for _ in 1..depth {
        point = BorrowPoint {
            text: "a\"b".to_owned(),
            deeper: Some(Box::new(point)),
        };
    }
    point
}

#[test]
fn primitives_match_to_string_at_every_read_size() {
    let mut chars = String::new();
    for b in 0u8..=0x7f {
        chars.push(b as char);
    }
    chars.push('€');
    chars.push('🦀');
    let value: Value =
        json::from_str(r#"{"b":1,"a":[true,null,"hi\n\"\\",{"z":[]}],"empty":{}}"#).unwrap();
    let samples: [&dyn Serialize; 6] = [&0u64, &true, &chars, &value, &"hello", &()];
    for sample in samples {
        for size in 1..=64 {
            assert_reads_match(sample, size);
        }
        assert_reads_match(sample, 8 * 1024);
        assert_reads_match(sample, 128 * 1024);
    }
}

#[test]
#[cfg_attr(miri, ignore)]
#[cfg(all(feature = "macros", feature = "base64"))]
fn generators_match_to_string() {
    let text = gen::FuzzValue::Str(gen::controls());
    let long = gen::FuzzValue::Str(gen::long_text(4_000));
    let array = gen::nested_array(32);
    let object = gen::nested_object(32);
    let doc = gen::sample_doc();
    let fixed: [&dyn Serialize; 5] = [&text, &long, &array, &object, &doc];
    for value in fixed {
        for size in 1..=64 {
            assert_reads_match(value, size);
        }
        assert_reads_match(value, 8 * 1024);
        assert_reads_match(value, 128 * 1024);
    }

    arbtest::arbtest(|u| {
        let size = *u.choose(&[1usize, 2, 3, 7, 31, 64, 8 * 1024, 128 * 1024])?;
        if u.arbitrary()? {
            let doc: gen::Doc = u.arbitrary()?;
            assert_reads_match(&doc, size);
        } else {
            let value: gen::FuzzValue = u.arbitrary()?;
            assert_reads_match(&value, size);
        }
        Ok(())
    });
}

#[test]
fn sized_length_mismatch_withholds_the_completing_read() {
    for size in [1usize, 2, 3, 4, 7, 64] {
        assert_sized_mismatch(true, size, 7, 4);
        assert_sized_mismatch(false, size, 4, 5);
    }
}

#[test]
fn serialize_panic_poisons_the_reader() {
    let value = Boom;
    let mut reader = to_reader(&value);
    let panicked = catch_unwind(AssertUnwindSafe(|| {
        let mut buf = [0u8; 8];
        let _ = reader.read(&mut buf);
    }));
    assert!(panicked.is_err());
    for mut buf in [vec![0u8; 4], Vec::new()] {
        let err = reader.read(&mut buf).unwrap_err();
        assert_eq!(err.kind(), ErrorKind::Other);
        assert_eq!(
            err.to_string(),
            "JSON serializer panicked earlier; the body is incomplete"
        );
    }
}

#[test]
fn length_pass_panic_leaves_sized() {
    let panicked = catch_unwind(|| {
        let _ = JsonReader::sized(&Boom);
    });
    assert!(panicked.is_err());
}

#[test]
fn self_borrowing_nest_matches_to_string_one_byte_at_a_time() {
    let value = Pit {
        slot: Box::new(chain(40)),
    };
    assert_reads_match(&value, 1);
}

#[test]
#[cfg_attr(miri, ignore)]
fn reader_throughput_against_to_string() {
    let strings = {
        let piece = "a".repeat(1024);
        let per = (1024 + 3) as u64;
        let n = ((1024 * 1024 - 1) / per).max(1) as usize;
        vec![piece; n]
    };
    let numbers: Vec<f64> = (0..20_000)
        .map(|i| (i as f64) * 0.123456789 + 1.0)
        .collect();
    for (name, value) in [
        ("strings", &strings as &dyn Serialize),
        ("numbers", &numbers),
    ] {
        let expected = json::to_string(value);
        let started = Instant::now();
        let built = json::to_string(value);
        assert_eq!(built, expected);
        println!(
            "blocking kind={name} shape=to_string bytes={} ms={:.3}",
            expected.len(),
            started.elapsed().as_secs_f64() * 1000.0
        );
        for size in [1024usize, 8 * 1024, 128 * 1024] {
            let started = Instant::now();
            let got = drain(&mut to_reader(&value), size).unwrap();
            assert_eq!(got, expected.as_bytes());
            println!(
                "blocking kind={name} shape=read size={size} bytes={} ms={:.3}",
                got.len(),
                started.elapsed().as_secs_f64() * 1000.0
            );
        }
    }
}
