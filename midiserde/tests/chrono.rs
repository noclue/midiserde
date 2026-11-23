//! Tests for the deprecated chrono adapters (`with::{rfc3339, timestamp, time_delta}`).
//!
//! These adapters are frozen: the JSON they write must not change. Output is
//! checked against the chrono calls the released version made
//! (`to_rfc3339`, `timestamp`, `num_seconds` / `subsec_nanos`). Input is
//! checked against chrono's own serde output.
//!
//! Run: `cargo test -p midiserde --features chrono --test chrono`

#![allow(deprecated)]

#[cfg(not(feature = "chrono"))]
#[test]
fn chrono_feature_disabled() {
    // Stub when chrono is off — file must compile.
}

#[cfg(feature = "chrono")]
mod tests {
    use chrono::{DateTime, TimeDelta, TimeZone, Utc};
    use midiserde::{json, Deserialize, Serialize};

    #[derive(Debug, PartialEq, Deserialize, Serialize)]
    struct WithRfc3339 {
        name: String,
        #[mini(with = "midiserde::with::rfc3339")]
        created_at: DateTime<Utc>,
    }

    #[derive(Debug, PartialEq, Deserialize, Serialize)]
    struct WithTimestamp {
        name: String,
        #[mini(with = "midiserde::with::timestamp")]
        created_at: DateTime<Utc>,
    }

    #[derive(Debug, PartialEq, Deserialize, Serialize)]
    struct WithTimeDelta {
        name: String,
        #[mini(with = "midiserde::with::time_delta")]
        timeout: TimeDelta,
    }

    #[derive(Debug, PartialEq, Deserialize, Serialize)]
    struct MiniRfc3339 {
        #[mini(with = "midiserde::with::rfc3339")]
        v: DateTime<Utc>,
    }

    #[derive(Debug, PartialEq, Deserialize, Serialize)]
    struct MiniTimestamp {
        #[mini(with = "midiserde::with::timestamp")]
        v: DateTime<Utc>,
    }

    #[derive(Debug, PartialEq, Deserialize, Serialize)]
    struct MiniTimeDelta {
        #[mini(with = "midiserde::with::time_delta")]
        v: TimeDelta,
    }

    #[derive(Debug, PartialEq, serde::Deserialize, serde::Serialize)]
    struct SerdeDateTime {
        v: DateTime<Utc>,
    }

    #[derive(Debug, PartialEq, serde::Deserialize, serde::Serialize)]
    struct SerdeTimeDelta {
        v: TimeDelta,
    }

    fn wrap(inner: &str) -> String {
        format!(r#"{{"v":{inner}}}"#)
    }

    fn at(seconds: i64, nanos: u32) -> DateTime<Utc> {
        DateTime::from_timestamp(seconds, nanos).unwrap()
    }

    fn instants() -> Vec<DateTime<Utc>> {
        vec![
            at(0, 0),
            at(1_708_525_800, 0),
            at(1_708_525_800, 500_000_000),
            at(1_708_525_800, 123_456_789),
            at(1_708_525_800, 1),
            at(1_708_525_800, 120_000),
            at(-1, 0),
            at(-2, 500_000_000),
            at(-62_167_219_200, 0),           // 0000-01-01
            at(253_402_300_799, 0),           // 9999-12-31T23:59:59Z
            at(1_483_228_799, 1_500_000_000), // leap second 2016-12-31T23:59:60.5Z
        ]
    }

    fn deltas() -> Vec<TimeDelta> {
        vec![
            TimeDelta::zero(),
            TimeDelta::seconds(30),
            TimeDelta::seconds(-30),
            TimeDelta::milliseconds(1500),
            TimeDelta::milliseconds(-1500),
            TimeDelta::milliseconds(-500),
            TimeDelta::nanoseconds(1),
            TimeDelta::nanoseconds(-1),
            TimeDelta::new(1, 999_999_999).unwrap(),
            TimeDelta::MIN,
            TimeDelta::MAX,
        ]
    }

    // ── Released behavior ──────────────────────────────────────────────────

    #[test]
    fn rfc3339_roundtrip() {
        let dt = Utc.with_ymd_and_hms(2024, 2, 21, 14, 30, 0).unwrap();
        let v = WithRfc3339 {
            name: "event".into(),
            created_at: dt,
        };
        let j = json::to_string(&v);
        assert_eq!(
            j,
            r#"{"name":"event","created_at":"2024-02-21T14:30:00+00:00"}"#
        );
        let parsed: WithRfc3339 = json::from_str(&j).unwrap();
        assert_eq!(v, parsed);
    }

    #[test]
    fn timestamp_roundtrip() {
        let dt = Utc.with_ymd_and_hms(2024, 2, 21, 14, 30, 0).unwrap();
        let v = WithTimestamp {
            name: "event".into(),
            created_at: dt,
        };
        let j = json::to_string(&v);
        assert_eq!(j, r#"{"name":"event","created_at":1708525800}"#);
        let parsed: WithTimestamp = json::from_str(&j).unwrap();
        assert_eq!(v, parsed);
    }

    #[test]
    fn time_delta_roundtrip() {
        let v = WithTimeDelta {
            name: "config".into(),
            timeout: TimeDelta::try_seconds(30).unwrap(),
        };
        let j = json::to_string(&v);
        assert_eq!(j, r#"{"name":"config","timeout":[30,0]}"#);
        let parsed: WithTimeDelta = json::from_str(&j).unwrap();
        assert_eq!(v, parsed);
    }

    #[test]
    fn rfc3339_output_is_to_rfc3339() {
        for v in instants() {
            let expected = format!(r#"{{"v":"{}"}}"#, v.to_rfc3339());
            assert_eq!(json::to_string(&MiniRfc3339 { v }), expected);
        }
        let out = |v| json::to_string(&MiniRfc3339 { v });
        assert_eq!(
            out(at(1_708_525_800, 500_000_000)),
            r#"{"v":"2024-02-21T14:30:00.500+00:00"}"#
        );
        assert_eq!(
            out(at(1_483_228_799, 1_500_000_000)),
            r#"{"v":"2016-12-31T23:59:60.500+00:00"}"#
        );
    }

    #[test]
    fn rfc3339_round_trips() {
        for v in instants() {
            let parsed: MiniRfc3339 = json::from_str(&json::to_string(&MiniRfc3339 { v })).unwrap();
            assert_eq!(parsed.v, v);
        }
    }

    #[test]
    fn rfc3339_converts_offsets_to_utc() {
        let parsed: MiniRfc3339 = json::from_str(r#"{"v":"2024-02-21T09:30:00-05:00"}"#).unwrap();
        assert_eq!(parsed.v, at(1_708_525_800, 0));
        let parsed: MiniRfc3339 = json::from_str(r#"{"v":"2024-02-21T14:30:00Z"}"#).unwrap();
        assert_eq!(parsed.v, at(1_708_525_800, 0));
    }

    #[test]
    fn rfc3339_rejects_non_rfc3339() {
        for input in [
            r#""not-a-date""#,
            r#""2024-02-21T14:30:00""#,
            r#""2024-02-21""#,
            r#""+002024-02-21T14:30:00Z""#,
            r#""""#,
            "1708525800",
            "null",
        ] {
            assert!(
                json::from_str::<MiniRfc3339>(&wrap(input)).is_err(),
                "{input}"
            );
        }
    }

    #[test]
    fn timestamp_output_is_timestamp() {
        for v in instants() {
            let expected = format!(r#"{{"v":{}}}"#, v.timestamp());
            assert_eq!(json::to_string(&MiniTimestamp { v }), expected);
        }
        // Rounds down before the epoch, like chrono's `serde::ts_seconds`.
        assert_eq!(
            json::to_string(&MiniTimestamp {
                v: at(-2, 500_000_000)
            }),
            r#"{"v":-2}"#
        );
    }

    #[test]
    fn timestamp_reads_range() {
        let read = |s: &str| json::from_str::<MiniTimestamp>(&wrap(s)).ok().map(|m| m.v);
        assert_eq!(read("-1"), Some(at(-1, 0)));
        assert_eq!(read("1708525800"), Some(at(1_708_525_800, 0)));
        let max = DateTime::<Utc>::MAX_UTC.timestamp();
        let min = DateTime::<Utc>::MIN_UTC.timestamp();
        assert!(read(&max.to_string()).is_some());
        assert!(read(&min.to_string()).is_some());
        assert!(read(&(max + 1).to_string()).is_none());
        assert!(read(&(min - 1).to_string()).is_none());
        assert!(read("1.5").is_none());
        assert!(read(r#""1708525800""#).is_none());
    }

    /// Released versions cast with `as i64`, which turned these into negative
    /// timestamps. They are now rejected.
    #[test]
    fn timestamp_rejects_u64_above_i64() {
        for input in ["9223372036854775808", "18446744073709551615"] {
            assert!(
                json::from_str::<MiniTimestamp>(&wrap(input)).is_err(),
                "{input}"
            );
        }
    }

    #[test]
    fn time_delta_output_is_num_seconds_and_subsec_nanos() {
        for v in deltas() {
            let expected = format!(r#"{{"v":[{},{}]}}"#, v.num_seconds(), v.subsec_nanos());
            assert_eq!(json::to_string(&MiniTimeDelta { v }), expected, "{v:?}");
        }
        let out = |v| json::to_string(&MiniTimeDelta { v });
        assert_eq!(
            out(TimeDelta::milliseconds(-1500)),
            r#"{"v":[-1,-500000000]}"#
        );
        assert_eq!(
            out(TimeDelta::milliseconds(-500)),
            r#"{"v":[0,-500000000]}"#
        );
    }

    // ── Reading chrono's serde output ──────────────────────────────────────

    #[test]
    fn rfc3339_reads_chrono_serde() {
        for v in instants() {
            let text = serde_json::to_string(&SerdeDateTime { v }).unwrap();
            let parsed: MiniRfc3339 = json::from_str(&text).unwrap();
            assert_eq!(parsed.v, v, "{text}");
        }
    }

    #[test]
    fn time_delta_reads_chrono_serde() {
        for v in deltas() {
            let text = serde_json::to_string(&SerdeTimeDelta { v }).unwrap();
            let parsed: MiniTimeDelta = json::from_str(&text).unwrap();
            assert_eq!(parsed.v, v, "{text}");
        }
        let text = serde_json::to_string(&SerdeTimeDelta {
            v: TimeDelta::milliseconds(-1500),
        })
        .unwrap();
        assert_eq!(text, r#"{"v":[-2,500000000]}"#);
    }

    // ── Reading its own output (negative fractions) ────────────────────────

    /// Released versions wrote `[-1, -500000000]` for −1.5s but could not
    /// read it back. Both forms now read.
    #[test]
    fn time_delta_round_trips() {
        for v in deltas() {
            let out = json::to_string(&MiniTimeDelta { v });
            let parsed: MiniTimeDelta = json::from_str(&out).unwrap();
            assert_eq!(parsed.v, v, "{out}");
        }
    }

    #[test]
    fn time_delta_input_forms() {
        let read = |s: &str| json::from_str::<MiniTimeDelta>(&wrap(s)).ok().map(|m| m.v);
        assert_eq!(read("[30,0]"), Some(TimeDelta::seconds(30)));
        assert_eq!(read("[-2,500000000]"), Some(TimeDelta::milliseconds(-1500)));
        assert_eq!(
            read("[-1,-500000000]"),
            Some(TimeDelta::milliseconds(-1500))
        );
        assert_eq!(read("[-1,500000000]"), Some(TimeDelta::milliseconds(-500)));
        assert_eq!(read("[0,-500000000]"), Some(TimeDelta::milliseconds(-500)));
        assert_eq!(
            read("[0,999999999]"),
            Some(TimeDelta::nanoseconds(999_999_999))
        );
        assert_eq!(
            read("[0,-999999999]"),
            Some(TimeDelta::nanoseconds(-999_999_999))
        );
    }

    #[test]
    fn time_delta_rejects_invalid() {
        let max = TimeDelta::MAX;
        let min = TimeDelta::MIN;
        for input in [
            "[1,-500000000]".to_string(),
            "[0,1000000000]".into(),
            "[0,-1000000000]".into(),
            "[0,2147483648]".into(),
            format!("[{},0]", max.num_seconds() + 1),
            format!("[{},{}]", max.num_seconds(), max.subsec_nanos() + 1),
            format!("[{},0]", min.num_seconds() - 1),
            format!("[{},{}]", min.num_seconds(), min.subsec_nanos() - 1),
            "[9223372036854775807,999999999]".into(),
            "[30]".into(),
            "[30,0,0]".into(),
            "[]".into(),
            "[1.5,0]".into(),
            "30".into(),
            r#""PT30S""#.into(),
            "null".into(),
        ] {
            assert!(
                json::from_str::<MiniTimeDelta>(&wrap(&input)).is_err(),
                "{input}"
            );
        }
    }
}
