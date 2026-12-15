//! Which `--model` value super.engineering accepts (docs/BEHAVIOR.md, A.1.1): `se` checks it
//! against the provider's catalog (`se chat providers --json`), which lists full ids such as
//! `claude-opus-5-5`, so an alias like `opus` must be mapped to one first.

use serde_json::Value;

/// The catalog id to launch `model` on:
/// - an id the catalog lists is used as is;
/// - an alias (`haiku`, `sonnet`, `opus`) is the newest `claude-<alias>-<version>` id, read
///   from the version numbers, never a bracketed variant such as `[1m]`;
/// - anything else is `None`: no `--model`, the provider's default.
///
/// An empty catalog (it could not be read) passes `model` through, as before the check.
pub fn resolve(model: &str, catalog: &[String]) -> Option<String> {
    let model = model.trim();
    if catalog.is_empty() {
        return Some(model.to_string());
    }
    if catalog.iter().any(|id| id == model) {
        return Some(model.to_string());
    }
    let prefix = format!("claude-{}-", model.to_ascii_lowercase());
    catalog
        .iter()
        .filter_map(|id| Some((version(id.strip_prefix(&prefix)?)?, id)))
        .max()
        .map(|(_, id)| id.clone())
}

/// A model id that can go after `--model`: no whitespace or control character, and not an
/// option itself.
pub fn valid_model(model: &str) -> bool {
    !model.is_empty()
        && !model.starts_with('-')
        && !model.chars().any(|c| c.is_whitespace() || c.is_control())
}

/// `5-5` -> `[5, 5]`; `None` for anything but dash-separated numbers.
fn version(rest: &str) -> Option<Vec<u32>> {
    rest.split('-').map(|n| n.parse().ok()).collect()
}

/// The model ids of `provider` in a `se chat providers --json` answer.
pub fn provider_models(answer: &Value, provider: &str) -> Vec<String> {
    let providers = answer.get("providers").and_then(Value::as_array);
    let models = providers
        .into_iter()
        .flatten()
        .find(|p| p.get("provider_key").and_then(Value::as_str) == Some(provider))
        .and_then(|p| p.get("models"))
        .and_then(Value::as_array);
    models
        .into_iter()
        .flatten()
        .filter_map(|m| m.get("id").and_then(Value::as_str))
        .filter(|id| !id.is_empty())
        .map(String::from)
        .collect()
}

#[cfg(test)]
#[path = "model_id_tests.rs"]
mod tests;
