//! When a request to a model is sent again, and when the agent's readers hear of it.

use std::time::{Duration, Instant};

use switchboard_core::{event::ProblemKind, model::ModelError};

/// How often a request is sent in all when it fails for a reason that may pass, other than a busy provider.
const ATTEMPTS: u32 = 8;
const FIRST_PAUSE: Duration = Duration::from_secs(2);
const LONGEST_PAUSE: Duration = Duration::from_secs(60);
/// How often the readers are told that a request still waits for a busy provider.
const TELL_EVERY: Duration = Duration::from_secs(5 * 60);
/// A pause grows by up to a quarter of itself, by chance: agents that met a limit together would ask again together.
/// This is the divisor for a random byte.
const STRETCH_BY_BYTE: u32 = 4 * 256;

/// What follows from a failed request.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct Next {
    /// How long to wait before the request is sent again; nothing when it is given up.
    pub wait: Option<Duration>,
    /// Why the request failed, with what was tried and what comes next.
    pub reason: String,
    /// Whether the readers are told the reason now.
    pub is_told: bool,
}

/// The tries of one request. A pod that takes the crew over begins anew, with the request.
pub(crate) struct Retries {
    /// How long the request is sent again while the provider is busy.
    patience: Duration,
    /// When the provider was busy first. An answer that broke off after a long time has used up no patience.
    busy_since: Option<Instant>,
    /// The failures that count against `ATTEMPTS`.
    failures: u32,
    /// The times the provider was busy.
    refusals: u32,
    pause: Duration,
    /// When the readers heard last of a rate limit, and of an overload. Each has its own time: a provider that
    /// answers with the one, then the other would be told of with every try.
    told_of_limit: Option<Instant>,
    told_of_overload: Option<Instant>,
}

impl Retries {
    pub const fn new(patience: Duration) -> Self {
        Self {
            patience,
            busy_since: None,
            failures: 0,
            refusals: 0,
            pause: FIRST_PAUSE,
            told_of_limit: None,
            told_of_overload: None,
        }
    }

    /// Decides about a request that failed at `now`. `wrote` says that text of an answer had arrived: followers saw
    /// it and have to hear that it does not count. `chance` is a random byte, which stretches the pause.
    pub fn after(&mut self, error: &ModelError, wrote: bool, now: Instant, chance: u8) -> Next {
        if !error.is_busy() {
            self.failures += 1;
            let goes_on = error.is_transient() && self.failures < ATTEMPTS;
            return Next {
                wait: goes_on.then(|| self.pause(error, chance)),
                reason: error.to_string(),
                is_told: true,
            };
        }
        // A limit lasts as long as others use the deployment, which no number of tries says anything about.
        self.refusals += 1;
        let since = *self.busy_since.get_or_insert(now);
        let waited = now.saturating_duration_since(since);
        let wait = (waited < self.patience).then(|| self.pause(error, chance));
        let told = match error {
            ModelError::Overloaded => &mut self.told_of_overload,
            _ => &mut self.told_of_limit,
        };
        let is_due = told.is_none_or(|at| now.saturating_duration_since(at) >= TELL_EVERY);
        let is_told = wait.is_none() || wrote || is_due;
        if is_told {
            *told = Some(now);
        }
        Next {
            wait,
            reason: self.reason(error, waited, wait),
            is_told,
        }
    }

    /// The next pause. It grows with every try, also when the provider asks for less: a limit per minute is reached
    /// again at once by a crew that asks every other second. Chance only makes it longer, so it is never less than
    /// the provider asks for.
    fn pause(&mut self, error: &ModelError, chance: u8) -> Duration {
        let own = self.pause;
        self.pause = (own * 2).min(LONGEST_PAUSE);
        let pause = match error {
            ModelError::RateLimited {
                retry_after: Some(asked),
                ..
            } => (*asked).clamp(own, 2 * LONGEST_PAUSE),
            _ => own,
        };
        pause + pause * u32::from(chance) / STRETCH_BY_BYTE
    }

    fn reason(&self, error: &ModelError, waited: Duration, wait: Option<Duration>) -> String {
        let so_far = match self.refusals {
            1 => String::new(),
            times => format!("; refused {times} times in {}", span(waited)),
        };
        match wait {
            Some(wait) => format!("{error}{so_far}; next try in {}", span(wait)),
            None => format!("{error}{so_far}"),
        }
    }
}

pub(crate) const fn kind(error: &ModelError) -> ProblemKind {
    match error {
        ModelError::Overloaded => ProblemKind::ModelOverloaded,
        ModelError::RateLimited { .. } => ProblemKind::ModelRateLimited,
        _ => ProblemKind::ModelRequestFailed,
    }
}

/// A time span in the unit a reader thinks in.
fn span(time: Duration) -> String {
    match time.as_secs() {
        seconds if seconds < 120 => format!("{seconds} s"),
        seconds => format!("{} min", seconds / 60),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const PATIENCE: Duration = Duration::from_secs(30 * 60);

    fn limit(retry_after: Option<u64>) -> ModelError {
        ModelError::RateLimited {
            retry_after: retry_after.map(Duration::from_secs),
            code: "429".into(),
            message: "Too many tokens per minute.".into(),
        }
    }

    fn broken() -> ModelError {
        ModelError::Failed("the connection broke".into())
    }

    /// Lets a request fail again and again, each time right after its pause, with the errors in turn. Returns what
    /// followed from each failure with the moment it came at.
    fn run(errors: &[ModelError], patience: Duration) -> Vec<(Duration, Next)> {
        let began = Instant::now();
        let mut retries = Retries::new(patience);
        let mut at = Duration::ZERO;
        let mut all = Vec::new();
        for error in errors.iter().cycle() {
            let next = retries.after(error, false, began + at, 0);
            let wait = next.wait;
            all.push((at, next));
            match wait {
                Some(wait) => at += wait,
                None => break,
            }
        }
        all
    }

    fn pauses(all: &[(Duration, Next)]) -> Vec<u64> {
        let waits = all.iter().filter_map(|(_, next)| next.wait);
        waits.map(|wait| wait.as_secs()).collect()
    }

    fn minutes_told(all: &[(Duration, Next)]) -> Vec<u64> {
        let told = all.iter().filter(|(_, next)| next.is_told);
        told.map(|(at, _)| at.as_secs() / 60).collect()
    }

    #[test]
    fn a_busy_provider_is_asked_for_as_long_as_the_patience_lasts() {
        for error in [limit(None), ModelError::Overloaded] {
            let all = run(&[error], PATIENCE);
            let (last, gave_up) = all.last().expect("a last try");
            assert!(all.len() > 30, "{}", all.len());
            assert!(*last >= PATIENCE && *last < PATIENCE + LONGEST_PAUSE);
            assert_eq!(gave_up.wait, None);
            assert!(gave_up.is_told);
            assert_eq!(pauses(&all)[..7], [2, 4, 8, 16, 32, 60, 60]);
        }
    }

    #[test]
    fn the_patience_begins_when_the_provider_is_busy_first() {
        let began = Instant::now();
        let mut retries = Retries::new(PATIENCE);
        // an answer that was written for longer than the patience lasts, and then broke off
        let late = began + 2 * PATIENCE;
        assert!(retries.after(&broken(), true, late, 0).wait.is_some());
        let busy = ModelError::Overloaded;
        assert!(retries.after(&busy, true, late, 0).wait.is_some());
        let within = late + PATIENCE - Duration::from_secs(1);
        assert!(retries.after(&busy, false, within, 0).wait.is_some());
        let gave_up = retries.after(&busy, false, late + PATIENCE, 0);
        assert_eq!(gave_up.wait, None);
        assert_eq!(
            gave_up.reason,
            "the model is overloaded; refused 3 times in 30 min"
        );
    }

    #[test]
    fn other_failures_end_after_some_tries() {
        let all = run(&[broken()], PATIENCE);
        assert_eq!(all.len(), 8);
        // each has a reason of its own, so each is told
        assert!(all.iter().all(|(_, next)| next.is_told));
        let all = run(&[ModelError::Invalid("no such thing".into())], PATIENCE);
        let reason = "the model refused the request: no such thing".to_owned();
        let gave_up = Next {
            wait: None,
            reason,
            is_told: true,
        };
        assert_eq!(all, [(Duration::ZERO, gave_up)]);
    }

    #[test]
    fn a_busy_provider_does_not_use_up_the_tries_of_other_failures() {
        let began = Instant::now();
        let mut retries = Retries::new(PATIENCE);
        let mut goes_on = |error: &ModelError| retries.after(error, false, began, 0).wait.is_some();
        for _ in 0..20 {
            assert!(goes_on(&limit(None)));
        }
        for _ in 0..7 {
            assert!(goes_on(&broken()));
        }
        assert!(!goes_on(&broken()));
    }

    #[test]
    fn readers_hear_of_a_wait_at_first_then_now_and_then_and_at_its_end() {
        let all = run(&[limit(None)], PATIENCE);
        assert_eq!(minutes_told(&all), [0, 5, 10, 15, 20, 25, 30]);
        let told = all.iter().filter(|(_, next)| next.is_told);
        let texts: Vec<&str> = told.map(|(_, next)| next.reason.as_str()).collect();
        assert_eq!(
            texts[0],
            "the model's rate limit is reached: Too many tokens per minute. (429); next try in 2 s"
        );
        assert_eq!(
            texts[1],
            "the model's rate limit is reached: Too many tokens per minute. (429); refused 10 times in 5 min; next \
             try in 60 s"
        );
        assert_eq!(
            texts[6],
            "the model's rate limit is reached: Too many tokens per minute. (429); refused 35 times in 30 min"
        );
    }

    #[test]
    fn a_provider_that_is_busy_in_two_ways_is_told_of_no_more_often_for_each() {
        let all = run(&[limit(None), ModelError::Overloaded], PATIENCE);
        assert!(all.len() > 30, "{}", all.len());
        // the first of each, then each every five minutes or later, and the end
        assert_eq!(
            minutes_told(&all),
            [0, 0, 5, 6, 11, 12, 17, 18, 23, 24, 29, 30]
        );
    }

    #[test]
    fn readers_hear_at_once_of_text_that_does_not_count() {
        let began = Instant::now();
        let mut retries = Retries::new(PATIENCE);
        let mut is_told = |error: &ModelError, wrote| retries.after(error, wrote, began, 0).is_told;
        assert!(is_told(&limit(None), false));
        assert!(!is_told(&limit(None), false));
        assert!(is_told(&ModelError::Overloaded, false));
        assert!(!is_told(&ModelError::Overloaded, false));
        assert!(!is_told(&limit(None), false));
        assert!(is_told(&ModelError::Overloaded, true));
        assert!(is_told(&broken(), false));
    }

    #[test]
    fn the_wait_a_provider_asks_for_counts_within_bounds() {
        let asked = |seconds| pauses(&run(&[limit(Some(seconds))], Duration::from_secs(600)));
        // less than the own pause: the own one, which grows
        assert_eq!(asked(1)[..6], [2, 4, 8, 16, 32, 60]);
        assert_eq!(asked(33)[..7], [33, 33, 33, 33, 33, 60, 60]);
        assert_eq!(asked(3600)[..2], [120, 120]);
    }

    #[test]
    fn chance_makes_a_pause_longer_by_a_quarter_at_most() {
        let wait = |error: &ModelError, chance| {
            let next = Retries::new(PATIENCE).after(error, false, Instant::now(), chance);
            next.wait.expect("another try")
        };
        assert_eq!(wait(&limit(None), 0), Duration::from_secs(2));
        assert_eq!(wait(&limit(None), 128), Duration::from_millis(2250));
        let longest = wait(&broken(), u8::MAX);
        assert!(longest > Duration::from_millis(2490) && longest < Duration::from_millis(2500));
        // never less than the provider asks for
        assert_eq!(wait(&limit(Some(40)), 0), Duration::from_secs(40));
        assert_eq!(wait(&limit(Some(40)), 128), Duration::from_secs(45));
    }
}
