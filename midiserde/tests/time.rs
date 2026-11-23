//! Tests for the `time` adapters (`with::time::{rfc3339, timestamp, duration}`).
//!
//! Most tests compare against `time`'s own serde support through `serde_json`:
//! each adapter must write the same JSON, and accept and reject the same
//! input.
//!
//! Run: `cargo test -p midiserde --features time --test time`

#[cfg(not(feature = "time"))]
#[test]
fn time_feature_disabled() {
    // Stub when time is off — file must compile.
}

#[cfg(feature = "time")]
mod tests {
    use midiserde::{json, Deserialize, Serialize};
    use time::macros::{datetime, offset};
    use time::{Date, Duration, OffsetDateTime, Time, UtcOffset};

    // ── Wrappers: midiserde adapter vs. time's serde ───────────────────────

    #[derive(Debug, PartialEq, Deserialize, Serialize)]
    struct MiniRfc3339 {
        #[mini(with = "midiserde::with::time::rfc3339")]
        v: OffsetDateTime,
    }

    #[derive(Debug, PartialEq, serde::Deserialize, serde::Serialize)]
    struct SerdeRfc3339 {
        #[serde(with = "time::serde::rfc3339")]
        v: OffsetDateTime,
    }

    #[derive(Debug, PartialEq, serde::Deserialize, serde::Serialize)]
    struct SerdeIso8601 {
        #[serde(with = "time::serde::iso8601")]
        v: OffsetDateTime,
    }

    #[derive(Debug, PartialEq, Deserialize, Serialize)]
    struct MiniTimestamp {
        #[mini(with = "midiserde::with::time::timestamp")]
        v: OffsetDateTime,
    }

    #[derive(Debug, PartialEq, serde::Deserialize, serde::Serialize)]
    struct SerdeTimestamp {
        #[serde(with = "time::serde::timestamp")]
        v: OffsetDateTime,
    }

    #[derive(Debug, PartialEq, Deserialize, Serialize)]
    struct MiniDuration {
        #[mini(with = "midiserde::with::time::duration")]
        v: Duration,
    }

    #[derive(Debug, PartialEq, serde::Deserialize, serde::Serialize)]
    struct SerdeDuration {
        v: Duration,
    }

    fn wrap(inner: &str) -> String {
        format!(r#"{{"v":{inner}}}"#)
    }

    /// A comparison table must contain both accepted and rejected inputs, or
    /// it would pass even if parsing always failed.
    fn assert_mixed(accepted: usize, total: usize) {
        assert!(
            accepted > 0 && accepted < total,
            "{accepted} of {total} accepted"
        );
    }

    /// `OffsetDateTime`'s `==` compares instants only; this also compares offsets.
    fn assert_same(actual: OffsetDateTime, expected: OffsetDateTime) {
        assert_eq!(actual, expected);
        assert_eq!(actual.offset(), expected.offset(), "offset of {actual}");
    }

    fn rfc3339_out(v: OffsetDateTime) -> String {
        json::to_string(&MiniRfc3339 { v })
    }

    fn rfc3339_in(text: &str) -> Option<OffsetDateTime> {
        json::from_str::<MiniRfc3339>(&wrap(text)).ok().map(|m| m.v)
    }

    // ── rfc3339 ────────────────────────────────────────────────────────────

    /// Values that `time::serde::rfc3339` can serialize.
    fn rfc3339_values() -> Vec<OffsetDateTime> {
        vec![
            datetime!(2024-02-21 14:30:00 UTC),
            datetime!(2024-02-21 14:30:00.5 UTC),
            datetime!(2024-02-21 14:30:00.123456789 UTC),
            datetime!(2024-02-21 14:30:00.000000001 UTC),
            datetime!(2024-02-21 14:30:00.120 UTC),
            datetime!(2024-02-21 14:30:00 -05:00),
            datetime!(2024-02-21 14:30:00 +05:45),
            datetime!(2024-02-21 14:30:00 +23:59),
            datetime!(2024-02-21 14:30:00 -23:59),
            datetime!(2024-02-29 00:00:00 UTC),
            datetime!(1969-12-31 23:59:59.5 UTC),
            datetime!(1970-01-01 00:00:00 UTC),
            datetime!(0000-01-01 00:00:00 UTC),
            datetime!(0000-01-01 00:30:00 +01:00),
            datetime!(9999-12-31 23:59:59.999999999 UTC),
            datetime!(9999-12-31 23:00:00 -05:00),
        ]
    }

    #[test]
    fn rfc3339_writes_what_time_serde_writes() {
        for v in rfc3339_values() {
            let expected = serde_json::to_string(&SerdeRfc3339 { v }).unwrap();
            assert_eq!(rfc3339_out(v), expected, "for {v}");
        }
    }

    #[test]
    fn rfc3339_reads_what_time_serde_writes() {
        for v in rfc3339_values() {
            let text = serde_json::to_string(&SerdeRfc3339 { v }).unwrap();
            let parsed: MiniRfc3339 = json::from_str(&text).unwrap();
            assert_same(parsed.v, v);
        }
    }

    #[test]
    fn rfc3339_examples() {
        assert_eq!(
            rfc3339_out(datetime!(2024-02-21 14:30:00 UTC)),
            r#"{"v":"2024-02-21T14:30:00Z"}"#
        );
        assert_eq!(
            rfc3339_out(datetime!(2024-02-21 14:30:00.5 UTC)),
            r#"{"v":"2024-02-21T14:30:00.5Z"}"#
        );
        // The offset is kept, not converted to UTC.
        assert_eq!(
            rfc3339_out(datetime!(2024-02-21 14:30:00 -05:00)),
            r#"{"v":"2024-02-21T14:30:00-05:00"}"#
        );
    }

    #[test]
    fn rfc3339_keeps_offset_on_read() {
        let v = rfc3339_in(r#""2024-02-21T14:30:00-05:00""#).unwrap();
        assert_same(v, datetime!(2024-02-21 14:30:00 -05:00));
    }

    /// Input accepted by `time::serde::rfc3339` must be accepted here with the
    /// same value, and input it rejects must be rejected, unless it starts
    /// with a sign (see `rfc3339_reads_signed_years`).
    #[test]
    fn rfc3339_accepts_and_rejects_like_time_serde() {
        let inputs = [
            r#""2024-02-21T14:30:00Z""#,
            r#""2024-02-21t14:30:00z""#,
            r#""2024-02-21 14:30:00Z""#,
            r#""2024-02-21T14:30:00-00:00""#,
            r#""2024-02-21T14:30:00+00:00""#,
            r#""2024-02-21T14:30:00.123456789123Z""#,
            r#""2016-12-31T23:59:60Z""#,
            r#""2016-12-31T18:59:60-05:00""#,
            r#""2024-02-21T23:59:60Z""#,
            r#""2024-02-21T14:30Z""#,
            r#""2024-02-21T14:30:00""#,
            r#""2024-02-21X14:30:00Z""#,
            r#""2024-02-21_14:30:00Z""#,
            r#""2024-02-21T14:30:00.Z""#,
            r#""2024-02-21T14:30:00,5Z""#,
            r#""2024-02-21T14:30:00+05""#,
            r#""2024-02-21T14:30:00+24:00""#,
            r#""2024-13-01T00:00:00Z""#,
            r#""2023-02-29T00:00:00Z""#,
            r#""2024-02-21T24:00:00Z""#,
            r#""2024-02-21T14:30:00Z[UTC]""#,
            r#""""#,
            r#""now""#,
            "1708525800",
            "null",
            "[]",
        ];
        let mut accepted = 0;
        for input in inputs {
            let expected = serde_json::from_str::<SerdeRfc3339>(&wrap(input))
                .ok()
                .map(|s| s.v);
            let actual = rfc3339_in(input);
            match (actual, expected) {
                (Some(a), Some(e)) => {
                    assert_same(a, e);
                    accepted += 1;
                }
                (None, None) => {}
                _ => panic!("{input}: midiserde {actual:?}, time serde {expected:?}"),
            }
        }
        assert_mixed(accepted, inputs.len());
    }

    #[test]
    fn rfc3339_leap_second_is_last_nanosecond() {
        let v = rfc3339_in(r#""2016-12-31T23:59:60Z""#).unwrap();
        assert_same(v, datetime!(2016-12-31 23:59:59.999999999 UTC));
    }

    /// Years outside 0000..=9999 fall back to `time::serde::iso8601`'s format.
    #[test]
    fn rfc3339_out_of_range_years_use_time_iso8601() {
        let values = [
            datetime!(-0001-12-31 23:30:00 UTC),
            datetime!(-0001-12-31 23:30:00 -01:00),
            datetime!(-0001-12-31 23:30:00.5 +05:30),
            Date::MIN.with_time(Time::MIDNIGHT).assume_utc(),
            Date::MIN
                .with_time(Time::MIDNIGHT)
                .assume_offset(offset!(+25:59)),
        ];
        for v in values {
            let expected = serde_json::to_string(&SerdeIso8601 { v }).unwrap();
            assert_eq!(rfc3339_out(v), expected, "for {v}");
            let parsed: MiniRfc3339 = json::from_str(&expected).unwrap();
            assert_same(parsed.v, v);
        }
        assert_eq!(
            rfc3339_out(datetime!(-0001-12-31 23:30:00 UTC)),
            r#"{"v":"-000001-12-31T23:30:00.000000000Z"}"#
        );
    }

    #[test]
    fn rfc3339_reads_signed_years() {
        // `time::serde::iso8601` output, including for in-range years.
        let text = serde_json::to_string(&SerdeIso8601 {
            v: datetime!(2024-02-21 14:30:00 -05:00),
        })
        .unwrap();
        assert_eq!(text, r#"{"v":"+002024-02-21T14:30:00.000000000-05:00"}"#);
        let parsed: MiniRfc3339 = json::from_str(&text).unwrap();
        assert_same(parsed.v, datetime!(2024-02-21 14:30:00 -05:00));

        assert!(rfc3339_in(r#""-0001-12-31T23:30:00Z""#).is_none());
        assert!(rfc3339_in(r#""+10000-01-01T00:00:00Z""#).is_none());
        assert!(rfc3339_in(r#""-""#).is_none());
        assert!(rfc3339_in(r#""+""#).is_none());
    }

    /// RFC 3339 offsets are whole minutes up to ±23:59. Other offsets are
    /// written in UTC, which keeps the instant.
    #[test]
    fn rfc3339_inexpressible_offsets_become_utc() {
        let with_seconds = UtcOffset::from_hms(5, 30, 15).unwrap();
        let v = datetime!(2024-02-21 14:30:00 UTC).to_offset(with_seconds);
        assert_eq!(rfc3339_out(v), r#"{"v":"2024-02-21T14:30:00Z"}"#);
        assert_same(
            rfc3339_in(r#""2024-02-21T14:30:00Z""#).unwrap(),
            datetime!(2024-02-21 14:30:00 UTC),
        );

        let negative = UtcOffset::from_hms(-5, -30, -15).unwrap();
        let v = datetime!(2024-02-21 14:30:00.25 UTC).to_offset(negative);
        assert_eq!(rfc3339_out(v), r#"{"v":"2024-02-21T14:30:00.25Z"}"#);
    }

    #[test]
    fn rfc3339_offset_past_23_hours_keeps_offset() {
        let v = datetime!(2024-02-21 14:30:00 UTC).to_offset(offset!(+24:30));
        let out = rfc3339_out(v);
        assert_eq!(out, r#"{"v":"+002024-02-22T15:00:00.000000000+24:30"}"#);
        let parsed: MiniRfc3339 = json::from_str(&out).unwrap();
        assert_same(parsed.v, v);
    }

    /// An offset with seconds at the edge of `time`'s range: UTC does not
    /// exist, so the offset's seconds are dropped. The instant moves by the
    /// dropped seconds, but the output still reads back.
    #[test]
    fn rfc3339_last_resort_drops_offset_seconds() {
        let with_seconds = UtcOffset::from_hms(5, 30, 15).unwrap();
        let v = Date::MIN
            .with_time(Time::MIDNIGHT)
            .assume_offset(with_seconds);
        assert!(v.checked_to_offset(UtcOffset::UTC).is_none());

        let out = rfc3339_out(v);
        assert_eq!(out, r#"{"v":"-009999-01-01T00:00:00.000000000+05:30"}"#);
        let parsed: MiniRfc3339 = json::from_str(&out).unwrap();
        assert_eq!(parsed.v.offset(), offset!(+05:30));
        assert_eq!(parsed.v - v, Duration::seconds(15));
    }

    #[test]
    fn rfc3339_extremes_round_trip() {
        let with_seconds = UtcOffset::from_hms(-25, -59, -59).unwrap();
        let values = [
            OffsetDateTime::UNIX_EPOCH,
            Date::MIN.with_time(Time::MIDNIGHT).assume_utc(),
            Date::MAX.with_time(Time::MAX).assume_utc(),
            Date::MAX
                .with_time(Time::MAX)
                .assume_offset(offset!(-25:59)),
            Date::MIN
                .with_time(Time::MIDNIGHT)
                .assume_offset(with_seconds),
            Date::MAX
                .with_time(Time::MAX)
                .assume_offset(offset!(+25:59:59)),
        ];
        for v in values {
            let out = rfc3339_out(v);
            let parsed: MiniRfc3339 =
                json::from_str(&out).unwrap_or_else(|_| panic!("{v} wrote {out}"));
            // Only the last-resort case may move the instant, by under a minute.
            assert!((parsed.v - v).abs() < Duration::MINUTE, "{v} → {out}");
        }
    }

    // ── timestamp ──────────────────────────────────────────────────────────

    fn timestamp_values() -> Vec<OffsetDateTime> {
        vec![
            OffsetDateTime::UNIX_EPOCH,
            datetime!(2024-02-21 14:30:00 UTC),
            datetime!(2024-02-21 14:30:00.999999999 UTC),
            datetime!(2024-02-21 09:30:00 -05:00),
            datetime!(1969-12-31 23:59:59 UTC),
            datetime!(1969-12-31 23:59:58.5 UTC),
            datetime!(1969-12-31 23:59:59.999999999 UTC),
            Date::MIN.with_time(Time::MIDNIGHT).assume_utc(),
            Date::MAX.with_time(Time::MAX).assume_utc(),
        ]
    }

    #[test]
    fn timestamp_writes_what_time_serde_writes() {
        for v in timestamp_values() {
            let expected = serde_json::to_string(&SerdeTimestamp { v }).unwrap();
            assert_eq!(json::to_string(&MiniTimestamp { v }), expected, "for {v}");
        }
    }

    #[test]
    fn timestamp_rounds_down() {
        let v = datetime!(1969-12-31 23:59:58.5 UTC);
        assert_eq!(json::to_string(&MiniTimestamp { v }), r#"{"v":-2}"#);
        let v = datetime!(2024-02-21 14:30:00.999999999 UTC);
        assert_eq!(json::to_string(&MiniTimestamp { v }), r#"{"v":1708525800}"#);
    }

    #[test]
    fn timestamp_accepts_and_rejects_like_time_serde() {
        let min = Date::MIN
            .with_time(Time::MIDNIGHT)
            .assume_utc()
            .unix_timestamp();
        let max = Date::MAX.with_time(Time::MAX).assume_utc().unix_timestamp();
        let inputs = [
            "0".to_string(),
            "1708525800".into(),
            "-1".into(),
            min.to_string(),
            (min - 1).to_string(),
            max.to_string(),
            (max + 1).to_string(),
            i64::MAX.to_string(),
            i64::MIN.to_string(),
            "9223372036854775808".into(),
            "18446744073709551615".into(),
            "1.5".into(),
            r#""1708525800""#.into(),
            "null".into(),
        ];
        let mut accepted = 0;
        for input in &inputs {
            let expected = serde_json::from_str::<SerdeTimestamp>(&wrap(input))
                .ok()
                .map(|s| s.v);
            let actual = json::from_str::<MiniTimestamp>(&wrap(input))
                .ok()
                .map(|m| m.v);
            match (actual, expected) {
                (Some(a), Some(e)) => {
                    assert_same(a, e);
                    accepted += 1;
                }
                (None, None) => {}
                _ => panic!("{input}: midiserde {actual:?}, time serde {expected:?}"),
            }
        }
        assert_mixed(accepted, inputs.len());
    }

    #[test]
    fn timestamp_reads_as_utc() {
        let parsed: MiniTimestamp = json::from_str(r#"{"v":1708525800}"#).unwrap();
        assert_same(parsed.v, datetime!(2024-02-21 14:30:00 UTC));
    }

    // ── duration ───────────────────────────────────────────────────────────

    fn duration_values() -> Vec<Duration> {
        vec![
            Duration::ZERO,
            Duration::seconds(30),
            Duration::seconds(-30),
            Duration::milliseconds(1500),
            Duration::milliseconds(-1500),
            Duration::milliseconds(-500),
            Duration::nanoseconds(1),
            Duration::nanoseconds(-1),
            Duration::new(1, 999_999_999),
            Duration::new(-1, -999_999_999),
            Duration::MIN,
            Duration::MAX,
        ]
    }

    #[test]
    fn duration_writes_what_time_serde_writes() {
        for v in duration_values() {
            let expected = serde_json::to_string(&SerdeDuration { v }).unwrap();
            assert_eq!(json::to_string(&MiniDuration { v }), expected, "for {v:?}");
        }
    }

    #[test]
    fn duration_examples() {
        let out = |v| json::to_string(&MiniDuration { v });
        assert_eq!(out(Duration::seconds(30)), r#"{"v":[30,0]}"#);
        assert_eq!(
            out(Duration::milliseconds(-1500)),
            r#"{"v":[-1,-500000000]}"#
        );
        assert_eq!(out(Duration::milliseconds(-500)), r#"{"v":[0,-500000000]}"#);
        assert_eq!(
            out(Duration::MIN),
            r#"{"v":[-9223372036854775808,-999999999]}"#
        );
        assert_eq!(
            out(Duration::MAX),
            r#"{"v":[9223372036854775807,999999999]}"#
        );
    }

    #[test]
    fn duration_round_trips() {
        for v in duration_values() {
            let parsed: MiniDuration =
                json::from_str(&json::to_string(&MiniDuration { v })).unwrap();
            assert_eq!(parsed.v, v);
        }
    }

    #[test]
    fn duration_accepts_and_rejects_like_time_serde() {
        let inputs = [
            "[30,0]",
            "[-1,-500000000]",
            "[0,-500000000]",
            "[0,500000000]",
            "[1,-500000000]",
            "[-2,500000000]",
            "[0,999999999]",
            "[0,-999999999]",
            "[0,1000000000]",
            "[0,-1000000000]",
            "[0,2147483648]",
            "[9223372036854775807,999999999]",
            "[-9223372036854775808,-999999999]",
            "[9223372036854775807,-999999999]",
            "[-9223372036854775808,999999999]",
            "[9223372036854775808,0]",
            "[1.5,0]",
            "[30]",
            "[30,0,0]",
            "[]",
            "[null,0]",
            r#""30.000000000""#,
            "30",
            "null",
        ];
        for input in inputs {
            let expected = serde_json::from_str::<SerdeDuration>(&wrap(input))
                .ok()
                .map(|s| s.v);
            let actual = json::from_str::<MiniDuration>(&wrap(input))
                .ok()
                .map(|m| m.v);
            assert_eq!(actual, expected, "{input}");
        }
        let accepted = inputs
            .iter()
            .filter(|i| serde_json::from_str::<SerdeDuration>(&wrap(i)).is_ok())
            .count();
        assert_mixed(accepted, inputs.len());
    }

    #[test]
    fn duration_normalizes_mixed_signs() {
        let read = |s: &str| json::from_str::<MiniDuration>(&wrap(s)).unwrap().v;
        assert_eq!(read("[1,-500000000]"), Duration::milliseconds(500));
        assert_eq!(read("[-2,500000000]"), Duration::milliseconds(-1500));
    }

    // ── field attributes ───────────────────────────────────────────────────

    #[derive(Debug, PartialEq, Deserialize, Serialize)]
    struct Defaults {
        #[mini(with = "midiserde::with::time::duration", default)]
        timeout: Duration,
        #[mini(with = "midiserde::with::time::rfc3339", rename = "createdAt")]
        created_at: OffsetDateTime,
    }

    #[test]
    fn with_default_and_rename() {
        let parsed: Defaults = json::from_str(r#"{"createdAt":"2024-02-21T14:30:00Z"}"#).unwrap();
        assert_eq!(parsed.timeout, Duration::ZERO);
        assert_same(parsed.created_at, datetime!(2024-02-21 14:30:00 UTC));
        assert_eq!(
            json::to_string(&parsed),
            r#"{"timeout":[0,0],"createdAt":"2024-02-21T14:30:00Z"}"#
        );
    }

    #[test]
    fn missing_field_without_default_is_an_error() {
        assert!(json::from_str::<MiniDuration>("{}").is_err());
        assert!(json::from_str::<MiniRfc3339>("{}").is_err());
        assert!(json::from_str::<MiniTimestamp>("{}").is_err());
    }
}
