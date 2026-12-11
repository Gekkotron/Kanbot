//! What a review job learns from the board's review settings (docs/BEHAVIOR.md, A.2.11):
//! the reviewer, the fixer, the fallback, their models and the API keys, as environment
//! variables of `kanbot review`, and the reviewer a person chose for one run.

use serde_json::Value;

use crate::domain::provider::Provider;
use crate::domain::review_settings::ReviewSettings;
use crate::ext::cmd::CmdSpec;
use crate::store::command_ops::JobRow;
use crate::store::{Store, settings};

/// `spec` with the provider variables: `reviewer` (this run's choice) wins over the setting.
/// Models and keys are set only when the board stores them; otherwise the job inherits the
/// server's environment. The stored reviewer model belongs to the settings reviewer: a run
/// with another reviewer gets an empty `KANBAN_REVIEWER_MODEL`, which also hides the
/// server's, so that reviewer uses its own default.
pub(super) fn provider_env(
    spec: CmdSpec,
    chosen: ReviewSettings,
    reviewer: Option<Provider>,
) -> CmdSpec {
    let runs = reviewer.unwrap_or(chosen.reviewer);
    let mut spec = spec
        .env("KANBAN_REVIEWER", runs.as_str())
        .env("KANBAN_FIXER", chosen.fixer.as_str())
        .env("KANBAN_REVIEW_FALLBACK", chosen.fallback.as_str());
    if runs != chosen.reviewer {
        spec = spec.env("KANBAN_REVIEWER_MODEL", "");
    }
    let reviewer_model = (runs == chosen.reviewer).then_some(chosen.reviewer_model);
    let optional = [
        ("KANBAN_REVIEWER_MODEL", reviewer_model),
        ("KANBAN_FIXER_MODEL", Some(chosen.fixer_model)),
        ("GROQ_API_KEY", chosen.groq_key),
        ("NVIDIA_API_KEY", chosen.nvidia_key),
    ];
    for (name, value) in optional {
        if let Some(v) = value.filter(|v| !v.is_empty()) {
            spec = spec.env(name, v);
        }
    }
    spec
}

/// The board's review settings; the defaults when they cannot be read.
pub(super) fn stored_settings(store: &Store) -> ReviewSettings {
    store.read(settings::review_settings).unwrap_or_else(|e| {
        tracing::warn!("review: could not read the review settings: {e}");
        ReviewSettings::default()
    })
}

/// The reviewer chosen for a job's run, from its `ctx`; `None` follows the settings.
pub(crate) fn reviewer_of(job: &JobRow) -> Option<Provider> {
    let ctx: Value = serde_json::from_str(&job.ctx).ok()?;
    Provider::parse(ctx.get("reviewer")?.as_str()?)
}
