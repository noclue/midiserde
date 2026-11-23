//! `#[mini(with = "midiserde::with::...")]` — chrono types for dates and durations.
//!
//! Requires the `chrono` feature. Supports:
//! - `rfc3339` — `DateTime<Utc>` ↔ RFC 3339. Chrono writes UTC as `+00:00`
//! - `timestamp` — `DateTime<Utc>` ↔ Unix timestamp (seconds)
//! - `time_delta` — `TimeDelta` ↔ `[seconds, nanoseconds]` array
//!
//! The chrono adapters are deprecated; see the `jiff` and `time` examples.
//!
//! Run with: `cargo run -p midiserde_examples --example chrono`

#![allow(deprecated)]

use chrono::TimeZone;
use midiserde::{json, Deserialize, Serialize};

#[derive(Debug, PartialEq, Deserialize, Serialize)]
struct EventRfc3339 {
    name: String,
    #[mini(with = "midiserde::with::rfc3339")]
    created_at: chrono::DateTime<chrono::Utc>,
}

#[derive(Debug, PartialEq, Deserialize, Serialize)]
struct EventTimestamp {
    name: String,
    #[mini(with = "midiserde::with::timestamp")]
    created_at: chrono::DateTime<chrono::Utc>,
}

#[derive(Debug, PartialEq, Deserialize, Serialize)]
struct Config {
    name: String,
    #[mini(with = "midiserde::with::time_delta")]
    timeout: chrono::TimeDelta,
}

fn main() {
    // ── RFC 3339: human-readable date string ─────────────────────────────
    let json_rfc3339 = r#"{"name": "event", "created_at": "2024-02-21T14:30:00Z"}"#;

    let event: EventRfc3339 = json::from_str(json_rfc3339).unwrap();
    assert_eq!(event.name, "event");
    assert_eq!(
        event.created_at,
        chrono::Utc
            .with_ymd_and_hms(2024, 2, 21, 14, 30, 0)
            .unwrap()
    );

    let out = json::to_string(&event);
    assert!(out.contains("2024-02-21") && out.contains("14:30:00"));

    let roundtrip: EventRfc3339 = json::from_str(&out).unwrap();
    assert_eq!(event, roundtrip);

    // ── Timestamp: Unix seconds as JSON number ──────────────────────────────
    let json_timestamp = r#"{"name": "event", "created_at": 1708533000}"#; // Unix seconds

    let event_ts: EventTimestamp = json::from_str(json_timestamp).unwrap();
    assert_eq!(event_ts.name, "event");
    assert_eq!(event_ts.created_at.timestamp(), 1708533000);

    let out_ts = json::to_string(&event_ts);
    assert!(out_ts.contains("1708533000"));

    let roundtrip_ts: EventTimestamp = json::from_str(&out_ts).unwrap();
    assert_eq!(event_ts, roundtrip_ts);

    // ── TimeDelta: [secs, nanos] array (matches chrono serde format) ───────
    let json_time_delta = r#"{"name": "config", "timeout": [30, 0]}"#;

    let config: Config = json::from_str(json_time_delta).unwrap();
    assert_eq!(config.name, "config");
    assert_eq!(config.timeout.num_seconds(), 30);

    let out_td = json::to_string(&config);
    assert!(out_td.contains(r#""timeout":[30,0]"#));

    let roundtrip_config: Config = json::from_str(&out_td).unwrap();
    assert_eq!(config, roundtrip_config);

    println!("Chrono OK: rfc3339, timestamp, time_delta");
}
