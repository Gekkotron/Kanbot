//! The "still failing" note of an uncapped retry of an ended run (docs/BEHAVIOR.md, A.2.8,
//! T-592): once per 6 h while a stay of at least 6 h keeps being retried.

use chrono::{DateTime, Utc};

use super::plan::last_review_comment;
use super::{AGAIN_NOTED_KEY, REVIEW_ACTOR};
use crate::domain::retry::{note_due, still_failing_comment};
use crate::domain::time::{format_iso, parse_iso};
use crate::domain::transient::{Class, error_line};
use crate::review::queue::ReviewService;
use crate::store::{command_ops, task_ops};

impl ReviewService {
    /// A recoverable stay that is 6 h old, with no note in the last 6 h, gets a
    /// `↻ still failing` comment before its next retry ([`AGAIN_NOTED_KEY`]). `tries` are the
    /// retries already run and `next_at` is when the next retry is due, both as in A.2.8: no
    /// note before the first retry has run. Never fails.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn note_still_failing(
        &self,
        id: &str,
        stay: &str,
        class: Class,
        tries: u32,
        reason: &str,
        next_at: DateTime<Utc>,
        now: DateTime<Utc>,
    ) {
        let Some(since) = parse_iso(stay).filter(|s| note_due(*s, now)) else {
            return;
        };
        if tries < 1 {
            return;
        }
        let noted = self.store.write(|tx| {
            let last = command_ops::last_fired(tx, AGAIN_NOTED_KEY, id, stay)?;
            if last
                .and_then(|t| parse_iso(&t))
                .is_some_and(|t| !note_due(t, now))
            {
                return Ok(false);
            }
            let text = last_review_comment(tx, id, stay)?;
            let line = error_line(text.as_deref().unwrap_or(reason));
            let comment = still_failing_comment(class, &line, tries, since, next_at);
            command_ops::record_firing_at(tx, AGAIN_NOTED_KEY, id, stay, &format_iso(now))?;
            task_ops::comment(tx, id, &comment, REVIEW_ACTOR)?;
            Ok(true)
        });
        match noted {
            Ok(true) => tracing::info!("review again: {id}: still failing, noted"),
            Ok(false) => {}
            Err(e) => tracing::warn!("review again: could not note {id}: {e}"),
        }
    }
}
