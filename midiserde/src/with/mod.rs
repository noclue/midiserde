#[cfg(any(
    feature = "base64",
    feature = "chrono",
    feature = "jiff",
    feature = "time"
))]
#[allow(unsafe_code)]
mod wire;

#[cfg(feature = "base64")]
pub mod base64;

#[cfg(feature = "chrono")]
#[deprecated(
    since = "0.1.2",
    note = "chrono is unmaintained (RUSTSEC-2026-0543); use `midiserde::with::jiff::rfc3339` or `midiserde::with::time::rfc3339`"
)]
pub mod rfc3339;
#[cfg(feature = "chrono")]
#[deprecated(
    since = "0.1.2",
    note = "chrono is unmaintained (RUSTSEC-2026-0543); use `midiserde::with::jiff::signed_duration` or `midiserde::with::time::duration`"
)]
pub mod time_delta;
#[cfg(feature = "chrono")]
#[deprecated(
    since = "0.1.2",
    note = "chrono is unmaintained (RUSTSEC-2026-0543); use `midiserde::with::jiff::timestamp` or `midiserde::with::time::timestamp`"
)]
pub mod timestamp;

#[cfg(feature = "jiff")]
pub mod jiff;

#[cfg(feature = "time")]
pub mod time;
