//! Job schedules: cron expressions with five fields in a time zone.

use croner::{
    Cron,
    parser::{CronParser, Seconds, Year},
};
use jiff::tz::TimeZone;
use time::OffsetDateTime;

use crate::moment::zoned;

/// A named time zone (`Europe/Berlin`), or `None` when there is none of that name.
pub fn time_zone(name: &str) -> Option<TimeZone> {
    TimeZone::get(name).ok()
}

#[derive(Debug, Clone)]
pub struct Schedule {
    cron: Cron,
    zone: TimeZone,
}

impl Schedule {
    pub fn parse(expression: &str, timezone: &str) -> Option<Self> {
        // nicknames such as `@hourly` are no five fields
        if expression.split_whitespace().count() != 5 {
            return None;
        }
        let cron = CronParser::builder()
            .seconds(Seconds::Disallowed)
            .year(Year::Disallowed)
            .build()
            .parse(expression.trim())
            .ok()?;
        Some(Self {
            cron,
            zone: time_zone(timezone)?,
        })
    }

    /// The first tick after a moment; `None` when there is none (the 30th of February).
    pub fn next_after(&self, moment: OffsetDateTime) -> Option<OffsetDateTime> {
        let next = self
            .cron
            .find_next_occurrence(&zoned(moment, &self.zone), false)
            .ok()?;
        OffsetDateTime::from_unix_timestamp(next.timestamp().as_second()).ok()
    }
}

#[cfg(test)]
mod tests {
    use time::macros::datetime;

    use super::*;

    #[test]
    fn schedules_have_five_fields_and_a_time_zone() {
        assert!(Schedule::parse("7 * * * *", "Europe/Berlin").is_some());
        assert!(Schedule::parse("0 7 * * * *", "Europe/Berlin").is_none());
        assert!(Schedule::parse("every hour", "Europe/Berlin").is_none());
        assert!(Schedule::parse("@hourly", "Europe/Berlin").is_none());
        assert!(Schedule::parse("a b c d e", "Europe/Berlin").is_none());
        assert!(Schedule::parse("7 * * * *", "Mars/Base").is_none());
    }

    #[test]
    fn ticks_follow_the_clock_on_the_wall() {
        let daily = Schedule::parse("0 9 * * *", "Europe/Berlin").expect("a schedule");
        // the night before brought the switch to winter time
        assert_eq!(
            daily.next_after(datetime!(2026-10-24 10:00 UTC)),
            Some(datetime!(2026-10-25 08:00 UTC))
        );
        let minutely = Schedule::parse("* * * * *", "UTC").expect("a schedule");
        assert_eq!(
            minutely.next_after(datetime!(2026-10-24 10:00 UTC)),
            Some(datetime!(2026-10-24 10:01 UTC))
        );
        let never = Schedule::parse("0 0 30 2 *", "UTC").expect("a schedule");
        assert_eq!(never.next_after(datetime!(2026-10-24 10:00 UTC)), None);
    }
}
