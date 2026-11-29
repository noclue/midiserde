//! Compile tests for macro error reporting and adapter deprecation.
//!
//! Run: `cargo test -p midiserde --features full --test compiletest`
//!
//! Each `tests/invalid/*.rs` is compiled; compilation must fail and stderr must match `*.stderr`.
//! `tests/deprecated/*.rs` and `tests/warnings/*.rs` deny deprecation warnings, so they must fail the same way.
//! `tests/not_deprecated/*.rs`, `tests/allowed/*.rs` and `tests/warnings_allowed/*.rs` deny all
//! warnings and must build and run.
//! To update .stderr: `TRYBUILD=overwrite cargo test -p midiserde --features full --test compiletest`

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

#[cfg(all(feature = "macros", feature = "reqwest"))]
#[test]
fn streaming_accepts_recursive_types() {
    let t = trybuild::TestCases::new();
    t.pass("tests/reqwest_compile/pass_*.rs");
    t.compile_fail("tests/reqwest_compile/fail_*.rs");
}
