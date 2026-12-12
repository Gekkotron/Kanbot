//! Which model a worker runs on (docs/BEHAVIOR.md, A.1.1 and A.1.8): picked by the
//! dispatcher from the card's size, so that small cards do not spend a large model's tokens.
//! `None` means no `--model`: the provider's own default.

use crate::domain::provider::Provider;

/// The model of a worker on `provider`: the setting's model wins; Claude then follows the
/// size table (`by_size`), the other CLIs use their own default.
pub fn worker_model(
    provider: Provider,
    setting: Option<&str>,
    by_size: Option<&str>,
) -> Option<String> {
    setting
        .or(if provider == Provider::Claude {
            by_size
        } else {
            None
        })
        .map(str::to_string)
}

/// The sizes a card can have (docs/BEHAVIOR.md, B: SIZES).
const SIZES: [&str; 4] = ["S", "M", "L", "XL"];

/// The model per size when `KANBAN_WORKER_MODELS` does not say otherwise.
const DEFAULT_TABLE: [(&str, &str); 4] = [
    ("S", "haiku"),
    ("M", "sonnet"),
    ("L", "opus"),
    ("XL", "opus"),
];

/// The size → model table and the model of a card not sized yet.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct WorkerModels {
    /// One entry per size; `None` leaves that size to the provider.
    by_size: Vec<(String, Option<String>)>,
    /// `KANBAN_WORKER_MODEL`: the model of an unsized card.
    unsized_model: Option<String>,
}

impl WorkerModels {
    /// Every worker on the provider's default model.
    pub fn none() -> Self {
        Self::default()
    }

    /// The default table with the entries of `KANBAN_WORKER_MODELS` (`models`) over it, and
    /// `KANBAN_WORKER_MODEL` (`unsized_model`) for cards not sized yet. `off` empties the
    /// table. Junk entries are ignored with a warning.
    pub fn from_env(models: Option<&str>, unsized_model: Option<&str>) -> Self {
        let mut by_size: Vec<(String, Option<String>)> = DEFAULT_TABLE
            .iter()
            .map(|(s, m)| (s.to_string(), Some(m.to_string())))
            .collect();
        match models.map(str::trim) {
            Some(raw) if raw.eq_ignore_ascii_case("off") => by_size.clear(),
            Some(raw) => {
                let (table, bad) = parse_table(raw);
                if !bad.is_empty() {
                    tracing::warn!("KANBAN_WORKER_MODELS: ignored {}", bad.join(", "));
                }
                for (size, model) in table {
                    if let Some(entry) = by_size.iter_mut().find(|(s, _)| *s == size) {
                        entry.1 = model;
                    }
                }
            }
            None => {}
        }
        let unsized_model = unsized_model.map(str::trim).filter(|m| !m.is_empty());
        let unsized_model = match unsized_model {
            Some(m) if valid_model(m) => Some(m.to_string()),
            Some(m) => {
                tracing::warn!("KANBAN_WORKER_MODEL: ignored {m}");
                None
            }
            None => None,
        };
        WorkerModels {
            by_size,
            unsized_model,
        }
    }

    /// The model for a card of `size`: blank is a card not sized yet.
    pub fn for_size(&self, size: &str) -> Option<&str> {
        let size = size.trim().to_ascii_uppercase();
        if size.is_empty() {
            return self.unsized_model.as_deref();
        }
        self.by_size
            .iter()
            .find(|(s, _)| *s == size)
            .and_then(|(_, m)| m.as_deref())
    }
}

/// `S=haiku,M=sonnet,...`: the entries that parse (size uppercased, an empty model is
/// `None`), and the ones that do not, as written.
pub fn parse_table(raw: &str) -> (Vec<(String, Option<String>)>, Vec<String>) {
    let (mut table, mut bad) = (Vec::new(), Vec::new());
    for entry in raw.split(',').map(str::trim).filter(|e| !e.is_empty()) {
        let Some((size, model)) = entry.split_once('=') else {
            bad.push(entry.to_string());
            continue;
        };
        let size = size.trim().to_ascii_uppercase();
        let model = model.trim();
        if !SIZES.contains(&size.as_str()) || (!model.is_empty() && !valid_model(model)) {
            bad.push(entry.to_string());
            continue;
        }
        table.push((size, Some(model.to_string()).filter(|m| !m.is_empty())));
    }
    (table, bad)
}

/// A model id that can go after `--model`: no whitespace, and not an option itself.
fn valid_model(model: &str) -> bool {
    !model.is_empty() && !model.starts_with('-') && !model.chars().any(char::is_whitespace)
}

#[cfg(test)]
#[path = "model_tests.rs"]
mod tests;
