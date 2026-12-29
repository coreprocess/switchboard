//! When a request to a model is sent again, and when the agent's readers hear of it.

use std::time::{Duration, Instant};

use switchboard_core::{event::ProblemKind, model::ModelError};

/// How often a request is sent in all when it fails for a reason that may pass, other than a busy provider.
const ATTEMPTS: u32 = 8;
const FIRST_PAUSE: Duration = Duration::from_secs(2);
const LONGEST_PAUSE: Duration = Duration::from_secs(60);
/// How often the readers are told that a request still waits for a busy provider.
const TELL_EVERY: Duration = Duration::from_secs(5 * 60);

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
    began: Instant,
    /// The failures that count against `ATTEMPTS`.
    failures: u32,
    /// The times the provider was busy.
    refusals: u32,
    pause: Duration,
    told: Option<(ProblemKind, Instant)>,
}

impl Retries {
    pub fn new(patience: Duration, now: Instant) -> Self {
        Self {
            patience,
            began: now,
            failures: 0,
            refusals: 0,
            pause: FIRST_PAUSE,
            told: None,
        }
    }

    /// Decides about a request that failed at `now`. `wrote` says that text of an answer had arrived: followers saw
    /// it and have to hear that it does not count.
    pub fn after(&mut self, error: &ModelError, wrote: bool, now: Instant) -> Next {
        let waited = now.saturating_duration_since(self.began);
        let goes_on = if error.is_busy() {
            // A limit lasts as long as others use the deployment, which no number of tries says anything about.
            self.refusals += 1;
            waited < self.patience
        } else {
            self.failures += 1;
            error.is_transient() && self.failures < ATTEMPTS
        };
        let wait = goes_on.then(|| self.pause(error));
        let reason = self.reason(error, waited, wait);
        let kind = kind(error);
        let is_news = self.told.is_none_or(|(told, at)| {
            told != kind || now.saturating_duration_since(at) >= TELL_EVERY
        });
        let is_told = wait.is_none() || wrote || !error.is_busy() || is_news;
        if is_told {
            self.told = Some((kind, now));
        }
        Next {
            wait,
            reason,
            is_told,
        }
    }

    /// The next pause. It grows with every try, also when the provider asks for less: a limit per minute is reached
    /// again at once by a crew that asks every other second.
    fn pause(&mut self, error: &ModelError) -> Duration {
        let own = self.pause;
        self.pause = (own * 2).min(LONGEST_PAUSE);
        match error {
            ModelError::RateLimited {
                retry_after: Some(asked),
                ..
            } => (*asked).clamp(own, 2 * LONGEST_PAUSE),
            _ => own,
        }
    }

    fn reason(&self, error: &ModelError, waited: Duration, wait: Option<Duration>) -> String {
        if !error.is_busy() {
            return error.to_string();
        }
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

    /// Lets the request fail the same way again and again, each time right after its pause, and returns what
    /// followed from each failure with the moment it came at.
    fn run(error: &ModelError, patience: Duration) -> Vec<(Duration, Next)> {
        let began = Instant::now();
        let mut retries = Retries::new(patience, began);
        let mut at = Duration::ZERO;
        let mut all = Vec::new();
        loop {
            let next = retries.after(error, false, began + at);
            let wait = next.wait;
            all.push((at, next));
            match wait {
                Some(wait) => at += wait,
                None => return all,
            }
        }
    }

    #[test]
    fn a_busy_provider_is_asked_for_as_long_as_the_patience_lasts() {
        for error in [limit(None), ModelError::Overloaded] {
            let all = run(&error, PATIENCE);
            let (last, gave_up) = all.last().expect("a last try");
            assert!(all.len() > 30, "{}", all.len());
            assert!(*last >= PATIENCE && *last < PATIENCE + LONGEST_PAUSE);
            assert_eq!(gave_up.wait, None);
            assert!(gave_up.is_told);
            let pauses: Vec<u64> = all
                .iter()
                .filter_map(|(_, next)| Some(next.wait?.as_secs()))
                .collect();
            assert_eq!(pauses[..7], [2, 4, 8, 16, 32, 60, 60]);
        }
    }

    #[test]
    fn other_failures_end_after_some_tries() {
        let all = run(&ModelError::Failed("the connection broke".into()), PATIENCE);
        assert_eq!(all.len(), 8);
        // each has a reason of its own, so each is told
        assert!(all.iter().all(|(_, next)| next.is_told));
        let all = run(&ModelError::Invalid("no such thing".into()), PATIENCE);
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
        let mut retries = Retries::new(PATIENCE, began);
        for _ in 0..20 {
            assert!(retries.after(&limit(None), false, began).wait.is_some());
        }
        let broken = ModelError::Failed("the connection broke".into());
        for _ in 0..7 {
            assert!(retries.after(&broken, false, began).wait.is_some());
        }
        assert_eq!(retries.after(&broken, false, began).wait, None);
    }

    #[test]
    fn readers_hear_of_a_wait_at_first_then_now_and_then_and_at_its_end() {
        let all = run(&limit(None), PATIENCE);
        let told: Vec<&(Duration, Next)> = all.iter().filter(|(_, next)| next.is_told).collect();
        let minutes: Vec<u64> = told.iter().map(|(at, _)| at.as_secs() / 60).collect();
        assert_eq!(minutes, [0, 5, 10, 15, 20, 25, 30]);
        let texts: Vec<&str> = told.iter().map(|(_, next)| next.reason.as_str()).collect();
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
    fn readers_hear_at_once_of_another_problem_and_of_text_that_does_not_count() {
        let began = Instant::now();
        let mut retries = Retries::new(PATIENCE, began);
        let mut is_told = |error: &ModelError, wrote| retries.after(error, wrote, began).is_told;
        assert!(is_told(&limit(None), false));
        assert!(!is_told(&limit(None), false));
        assert!(is_told(&ModelError::Overloaded, false));
        assert!(!is_told(&ModelError::Overloaded, false));
        assert!(is_told(&ModelError::Overloaded, true));
        assert!(is_told(&limit(None), false));
    }

    #[test]
    fn the_wait_a_provider_asks_for_counts_within_bounds() {
        let pauses = |asked: u64| -> Vec<u64> {
            let all = run(&limit(Some(asked)), Duration::from_secs(600));
            all.iter()
                .filter_map(|(_, next)| Some(next.wait?.as_secs()))
                .collect()
        };
        // less than the own pause: the own one, which grows
        assert_eq!(pauses(1)[..6], [2, 4, 8, 16, 32, 60]);
        assert_eq!(pauses(33)[..7], [33, 33, 33, 33, 33, 60, 60]);
        assert_eq!(pauses(3600)[..2], [120, 120]);
    }
}
