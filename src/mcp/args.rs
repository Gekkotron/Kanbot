//! Tool definitions and strict arguments (docs/BEHAVIOR.md, B.3.2).
//!
//! The 16 tool definitions (names, descriptions and input schemas, with
//! `additionalProperties: false`) are carried over verbatim from the listing existing
//! clients know, in `tools.json`. The argument checks are derived from those schemas, so
//! the schema and the validation cannot drift apart.

use std::sync::{Arc, OnceLock};

use serde_json::{Map, Value};

/// The 16 tool definitions, as clients list them.
const TOOLS_JSON: &str = include_str!("tools.json");

/// Wrong names agents actually used, and the parameter they meant (first one a tool has).
const HINTS: &[(&str, &[&str])] = &[
    ("project", &["project_id"]),
    ("column", &["to_status", "status"]),
    ("status", &["to_status"]),
    ("body", &["description", "text"]),
    ("content", &["text", "description"]),
    ("message", &["text", "comment"]),
    ("comment", &["text"]),
    ("id", &["task_id"]),
    ("task", &["task_id"]),
    ("type", &["link_type"]),
    ("blockers", &["blocker_ids"]),
    ("limit", &["history_limit"]),
];

/// The JSON type a parameter takes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Str,
    Int,
    Bool,
    Strings,
}

impl Kind {
    fn article(self) -> &'static str {
        match self {
            Kind::Str => "a string",
            Kind::Int => "an integer",
            Kind::Bool => "a boolean",
            Kind::Strings => "a list of strings",
        }
    }

    fn accepts(self, v: &Value) -> bool {
        match self {
            Kind::Str => v.is_string(),
            Kind::Int => v.is_i64() || v.is_u64(),
            Kind::Bool => v.is_boolean(),
            Kind::Strings => v
                .as_array()
                .is_some_and(|items| items.iter().all(Value::is_string)),
        }
    }
}

/// One argument of a tool.
#[derive(Debug, Clone)]
pub struct Param {
    pub name: String,
    pub kind: Kind,
    pub nullable: bool,
    pub required: bool,
    pub default: Option<Value>,
}

/// One tool: what `tools/list` shows, plus what validation needs.
#[derive(Debug, Clone)]
pub struct ToolDef {
    pub name: String,
    pub description: String,
    pub input_schema: Arc<Map<String, Value>>,
    pub output_schema: Arc<Map<String, Value>>,
    pub params: Vec<Param>,
}

/// Every tool, in listing order.
pub fn definitions() -> &'static [ToolDef] {
    static DEFS: OnceLock<Vec<ToolDef>> = OnceLock::new();
    DEFS.get_or_init(|| {
        let raw: Vec<Value> = serde_json::from_str(TOOLS_JSON).expect("tools.json is valid");
        raw.iter().map(parse_def).collect()
    })
}

/// The tool called `name`.
pub fn find(name: &str) -> Option<&'static ToolDef> {
    definitions().iter().find(|d| d.name == name)
}

fn object(v: &Value) -> Arc<Map<String, Value>> {
    Arc::new(v.as_object().cloned().expect("schema is an object"))
}

fn parse_def(raw: &Value) -> ToolDef {
    let schema = &raw["inputSchema"];
    let required: Vec<&str> = schema["required"]
        .as_array()
        .map(|r| r.iter().filter_map(Value::as_str).collect())
        .unwrap_or_default();
    let params = schema["properties"]
        .as_object()
        .map(|props| {
            props
                .iter()
                .map(|(name, p)| parse_param(name, p, required.contains(&name.as_str())))
                .collect()
        })
        .unwrap_or_default();
    ToolDef {
        name: raw["name"].as_str().expect("tool name").to_string(),
        description: raw["description"].as_str().unwrap_or_default().to_string(),
        input_schema: object(schema),
        output_schema: object(&raw["outputSchema"]),
        params,
    }
}

fn parse_param(name: &str, schema: &Value, required: bool) -> Param {
    let mut types: Vec<&str> = match schema["anyOf"].as_array() {
        Some(any) => any.iter().filter_map(|a| a["type"].as_str()).collect(),
        None => schema["type"].as_str().into_iter().collect(),
    };
    let nullable = types.contains(&"null");
    types.retain(|t| *t != "null");
    let kind = match types.first().copied() {
        Some("integer") => Kind::Int,
        Some("boolean") => Kind::Bool,
        Some("array") => Kind::Strings,
        _ => Kind::Str,
    };
    Param {
        name: name.to_string(),
        kind,
        nullable,
        required,
        default: schema.get("default").cloned(),
    }
}

/// Arguments that passed the checks: unknown names refused, required ones present, types
/// right, defaults filled in.
#[derive(Debug)]
pub struct Args(Map<String, Value>);

impl Args {
    /// A string argument, `None` when absent or null.
    pub fn opt_str(&self, name: &str) -> Option<String> {
        self.0.get(name)?.as_str().map(String::from)
    }

    /// A string argument that has a default or is required.
    pub fn str(&self, name: &str) -> String {
        self.opt_str(name).unwrap_or_default()
    }

    pub fn opt_int(&self, name: &str) -> Option<i64> {
        self.0.get(name)?.as_i64()
    }

    pub fn int(&self, name: &str) -> i64 {
        self.opt_int(name).unwrap_or_default()
    }

    pub fn bool(&self, name: &str) -> bool {
        self.0.get(name).and_then(Value::as_bool).unwrap_or(false)
    }

    pub fn strings(&self, name: &str) -> Vec<String> {
        self.0
            .get(name)
            .and_then(Value::as_array)
            .map(|a| {
                a.iter()
                    .filter_map(|v| v.as_str().map(String::from))
                    .collect()
            })
            .unwrap_or_default()
    }
}

/// Check `raw` against the tool's schema. Unknown names are refused with a suggestion, so a
/// misspelt `project` or `body` is an error instead of a silently dropped value.
pub fn validate(def: &ToolDef, raw: Option<Map<String, Value>>) -> Result<Args, String> {
    let mut given = raw.unwrap_or_default();
    let allowed: Vec<&str> = {
        let mut names: Vec<&str> = def.params.iter().map(|p| p.name.as_str()).collect();
        names.sort_unstable();
        names
    };
    let unknown: Vec<String> = given
        .keys()
        .filter(|k| !allowed.contains(&k.as_str()))
        .map(|k| match suggestion(k, &allowed) {
            Some(guess) => format!("'{k}' (did you mean '{guess}'?)"),
            None => format!("'{k}'"),
        })
        .collect();
    if !unknown.is_empty() {
        return Err(format!(
            "unknown argument {}; {} accepts: {}",
            unknown.join(", "),
            def.name,
            allowed.join(", ")
        ));
    }
    for p in &def.params {
        match given.get(&p.name) {
            None if p.required => {
                return Err(format!("missing required argument '{}'", p.name));
            }
            None => {
                if let Some(d) = &p.default {
                    given.insert(p.name.clone(), d.clone());
                }
            }
            Some(Value::Null) if p.nullable => {}
            Some(v) if p.kind.accepts(v) => {}
            Some(_) => {
                return Err(format!(
                    "argument '{}' must be {}{}",
                    p.name,
                    p.kind.article(),
                    if p.nullable { " or null" } else { "" }
                ));
            }
        }
    }
    Ok(Args(given))
}

/// The parameter an agent most likely meant by `wrong`: the hint map first, else the
/// closest name by similarity.
pub fn suggestion<'a>(wrong: &str, allowed: &[&'a str]) -> Option<&'a str> {
    let hinted = HINTS
        .iter()
        .find(|(k, _)| *k == wrong)
        .and_then(|(_, to)| to.iter().find_map(|h| allowed.iter().find(|a| *a == h)));
    hinted.copied().or_else(|| close_match(wrong, allowed))
}

/// The best candidate with a similarity ratio of at least 0.6, the way Python's
/// `difflib.get_close_matches(word, candidates, n=1)` picks it (ties go to the larger name).
fn close_match<'a>(word: &str, candidates: &[&'a str]) -> Option<&'a str> {
    let b: Vec<char> = word.chars().collect();
    candidates
        .iter()
        .filter_map(|c| {
            let a: Vec<char> = c.chars().collect();
            let score = ratio(&a, &b);
            (score >= 0.6).then_some((score, *c))
        })
        .max_by(|x, y| x.0.total_cmp(&y.0).then_with(|| x.1.cmp(y.1)))
        .map(|(_, c)| c)
}

/// `2 * M / T`: M characters in matching blocks, T the total length of both.
fn ratio(a: &[char], b: &[char]) -> f64 {
    let total = a.len() + b.len();
    if total == 0 {
        return 1.0;
    }
    2.0 * matched(a, b) as f64 / total as f64
}

/// Characters in the longest common block plus those of the blocks either side of it.
fn matched(a: &[char], b: &[char]) -> usize {
    let (mut best, mut at_a, mut at_b) = (0, 0, 0);
    for i in 0..a.len() {
        for j in 0..b.len() {
            let mut k = 0;
            while i + k < a.len() && j + k < b.len() && a[i + k] == b[j + k] {
                k += 1;
            }
            if k > best {
                (best, at_a, at_b) = (k, i, j);
            }
        }
    }
    if best == 0 {
        return 0;
    }
    best + matched(&a[..at_a], &b[..at_b]) + matched(&a[at_a + best..], &b[at_b + best..])
}

#[cfg(test)]
#[path = "args_tests.rs"]
mod tests;
