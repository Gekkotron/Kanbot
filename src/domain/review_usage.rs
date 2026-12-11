//! Tokens spent by one claude call of the review runner (docs/BEHAVIOR.md, A.2.4): what the
//! runner logs and posts to `POST /api/tasks/{id}/review-usage`. Pure, no I/O.

use serde::{Deserialize, Serialize};

use super::Invalid;

/// What a call was for: a review, a fix round, or a fix round that only merged the base
/// branch to clear conflicts.
pub const KINDS: [&str; 3] = ["review", "fix", "merge"];

/// The token counts, cost and turns claude reported for one call.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Tokens {
    pub input: i64,
    pub output: i64,
    pub cache_read: i64,
    pub cache_creation: i64,
    pub cost_usd: Option<f64>,
    pub num_turns: Option<i64>,
    /// The model that did most of the work (highest cost), when claude named one.
    pub model: Option<String>,
}

/// One call as the board stores it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ReviewCall {
    pub kind: String,
    pub round: i64,
    #[serde(default)]
    pub model: Option<String>,
    pub input_tokens: i64,
    pub output_tokens: i64,
    #[serde(default)]
    pub cache_read_tokens: i64,
    #[serde(default)]
    pub cache_creation_tokens: i64,
    #[serde(default)]
    pub cost_usd: Option<f64>,
    #[serde(default)]
    pub num_turns: Option<i64>,
}

impl ReviewCall {
    /// The call `kind` number `round`; the model claude named, else `fallback` (the
    /// configured review model).
    pub fn new(kind: &str, round: u32, t: Tokens, fallback: Option<&str>) -> Self {
        ReviewCall {
            kind: kind.to_string(),
            round: i64::from(round),
            model: t.model.or_else(|| fallback.map(String::from)),
            input_tokens: t.input,
            output_tokens: t.output,
            cache_read_tokens: t.cache_read,
            cache_creation_tokens: t.cache_creation,
            cost_usd: t.cost_usd,
            num_turns: t.num_turns,
        }
    }

    /// Refuses an unknown kind, a round below 1 and negative counts or cost.
    pub fn validate(&self) -> Result<(), Invalid> {
        if !KINDS.contains(&self.kind.as_str()) {
            return Err(Invalid::new(format!(
                "kind must be one of review, fix, merge, got {:?}",
                self.kind
            )));
        }
        if self.round < 1 {
            return Err(Invalid::new("round must be 1 or more"));
        }
        let counts = [
            self.input_tokens,
            self.output_tokens,
            self.cache_read_tokens,
            self.cache_creation_tokens,
            self.num_turns.unwrap_or(0),
        ];
        if counts.iter().any(|n| *n < 0) || self.cost_usd.is_some_and(|c| !c.is_finite() || c < 0.0)
        {
            return Err(Invalid::new("token counts and cost must not be negative"));
        }
        Ok(())
    }

    /// The `review.log` line: `usage: review 1, model m, tokens in 24 out 3120 cache read
    /// 211876 write 18342, cost $0.4124, 7 turns`.
    pub fn log_line(&self) -> String {
        let model = self.model.as_deref().unwrap_or("default");
        let cost = self
            .cost_usd
            .map_or_else(|| "unknown".to_string(), |c| format!("${c:.4}"));
        let turns = self
            .num_turns
            .map(|n| format!(", {n} turns"))
            .unwrap_or_default();
        format!(
            "usage: {} {}, model {model}, tokens in {} out {} cache read {} write {}, cost {cost}{turns}",
            self.kind,
            self.round,
            self.input_tokens,
            self.output_tokens,
            self.cache_read_tokens,
            self.cache_creation_tokens,
        )
    }
}

#[cfg(test)]
#[path = "review_usage_tests.rs"]
mod tests;
