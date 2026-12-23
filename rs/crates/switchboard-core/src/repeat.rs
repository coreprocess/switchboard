//! Loops: messages an agent set to come back to itself.

use croner::{
    Cron,
    parser::{CronParser, Seconds, Year},
};
use jiff::tz::TimeZone;
use serde::{Deserialize, Serialize};
use time::OffsetDateTime;
use utoipa::ToSchema;

use crate::{Error, Result, Timestamp};

pub const MAX_LOOP_MESSAGE_CHARS: usize = 20_000;
/// Only so many ticks are looked at to find out how close together they are.
const CHECKED_TICKS: usize = 200;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Rhythm {
    Every {
        minutes: u32,
    },
    /// Five fields: minute, hour, day of the month, month, day of the week.
    Cron {
        expression: String,
        /// Such as `Europe/Berlin`.
        timezone: String,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct Loop {
    pub id: String,
    pub agent_id: String,
    pub message: String,
    pub rhythm: Rhythm,
    pub next_at: Timestamp,
    /// The last tick that reached the agent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_at: Option<Timestamp>,
    pub created_at: Timestamp,
}

/// A named time zone (`Europe/Berlin`), or an error when there is none of that name.
pub fn time_zone(name: &str) -> Result<TimeZone> {
    TimeZone::get(name).map_err(|_| Error::invalid(format!("there is no time zone '{name}'")))
}

/// The moment on the clocks of a time zone, to the second and with its offset.
pub fn local_time(moment: Timestamp, zone: &TimeZone) -> Result<String> {
    Ok(zoned(moment, zone)?
        .strftime("%Y-%m-%dT%H:%M:%S%:z")
        .to_string())
}

fn zoned(moment: Timestamp, zone: &TimeZone) -> Result<jiff::Zoned> {
    let moment = jiff::Timestamp::from_second(moment.unix_timestamp()).map_err(Error::internal)?;
    Ok(moment.to_zoned(zone.clone()))
}

fn parse_cron(expression: &str) -> Option<Cron> {
    // nicknames such as `@hourly` are no five fields
    if expression.split_whitespace().count() != 5 {
        return None;
    }
    CronParser::builder()
        .seconds(Seconds::Disallowed)
        .year(Year::Disallowed)
        .build()
        .parse(expression.trim())
        .ok()
}

/// When a loop may come back at the earliest that reached its agent at `last`.
pub fn earliest_after(last: Timestamp, min_minutes: u32) -> Timestamp {
    let into_minute = std::time::Duration::from_secs(last.second().into());
    last - into_minute + std::time::Duration::from_secs(u64::from(min_minutes) * 60)
}

impl Rhythm {
    /// The first tick after a moment.
    pub fn next_after(&self, moment: Timestamp) -> Result<Timestamp> {
        match self {
            Self::Every { minutes } => OffsetDateTime::from(moment)
                .checked_add(time::Duration::minutes((*minutes).into()))
                .map(Timestamp::from)
                .ok_or_else(|| Error::invalid("a loop cannot come back that late")),
            Self::Cron {
                expression,
                timezone,
            } => {
                let cron = parse_cron(expression).ok_or_else(|| {
                    Error::invalid(format!(
                        "'{expression}' is not a cron expression with five fields"
                    ))
                })?;
                let next = cron
                    .find_next_occurrence(&zoned(moment, &time_zone(timezone)?)?, false)
                    .map_err(|_| Error::invalid(format!("'{expression}' never comes")))?;
                OffsetDateTime::from_unix_timestamp(next.timestamp().as_second())
                    .map(Timestamp::from)
                    .map_err(Error::internal)
            }
        }
    }

    /// The next tick that is due after `now` and at least `min_minutes` after the `last` one that reached the agent.
    /// Schedules know whole minutes, so the distance counts from the minute of the last one: a tick that came some
    /// seconds late does not cost the one after it.
    pub fn next_tick(
        &self,
        now: Timestamp,
        last: Option<Timestamp>,
        min_minutes: u32,
    ) -> Result<Timestamp> {
        let Some(earliest) = last.map(|last| earliest_after(last, min_minutes)) else {
            return self.next_after(now);
        };
        match self {
            Self::Every { .. } => Ok(self.next_after(now)?.max(earliest)),
            Self::Cron { .. } => {
                self.next_after(now.max(earliest - std::time::Duration::from_secs(1)))
            }
        }
    }

    /// Refuses what cannot be read and what comes back faster than `min_minutes`.
    pub fn validate(&self, min_minutes: u32) -> Result<()> {
        let too_often = || {
            Error::invalid(format!(
                "a loop comes back after {min_minutes} minutes at the earliest"
            ))
        };
        match self {
            Self::Every { minutes } => {
                if *minutes < min_minutes.max(1) {
                    return Err(too_often());
                }
                self.next_after(Timestamp::now())?;
            }
            Self::Cron { .. } => {
                let min = time::Duration::minutes(i64::from(min_minutes));
                let mut tick = self.next_after(Timestamp::now())?;
                for _ in 0..CHECKED_TICKS {
                    let next = self.next_after(tick)?;
                    if *next - *tick < min {
                        return Err(too_often());
                    }
                    tick = next;
                }
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cron(expression: &str, timezone: &str) -> Rhythm {
        Rhythm::Cron {
            expression: expression.to_owned(),
            timezone: timezone.to_owned(),
        }
    }

    fn at(text: &str) -> Timestamp {
        Timestamp::parse(text).expect("a time")
    }

    #[test]
    fn schedules_have_five_fields_and_a_time_zone() {
        assert!(cron("7 * * * *", "Europe/Berlin").validate(5).is_ok());
        for (expression, zone) in [
            ("0 7 * * * *", "Europe/Berlin"),
            ("every hour", "Europe/Berlin"),
            ("@hourly", "Europe/Berlin"),
            ("a b c d e", "Europe/Berlin"),
            ("7 * * * *", "Mars/Base"),
            ("0 0 30 2 *", "UTC"),
        ] {
            assert!(cron(expression, zone).validate(5).is_err(), "{expression}");
        }
    }

    #[test]
    fn ticks_follow_the_clock_on_the_wall() {
        let daily = cron("0 9 * * *", "Europe/Berlin");
        // the night before brought the switch to winter time
        assert_eq!(
            daily
                .next_after(at("2026-10-24T10:00:00Z"))
                .expect("a tick"),
            at("2026-10-25T08:00:00Z")
        );
        let every = Rhythm::Every { minutes: 90 };
        assert_eq!(
            every
                .next_after(at("2026-10-24T10:00:00Z"))
                .expect("a tick"),
            at("2026-10-24T11:30:00Z")
        );
    }

    #[test]
    fn loops_keep_their_distance() {
        assert!(Rhythm::Every { minutes: 4 }.validate(5).is_err());
        assert!(Rhythm::Every { minutes: 5 }.validate(5).is_ok());
        assert!(cron("* * * * *", "UTC").validate(5).is_err());
        assert!(cron("*/5 * * * *", "UTC").validate(5).is_ok());
        assert!(cron("0,1 9 * * *", "UTC").validate(5).is_err());
        // years are fine as long as there is a date for them
        let years = |years: u32| Rhythm::Every {
            minutes: years * 366 * 24 * 60,
        };
        assert!(years(20).validate(5).is_ok());
        let never = Rhythm::Every { minutes: u32::MAX };
        assert!(never.validate(5).is_err());
    }

    #[test]
    fn a_tick_keeps_its_distance_to_the_last_one() {
        let next = |rhythm: &Rhythm, last: &str, min| {
            let next = rhythm.next_tick(at(last), Some(at(last)), min);
            next.expect("a tick").to_string()
        };
        let often = cron("*/5 * * * *", "UTC");
        // ten seconds after a tick that came late, the next one would be due
        assert_eq!(
            next(&often, "2026-10-24T10:04:50Z", 5),
            "2026-10-24T10:10:00Z"
        );
        // a few seconds of delay cost no tick
        assert_eq!(
            next(&often, "2026-10-24T10:05:07Z", 5),
            "2026-10-24T10:10:00Z"
        );
        // the minimum was raised after the loop was set
        assert_eq!(
            next(&often, "2026-10-24T10:05:07Z", 15),
            "2026-10-24T10:20:00Z"
        );
        let every = Rhythm::Every { minutes: 5 };
        assert_eq!(
            next(&every, "2026-10-24T10:05:07Z", 5),
            "2026-10-24T10:10:07Z"
        );
        assert_eq!(
            next(&every, "2026-10-24T10:05:00Z", 15),
            "2026-10-24T10:20:00Z"
        );
    }

    #[test]
    fn local_times_carry_their_offset() {
        let zone = time_zone("Europe/Berlin").expect("a zone");
        assert_eq!(
            local_time(at("2026-12-23T10:00:00Z"), &zone).expect("a time"),
            "2026-12-23T11:00:00+01:00"
        );
    }
}
