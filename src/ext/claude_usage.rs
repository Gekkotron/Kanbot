//! The token usage in `claude -p --output-format json`'s answer (docs/BEHAVIOR.md, A.2.4):
//! `usage` (input, output, cache read and cache creation tokens), `total_cost_usd`,
//! `num_turns` and `modelUsage` (per model, with its `costUSD`).

use serde_json::Value;

use crate::domain::review_usage::Tokens;

fn count(v: &Value, key: &str) -> Option<i64> {
    v.get(key).and_then(Value::as_i64).filter(|n| *n >= 0)
}

/// The model with the highest `costUSD` in `modelUsage`: the one that did the work, not the
/// small model claude uses on the side.
fn main_model(v: &Value) -> Option<String> {
    v.get("modelUsage")?
        .as_object()?
        .iter()
        .map(|(name, m)| {
            let cost = m.get("costUSD").and_then(Value::as_f64).unwrap_or(0.0);
            (cost, name)
        })
        .max_by(|a, b| a.0.total_cmp(&b.0))
        .map(|(_, name)| name.clone())
}

/// The usage of one answer. `None` when it has no `usage` object or that object lacks the
/// input or output count: such a call records nothing. Cache counts default to 0; cost,
/// turns and model are optional.
pub fn parse(v: &Value) -> Option<Tokens> {
    let u = v.get("usage")?;
    Some(Tokens {
        input: count(u, "input_tokens")?,
        output: count(u, "output_tokens")?,
        cache_read: count(u, "cache_read_input_tokens").unwrap_or(0),
        cache_creation: count(u, "cache_creation_input_tokens").unwrap_or(0),
        cost_usd: v
            .get("total_cost_usd")
            .and_then(Value::as_f64)
            .filter(|c| *c >= 0.0),
        num_turns: count(v, "num_turns"),
        model: main_model(v),
    })
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    const RECORDED: &str = include_str!("testdata/claude-review-result.json");

    #[test]
    fn a_recorded_answer_gives_its_tokens_cost_turns_and_main_model() {
        let v: Value = serde_json::from_str(RECORDED).unwrap();
        assert_eq!(
            parse(&v),
            Some(Tokens {
                input: 24,
                output: 3120,
                cache_read: 211_876,
                cache_creation: 18_342,
                cost_usd: Some(0.4123575),
                num_turns: Some(7),
                model: Some("claude-sonnet-4-5-20250929".into()),
            })
        );
    }

    #[test]
    fn an_answer_without_usage_gives_nothing() {
        // What the runner keeps when claude printed no JSON.
        assert_eq!(
            parse(&json!({"is_error": true, "result": "no output"})),
            None
        );
        assert_eq!(parse(&json!({"usage": null})), None);
        assert_eq!(parse(&json!({"usage": {"input_tokens": 3}})), None);
        assert_eq!(
            parse(&json!({"usage": {"input_tokens": "3", "output_tokens": 4}})),
            None
        );
    }

    #[test]
    fn optional_fields_may_be_missing() {
        let t = parse(&json!({"usage": {"input_tokens": 3, "output_tokens": 4}})).unwrap();
        assert_eq!(
            t,
            Tokens {
                input: 3,
                output: 4,
                ..Tokens::default()
            }
        );
    }
}
