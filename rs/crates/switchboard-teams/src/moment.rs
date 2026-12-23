//! Moments as Switchboard writes and shows them.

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

fn whole_millis(moment: OffsetDateTime) -> OffsetDateTime {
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
}
