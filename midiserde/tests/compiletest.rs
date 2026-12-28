//! Compile tests for macro error reporting and adapter deprecation.
//!
//! Run: `cargo test -p midiserde --all-features --test compiletest`
//!
//! Each `tests/invalid/*.rs` is compiled; compilation must fail and stderr must match `*.stderr`.
//! `tests/deprecated/*.rs` and `tests/warnings/*.rs` deny deprecation warnings, so they must fail the same way.
//! `tests/not_deprecated/*.rs`, `tests/allowed/*.rs` and `tests/warnings_allowed/*.rs` deny all
//! warnings and must build and run.
//! To update .stderr: `TRYBUILD=overwrite cargo test -p midiserde --all-features --test compiletest`

#[cfg(feature = "macros")]
#[test]
fn invalid() {
    let t = trybuild::TestCases::new();
    t.compile_fail("tests/invalid/*.rs");
}

#[cfg(all(feature = "macros", feature = "chrono"))]
#[test]
fn chrono_adapters_are_deprecated() {
    let t = trybuild::TestCases::new();
    t.compile_fail("tests/deprecated/*.rs");
}

#[cfg(all(
    feature = "macros",
    feature = "base64",
    feature = "jiff",
    feature = "time"
))]
#[test]
fn current_adapters_are_not_deprecated() {
    let t = trybuild::TestCases::new();
    t.pass("tests/not_deprecated/*.rs");
}

#[cfg(all(feature = "macros", feature = "chrono", feature = "jiff"))]
#[test]
fn chrono_deprecation_can_be_allowed() {
    let t = trybuild::TestCases::new();
    t.pass("tests/allowed/*.rs");
}

#[cfg(feature = "macros")]
#[test]
fn attribute_mistakes_warn() {
    let t = trybuild::TestCases::new();
    t.compile_fail("tests/warnings/*.rs");
}

#[cfg(feature = "macros")]
#[test]
fn attribute_mistake_warnings_can_be_allowed() {
    let t = trybuild::TestCases::new();
    t.pass("tests/warnings_allowed/*.rs");
}

#[cfg(feature = "macros")]
#[test]
fn derives_compile_under_deny_warnings() {
    let t = trybuild::TestCases::new();
    t.pass("tests/deny_warnings/*.rs");
}

#[cfg(all(feature = "macros", feature = "stream"))]
#[test]
fn streaming_accepts_recursive_types() {
    let t = trybuild::TestCases::new();
    t.pass("tests/stream_compile/pass_*.rs");
}

#[cfg(feature = "blocking")]
#[test]
fn reader_cannot_outlive_its_value() {
    let t = trybuild::TestCases::new();
    t.compile_fail("tests/blocking_compile/fail_*.rs");
}
