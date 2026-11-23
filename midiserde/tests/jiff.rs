//! Tests for the jiff adapters (`with::jiff::{rfc3339, timestamp, signed_duration}`).
//!
//! Most tests compare against jiff's own serde support through `serde_json`:
//! each adapter must write the same JSON, and accept and reject the same
//! input.
//!
//! Run: `cargo test -p midiserde --features jiff --test jiff`

#[cfg(not(feature = "jiff"))]
#[test]
fn jiff_feature_disabled() {
    // Stub when jiff is off — file must compile.
}

#[cfg(feature = "jiff")]
mod tests {
    use jiff::{SignedDuration, Timestamp};
    use midiserde::{json, Deserialize, Serialize};

    // ── Wrappers: midiserde adapter vs. jiff's serde ───────────────────────

    #[derive(Debug, PartialEq, Deserialize, Serialize)]
    struct MiniRfc3339 {
        #[mini(with = "midiserde::with::jiff::rfc3339")]
        v: Timestamp,
    }

    #[derive(Debug, PartialEq, serde::Deserialize, serde::Serialize)]
    struct SerdeTimestampStr {
        v: Timestamp,
    }

    #[derive(Debug, PartialEq, Deserialize, Serialize)]
    struct MiniTimestamp {
        #[mini(with = "midiserde::with::jiff::timestamp")]
        v: Timestamp,
    }

    #[derive(Debug, PartialEq, serde::Deserialize, serde::Serialize)]
    struct SerdeTimestampSecond {
        #[serde(with = "jiff::fmt::serde::timestamp::second::required")]
        v: Timestamp,
    }

    #[derive(Debug, PartialEq, Deserialize, Serialize)]
    struct MiniDuration {
        #[mini(with = "midiserde::with::jiff::signed_duration")]
        v: SignedDuration,
    }

    #[derive(Debug, PartialEq, serde::Deserialize, serde::Serialize)]
    struct SerdeDuration {
        v: SignedDuration,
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

    fn ts(seconds: i64, nanos: i32) -> Timestamp {
        Timestamp::new(seconds, nanos).unwrap()
    }

    fn timestamp_values() -> Vec<Timestamp> {
        vec![
            Timestamp::UNIX_EPOCH,
            ts(1_708_525_800, 0),
            ts(1_708_525_800, 500_000_000),
            ts(1_708_525_800, 123_456_789),
            ts(1_708_525_800, 1),
            ts(1_708_525_800, 999_999_999),
            ts(1_709_164_800, 0), // 2024-02-29
            ts(-1, 0),
            ts(-1, -500_000_000),
            ts(0, -1),
            ts(-62_167_219_200, 0), // 0000-01-01
            ts(-62_167_219_201, 0), // -0001-12-31T23:59:59Z
            Timestamp::MIN,
            Timestamp::MAX,
        ]
    }

    // ── rfc3339 ────────────────────────────────────────────────────────────

    #[test]
    fn rfc3339_writes_what_jiff_serde_writes() {
        for v in timestamp_values() {
            let expected = serde_json::to_string(&SerdeTimestampStr { v }).unwrap();
            assert_eq!(json::to_string(&MiniRfc3339 { v }), expected, "for {v}");
        }
    }

    #[test]
    fn rfc3339_round_trips() {
        for v in timestamp_values() {
            let out = json::to_string(&MiniRfc3339 { v });
            let parsed: MiniRfc3339 = json::from_str(&out).unwrap();
            assert_eq!(parsed.v, v, "{out}");
            let from_serde: MiniRfc3339 =
                json::from_str(&serde_json::to_string(&SerdeTimestampStr { v }).unwrap()).unwrap();
            assert_eq!(from_serde.v, v);
        }
    }

    #[test]
    fn rfc3339_examples() {
        let out = |v| json::to_string(&MiniRfc3339 { v });
        assert_eq!(out(ts(1_708_525_800, 0)), r#"{"v":"2024-02-21T14:30:00Z"}"#);
        assert_eq!(
            out(ts(1_708_525_800, 500_000_000)),
            r#"{"v":"2024-02-21T14:30:00.5Z"}"#
        );
        assert_eq!(out(Timestamp::MIN), r#"{"v":"-009999-01-02T01:59:59Z"}"#);
        assert_eq!(
            out(Timestamp::MAX),
            r#"{"v":"9999-12-30T22:00:00.999999999Z"}"#
        );
    }

    /// Input jiff's serde accepts must be accepted here with the same value,
    /// and input it rejects must be rejected.
    #[test]
    fn rfc3339_accepts_and_rejects_like_jiff_serde() {
        let inputs = [
            r#""2024-02-21T14:30:00Z""#,
            r#""2024-02-21t14:30:00z""#,
            r#""2024-02-21 14:30:00Z""#,
            r#""2024-02-21T14:30Z""#,
            r#""2024-02-21T14Z""#,
            r#""2024-02-21T14:30:00-00:00""#,
            r#""2024-02-21T14:30:00-05:00""#,
            r#""2024-02-21T14:30:00+05:30:15""#,
            r#""2024-02-21T14:30:00,5Z""#,
            r#""2024-02-21T14:30:00.123456789Z""#,
            r#""2024-02-21T14:30:00.1234567891Z""#,
            r#""2016-12-31T23:59:60Z""#,
            r#""+002024-02-21T14:30:00Z""#,
            r#""-009999-01-02T01:59:59Z""#,
            r#""-009999-01-02T01:59:58Z""#,
            r#""9999-12-30T22:00:01Z""#,
            r#""2024-02-21T14:30:00-05:00[America/New_York]""#,
            r#""2024-02-21T14:30:00Z[UTC]""#,
            r#""20240221T143000Z""#,
            r#""2024-02-21T14:30:00""#,
            r#""2024-02-21""#,
            r#""2024-02-21X14:30:00Z""#,
            r#""2024-13-01T00:00:00Z""#,
            r#""2023-02-29T00:00:00Z""#,
            r#""""#,
            r#""now""#,
            "1708525800",
            "null",
        ];
        let mut accepted = 0;
        for input in inputs {
            let expected = serde_json::from_str::<SerdeTimestampStr>(&wrap(input))
                .ok()
                .map(|s| s.v);
            let actual = json::from_str::<MiniRfc3339>(&wrap(input))
                .ok()
                .map(|m| m.v);
            assert_eq!(actual, expected, "{input}");
            accepted += usize::from(actual.is_some());
        }
        assert_mixed(accepted, inputs.len());
    }

    #[test]
    fn rfc3339_converts_offsets_to_utc() {
        let parsed: MiniRfc3339 = json::from_str(r#"{"v":"2024-02-21T09:30:00-05:00"}"#).unwrap();
        assert_eq!(parsed.v, ts(1_708_525_800, 0));
        assert_eq!(json::to_string(&parsed), r#"{"v":"2024-02-21T14:30:00Z"}"#);
    }

    // ── timestamp ──────────────────────────────────────────────────────────

    #[test]
    fn timestamp_writes_what_jiff_serde_writes() {
        for v in timestamp_values() {
            let expected = serde_json::to_string(&SerdeTimestampSecond { v }).unwrap();
            assert_eq!(json::to_string(&MiniTimestamp { v }), expected, "for {v}");
        }
    }

    /// Jiff truncates toward zero; chrono and `time` round down.
    #[test]
    fn timestamp_truncates_toward_zero() {
        let out = |v| json::to_string(&MiniTimestamp { v });
        assert_eq!(out(ts(-1, -500_000_000)), r#"{"v":-1}"#);
        assert_eq!(out(ts(0, -1)), r#"{"v":0}"#);
        assert_eq!(out(ts(1_708_525_800, 999_999_999)), r#"{"v":1708525800}"#);
    }

    #[test]
    fn timestamp_accepts_and_rejects_like_jiff_serde() {
        let min = Timestamp::MIN.as_second();
        let max = Timestamp::MAX.as_second();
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
            "1.5".into(),
            r#""1708525800""#.into(),
            "null".into(),
        ];
        let mut accepted = 0;
        for input in &inputs {
            let expected = serde_json::from_str::<SerdeTimestampSecond>(&wrap(input))
                .ok()
                .map(|s| s.v);
            let actual = json::from_str::<MiniTimestamp>(&wrap(input))
                .ok()
                .map(|m| m.v);
            assert_eq!(actual, expected, "{input}");
            accepted += usize::from(actual.is_some());
        }
        assert_mixed(accepted, inputs.len());
    }

    // ── signed_duration ────────────────────────────────────────────────────

    fn duration_values() -> Vec<SignedDuration> {
        vec![
            SignedDuration::ZERO,
            SignedDuration::from_secs(30),
            SignedDuration::from_secs(-30),
            SignedDuration::from_millis(1500),
            SignedDuration::from_millis(-1500),
            SignedDuration::from_millis(-500),
            SignedDuration::from_nanos(1),
            SignedDuration::from_nanos(-1),
            SignedDuration::from_secs(60),
            SignedDuration::from_hours(25),
            SignedDuration::new(90_061, 5),
            SignedDuration::new(1, 999_999_999),
            SignedDuration::MIN,
            SignedDuration::MAX,
        ]
    }

    #[test]
    fn signed_duration_writes_what_jiff_serde_writes() {
        for v in duration_values() {
            let expected = serde_json::to_string(&SerdeDuration { v }).unwrap();
            assert_eq!(json::to_string(&MiniDuration { v }), expected, "for {v:?}");
        }
    }

    #[test]
    fn signed_duration_examples() {
        let out = |v| json::to_string(&MiniDuration { v });
        assert_eq!(out(SignedDuration::ZERO), r#"{"v":"PT0S"}"#);
        assert_eq!(out(SignedDuration::from_secs(30)), r#"{"v":"PT30S"}"#);
        assert_eq!(
            out(SignedDuration::from_millis(-1500)),
            r#"{"v":"-PT1.5S"}"#
        );
        assert_eq!(out(SignedDuration::from_hours(25)), r#"{"v":"PT25H"}"#);
        assert_eq!(
            out(SignedDuration::from_nanos(1)),
            r#"{"v":"PT0.000000001S"}"#
        );
    }

    #[test]
    fn signed_duration_round_trips() {
        for v in duration_values() {
            let out = json::to_string(&MiniDuration { v });
            let parsed: MiniDuration = json::from_str(&out).unwrap();
            assert_eq!(parsed.v, v, "{out}");
        }
    }

    #[test]
    fn signed_duration_accepts_and_rejects_like_jiff_serde() {
        let inputs = [
            r#""PT1.5S""#,
            r#""-PT1.5S""#,
            r#""+PT1.5S""#,
            r#""pt1.5s""#,
            r#""PT1M""#,
            r#""PT25H1M1S""#,
            r#""PT0S""#,
            r#""PT1,5S""#,
            r#""1s 500ms""#,
            r#""1.5s""#,
            r#""1s 500ms ago""#,
            r#""2562047788015215h 30m 7s 999ms 999µs 999ns""#,
            r#""PT2562047788015215H30M8S""#,
            r#""PT9223372036854775808S""#,
            r#""P1D""#,
            r#""P1Y""#,
            r#""PT""#,
            r#""P""#,
            r#""30""#,
            r#""""#,
            "30",
            "[30,0]",
            "null",
        ];
        let mut accepted = 0;
        for input in inputs {
            let expected = serde_json::from_str::<SerdeDuration>(&wrap(input))
                .ok()
                .map(|s| s.v);
            let actual = json::from_str::<MiniDuration>(&wrap(input))
                .ok()
                .map(|m| m.v);
            assert_eq!(actual, expected, "{input}");
            accepted += usize::from(actual.is_some());
        }
        assert_mixed(accepted, inputs.len());
    }

    /// The `[seconds, nanoseconds]` array an earlier draft used is not jiff's
    /// format and is rejected.
    #[test]
    fn signed_duration_rejects_pair() {
        assert!(json::from_str::<MiniDuration>(r#"{"v":[30,0]}"#).is_err());
    }

    // ── field attributes ───────────────────────────────────────────────────

    #[derive(Debug, PartialEq, Deserialize, Serialize)]
    struct Defaults {
        #[mini(with = "midiserde::with::jiff::signed_duration", default)]
        timeout: SignedDuration,
        #[mini(with = "midiserde::with::jiff::rfc3339", rename = "createdAt")]
        created_at: Timestamp,
        #[mini(with = "midiserde::with::jiff::timestamp")]
        updated_at: Timestamp,
    }

    #[test]
    fn with_default_and_rename() {
        let parsed: Defaults =
            json::from_str(r#"{"createdAt":"2024-02-21T14:30:00Z","updated_at":0}"#).unwrap();
        assert_eq!(parsed.timeout, SignedDuration::ZERO);
        assert_eq!(parsed.created_at, ts(1_708_525_800, 0));
        assert_eq!(parsed.updated_at, Timestamp::UNIX_EPOCH);
        assert_eq!(
            json::to_string(&parsed),
            r#"{"timeout":"PT0S","createdAt":"2024-02-21T14:30:00Z","updated_at":0}"#
        );
    }

    #[test]
    fn missing_field_without_default_is_an_error() {
        assert!(json::from_str::<MiniDuration>("{}").is_err());
        assert!(json::from_str::<MiniRfc3339>("{}").is_err());
        assert!(json::from_str::<MiniTimestamp>("{}").is_err());
    }
}
