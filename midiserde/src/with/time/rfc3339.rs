//! `time::OffsetDateTime` ↔ RFC 3339 string (e.g. `"2024-02-21T14:30:00Z"`).
//!
//! Requires the `time` feature. Matches `time::serde::rfc3339`: the value is
//! formatted and parsed with `time`'s [`Rfc3339`] format, and the offset is
//! kept as written (`"2024-02-21T14:30:00-05:00"` stays at `-05:00`).
//!
//! # Values RFC 3339 cannot express
//!
//! `time::serde::rfc3339` returns a serialization error for these, but a
//! miniserde serializer cannot fail. This adapter writes them instead:
//!
//! - **Years outside `0000..=9999`** (e.g. `Date::MIN`) are written in
//!   `time`'s ISO 8601 serde format, with a signed six-digit year:
//!   `"-000001-12-31T23:30:00.000000000Z"`. That is what
//!   `time::serde::iso8601` writes.
//! - **Offsets with seconds** or beyond ±23:59 are converted to UTC, so the
//!   instant is kept and the offset becomes `Z`.
//! - In the one case neither works (an offset with seconds whose UTC instant
//!   is outside `time`'s range), the offset's seconds are dropped, which moves
//!   the instant by less than a minute.
//!
//! Deserialization accepts RFC 3339 as `time` parses it (including a `t` or
//! space separator and leap seconds, stored as `23:59:59.999999999`). A string
//! starting with `+` or `-` is parsed as the ISO 8601 form above, so every
//! value this adapter writes reads back.
//!
//! # Usage
//!
//! ```rust
//! use midiserde::{Deserialize, Serialize};
//!
//! #[derive(Deserialize, Serialize)]
//! struct Event {
//!     #[mini(with = "midiserde::with::time::rfc3339")]
//!     created_at: time::OffsetDateTime,
//! }
//! ```

use miniserde::de::Visitor;
use miniserde::ser::Fragment;
use time::format_description::well_known::iso8601::{Config, EncodedConfig};
use time::format_description::well_known::{Iso8601, Rfc3339};
use time::{OffsetDateTime, UtcOffset};

use crate::with::wire::{Place, StrTag};

/// The configuration `time::serde::iso8601` uses: ISO 8601 with a six-digit year.
const EXTENDED_YEAR: EncodedConfig = Config::DEFAULT.set_year_is_six_digits(true).encode();

/// Deserialization: parses an RFC 3339 string into an `OffsetDateTime`.
pub fn begin(out: &mut Option<OffsetDateTime>) -> &mut dyn Visitor {
    Place::<OffsetDateTime, StrTag>::new(out)
}

/// Serialization: formats `OffsetDateTime` as RFC 3339, keeping its offset.
pub fn serialize(value: &OffsetDateTime) -> Fragment<'_> {
    Fragment::Str(std::borrow::Cow::Owned(format(*value)))
}

fn format(value: OffsetDateTime) -> String {
    if let Ok(text) = value.format(&Rfc3339) {
        return text;
    }
    // Year outside 0..=9999 with a whole-minute offset.
    if let Ok(text) = value.format(&Iso8601::<EXTENDED_YEAR>) {
        return text;
    }
    // The offset has seconds, which neither format can write.
    if let Some(utc) = value.checked_to_offset(UtcOffset::UTC) {
        if let Ok(text) = utc.format(&Rfc3339) {
            return text;
        }
        if let Ok(text) = utc.format(&Iso8601::<EXTENDED_YEAR>) {
            return text;
        }
    }
    // An offset with seconds, and UTC is outside `time`'s range. Keep the
    // local date and time with the offset's whole minutes.
    let (hours, minutes, _) = value.offset().as_hms();
    let offset = UtcOffset::from_hms(hours, minutes, 0).unwrap_or(UtcOffset::UTC);
    let value = value.replace_offset(offset);
    value
        .format(&Iso8601::<EXTENDED_YEAR>)
        .unwrap_or_else(|_| write_extended_year(value))
}

/// Writes `value` in the `Iso8601::<EXTENDED_YEAR>` layout by hand.
///
/// `format` has not been seen to fail for a whole-minute offset, but a
/// miniserde serializer cannot report an error, so the last fallback must
/// not fail either. Writing an empty string would serialize successfully
/// and then fail to read back.
fn write_extended_year(value: OffsetDateTime) -> String {
    let (hours, minutes, _) = value.offset().as_hms();
    let offset = if hours == 0 && minutes == 0 {
        "Z".to_owned()
    } else {
        let sign = if hours < 0 || minutes < 0 { '-' } else { '+' };
        format!(
            "{sign}{:02}:{:02}",
            hours.unsigned_abs(),
            minutes.unsigned_abs()
        )
    };
    format!(
        "{:+07}-{:02}-{:02}T{:02}:{:02}:{:02}.{:09}{offset}",
        value.year(),
        u8::from(value.month()),
        value.day(),
        value.hour(),
        value.minute(),
        value.second(),
        value.nanosecond(),
    )
}

impl Visitor for Place<OffsetDateTime, StrTag> {
    fn string(&mut self, s: &str) -> miniserde::Result<()> {
        let parsed = if s.starts_with(['+', '-']) {
            OffsetDateTime::parse(s, &Iso8601::<EXTENDED_YEAR>)
        } else {
            OffsetDateTime::parse(s, &Rfc3339)
        };
        self.out = Some(parsed.map_err(|_| miniserde::Error)?);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use time::{Date, PrimitiveDateTime, Time};

    fn values() -> Vec<OffsetDateTime> {
        let offsets = [(0, 0), (5, 30), (-5, -45), (23, 59), (-23, -59)];
        let datetimes = [
            PrimitiveDateTime::new(Date::MIN, Time::MIDNIGHT),
            PrimitiveDateTime::new(Date::MAX, Time::MAX),
            PrimitiveDateTime::new(
                Date::from_calendar_date(-1, time::Month::December, 31).unwrap(),
                Time::from_hms_nano(23, 30, 0, 123_456_789).unwrap(),
            ),
            PrimitiveDateTime::new(
                Date::from_calendar_date(2024, time::Month::February, 21).unwrap(),
                Time::from_hms(14, 30, 0).unwrap(),
            ),
        ];
        datetimes
            .iter()
            .flat_map(|dt| {
                offsets
                    .iter()
                    .map(move |&(h, m)| dt.assume_offset(UtcOffset::from_hms(h, m, 0).unwrap()))
            })
            .collect()
    }

    #[test]
    fn hand_written_fallback_matches_time() {
        for value in values() {
            let expected = value.format(&Iso8601::<EXTENDED_YEAR>).unwrap();
            assert_eq!(write_extended_year(value), expected, "{value}");
        }
    }

    #[test]
    fn hand_written_fallback_reads_back() {
        for value in values() {
            let text = write_extended_year(value);
            let mut out = None;
            Visitor::string(Place::<OffsetDateTime, StrTag>::new(&mut out), &text).unwrap();
            assert_eq!(out, Some(value), "{text}");
        }
    }
}
