//! Moments as Switchboard writes and shows them.

use std::time::Duration;

use jiff::{Timestamp as Instant, tz::TimeZone};
use time::{
    OffsetDateTime, UtcOffset, format_description::FormatItem,
    format_description::well_known::Rfc3339, macros::format_description,
};

const ISO: &[FormatItem<'_>] =
    format_description!("[year]-[month]-[day]T[hour]:[minute]:[second].[subsecond digits:3]Z");
const DAY: &[FormatItem<'_>] = format_description!("[year]-[month]-[day]");

/// The current time in milliseconds, the precision of chat platforms and header lines.
pub fn system_now() -> OffsetDateTime {
    whole_millis(OffsetDateTime::now_utc())
}

pub fn whole_millis(moment: OffsetDateTime) -> OffsetDateTime {
    let utc = moment.to_offset(UtcOffset::UTC);
    utc.replace_millisecond(utc.millisecond()).unwrap_or(utc)
}

/// `2026-10-31T10:00:00.000Z`, as in header lines and tool results.
pub fn iso(moment: OffsetDateTime) -> String {
    moment
        .to_offset(UtcOffset::UTC)
        .format(ISO)
        .expect("the format has no optional parts")
}

/// An RFC 3339 time from outside.
pub fn parse_iso(text: &str) -> Option<OffsetDateTime> {
    OffsetDateTime::parse(text, &Rfc3339).ok().map(whole_millis)
}

/// The UTC day: what happens "once a day" happens once per such day.
pub fn utc_day(moment: OffsetDateTime) -> String {
    moment
        .to_offset(UtcOffset::UTC)
        .format(DAY)
        .expect("the format has no optional parts")
}

pub fn days(count: u32) -> Duration {
    Duration::from_secs(u64::from(count) * 24 * 60 * 60)
}

/// The moment in a time zone; moments outside the calendar's range are the epoch.
pub fn zoned(moment: OffsetDateTime, zone: &TimeZone) -> jiff::Zoned {
    Instant::from_nanosecond(moment.unix_timestamp_nanos())
        .unwrap_or_default()
        .to_zoned(zone.clone())
}

/// As people see it: `YYYY-MM-DD HH:mm` in the given time zone.
pub fn local(moment: OffsetDateTime, zone: &TimeZone) -> String {
    zoned(moment, zone).strftime("%Y-%m-%d %H:%M").to_string()
}

/// Teams message IDs are the message's time in milliseconds; `None` for IDs of another shape.
pub fn of_message_id(message_id: &str) -> Option<OffsetDateTime> {
    let digits = (12..=14).contains(&message_id.len())
        && message_id.bytes().all(|byte| byte.is_ascii_digit());
    let millis: i128 = digits.then(|| message_id.parse().ok()).flatten()?;
    OffsetDateTime::from_unix_timestamp_nanos(millis * 1_000_000).ok()
}

#[cfg(test)]
mod tests {
    use time::macros::datetime;

    use super::*;

    #[test]
    fn moments_are_written_in_milliseconds() {
        assert_eq!(
            iso(datetime!(2026-10-31 10:00 UTC)),
            "2026-10-31T10:00:00.000Z"
        );
        let parsed = parse_iso("2026-10-31T12:00:00.1239+02:00").expect("a time");
        assert_eq!(iso(parsed), "2026-10-31T10:00:00.123Z");
        assert!(parse_iso("yesterday").is_none());
    }

    #[test]
    fn people_see_their_time_zone() {
        let berlin = TimeZone::get("Europe/Berlin").expect("a time zone");
        assert_eq!(
            local(datetime!(2026-07-01 22:30 UTC), &berlin),
            "2026-07-02 00:30"
        );
        assert_eq!(
            local(datetime!(2026-12-01 22:30 UTC), &berlin),
            "2026-12-01 23:30"
        );
    }

    #[test]
    fn message_ids_tell_the_time() {
        let posted = of_message_id("1793400000000").expect("a time");
        assert_eq!(iso(posted), "2026-10-30T22:40:00.000Z");
        assert!(of_message_id("5000").is_none());
        assert!(of_message_id("17934000000x0").is_none());
    }
}
