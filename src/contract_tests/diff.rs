//! Field-by-field comparison of a recorded Python-board answer with Kanbot's.
//!
//! Keys and JSON types must match everywhere; values must match too, except
//! - timestamps and dates the seed does not contain (they are "now" at recording time),
//!   where only the shape is checked, and
//! - paths on the [`Allow`] list, the documented intentional differences.

use std::collections::BTreeSet;

use regex::Regex;
use serde_json::Value;

/// An intentional difference: any mismatch at `path` (or below it) in `fixture`.
/// `[*]` in `path` stands for any array index.
#[derive(Debug, Clone, Copy)]
pub struct Allow {
    pub fixture: &'static str,
    /// `$` is the fixture file's root, e.g. `$.body.main`.
    pub path: &'static str,
    pub reason: &'static str,
}

/// What the comparison knows besides the two documents.
pub struct Ctx {
    iso: Regex,
    /// Timestamps written in the seed: a recorded one outside this set is volatile.
    seeded: BTreeSet<String>,
}

impl Ctx {
    pub fn new(seed_sql: &str) -> Self {
        let iso = Regex::new(r"^\d{4}-\d\d-\d\d(T\d\d:\d\d:\d\d(\.\d+)?(\+00:00|Z))?$").unwrap();
        let find = Regex::new(r"\d{4}-\d\d-\d\dT\d\d:\d\d:\d\d\+00:00").unwrap();
        let seeded = find
            .find_iter(seed_sql)
            .map(|m| m.as_str().to_string())
            .collect();
        Ctx { iso, seeded }
    }

    fn volatile(&self, s: &str) -> bool {
        self.iso.is_match(s) && !self.seeded.contains(s)
    }
}

fn kind(v: &Value) -> &'static str {
    match v {
        Value::Null => "null",
        Value::Bool(_) => "bool",
        Value::Number(_) => "number",
        Value::String(_) => "string",
        Value::Array(_) => "array",
        Value::Object(_) => "object",
    }
}

/// Every difference between `expected` (recorded) and `actual` (Kanbot), as one line each.
pub fn diff(ctx: &Ctx, expected: &Value, actual: &Value) -> Vec<String> {
    let mut out = Vec::new();
    walk(ctx, "$", expected, actual, &mut out);
    out
}

fn walk(ctx: &Ctx, path: &str, exp: &Value, act: &Value, out: &mut Vec<String>) {
    match (exp, act) {
        (Value::Object(e), Value::Object(a)) => {
            for (k, ev) in e {
                match a.get(k) {
                    Some(av) => walk(ctx, &format!("{path}.{k}"), ev, av, out),
                    None => out.push(format!("{path}.{k}: missing in Kanbot")),
                }
            }
            for k in a.keys().filter(|k| !e.contains_key(*k)) {
                out.push(format!("{path}.{k}: extra in Kanbot"));
            }
        }
        (Value::Array(e), Value::Array(a)) => {
            if e.len() != a.len() {
                out.push(format!(
                    "{path}: {} items expected, {} found",
                    e.len(),
                    a.len()
                ));
            }
            for (i, (ev, av)) in e.iter().zip(a).enumerate() {
                walk(ctx, &format!("{path}[{i}]"), ev, av, out);
            }
        }
        (Value::String(e), Value::String(a)) if ctx.volatile(e) => {
            if !ctx.iso.is_match(a) {
                out.push(format!("{path}: expected a timestamp, found {a:?}"));
            }
        }
        (Value::Number(e), Value::Number(a)) => {
            if e.as_f64() != a.as_f64() {
                out.push(format!("{path}: expected {e}, found {a}"));
            }
        }
        (e, a) if kind(e) != kind(a) => {
            out.push(format!("{path}: expected {}, found {}", kind(e), kind(a)));
        }
        (e, a) => {
            if e != a {
                out.push(format!("{path}: expected {e}, found {a}"));
            }
        }
    }
}

fn covers(allowed: &str, path: &str) -> bool {
    path == allowed
        || path
            .strip_prefix(allowed)
            .is_some_and(|rest| rest.starts_with('.') || rest.starts_with('['))
        || path
            .strip_suffix(": missing in Kanbot")
            .or_else(|| path.strip_suffix(": extra in Kanbot"))
            .is_some_and(|p| p == allowed)
}

/// Mismatches of `fixture` not covered by `allow`; marks the entries it used in `used`.
pub fn unexpected(
    fixture: &str,
    found: Vec<String>,
    allow: &[Allow],
    used: &mut BTreeSet<usize>,
) -> Vec<String> {
    let index = Regex::new(r"\[\d+\]").unwrap();
    found
        .into_iter()
        .filter(|line| {
            let path = line.split(": ").next().unwrap_or(line);
            let path = index.replace_all(path, "[*]");
            let hit = allow
                .iter()
                .position(|a| a.fixture == fixture && covers(a.path, &path));
            if let Some(i) = hit {
                used.insert(i);
            }
            hit.is_none()
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn ctx() -> Ctx {
        Ctx::new("INSERT ... '2026-02-01T09:00:00+00:00' ...")
    }

    #[test]
    fn equal_documents_have_no_difference() {
        let v = json!({"a": [1, "x", null], "b": {"c": true}});
        assert!(diff(&ctx(), &v, &v).is_empty());
    }

    #[test]
    fn reports_missing_extra_and_changed_fields_with_their_path() {
        let e = json!({"a": 1, "b": {"c": "x"}, "gone": 1});
        let a = json!({"a": 2, "b": {"c": "y"}, "new": 1});
        let d = diff(&ctx(), &e, &a);
        assert_eq!(
            d,
            [
                "$.a: expected 1, found 2",
                "$.b.c: expected \"x\", found \"y\"",
                "$.gone: missing in Kanbot",
                "$.new: extra in Kanbot",
            ]
        );
    }

    #[test]
    fn types_must_match() {
        let d = diff(&ctx(), &json!({"a": 1}), &json!({"a": "1"}));
        assert_eq!(d, ["$.a: expected number, found string"]);
        let d = diff(&ctx(), &json!({"a": null}), &json!({"a": 0}));
        assert_eq!(d, ["$.a: expected null, found number"]);
    }

    #[test]
    fn array_lengths_and_items_are_compared() {
        let d = diff(&ctx(), &json!([1, 2]), &json!([1, 3, 4]));
        assert_eq!(
            d,
            ["$: 2 items expected, 3 found", "$[1]: expected 2, found 3"]
        );
    }

    #[test]
    fn integers_and_floats_with_the_same_value_match() {
        assert!(diff(&ctx(), &json!({"h": 1.0}), &json!({"h": 1})).is_empty());
    }

    #[test]
    fn seeded_timestamps_are_compared_and_others_only_by_shape() {
        let c = ctx();
        let seeded = "2026-02-01T09:00:00+00:00";
        assert_eq!(
            diff(&c, &json!(seeded), &json!("2026-02-01T09:00:01+00:00")).len(),
            1
        );
        let now = json!("2026-12-08T15:39:46+00:00");
        assert!(diff(&c, &now, &json!("2027-01-01T00:00:00+00:00")).is_empty());
        assert_eq!(diff(&c, &now, &json!("yesterday")).len(), 1);
        assert!(diff(&c, &json!("2026-11-09"), &json!("2026-12-01")).is_empty());
    }

    #[test]
    fn allow_paths_may_use_any_index() {
        let allow = [Allow {
            fixture: "f",
            path: "$.p[*].x",
            reason: "r",
        }];
        let found = vec![
            "$.p[2].x: extra in Kanbot".to_string(),
            "$.p[2].y: extra in Kanbot".to_string(),
        ];
        let left = unexpected("f", found, &allow, &mut BTreeSet::new());
        assert_eq!(left, ["$.p[2].y: extra in Kanbot"]);
    }

    #[test]
    fn allow_list_covers_a_subtree_and_reports_what_it_used() {
        let allow = [
            Allow {
                fixture: "f",
                path: "$.body.main",
                reason: "r",
            },
            Allow {
                fixture: "f",
                path: "$.body.unused",
                reason: "r",
            },
        ];
        let found = vec![
            "$.body.main.state: missing in Kanbot".to_string(),
            "$.body.main: missing in Kanbot".to_string(),
            "$.body.mainly: missing in Kanbot".to_string(),
            "$.body.other: extra in Kanbot".to_string(),
        ];
        let mut used = BTreeSet::new();
        let left = unexpected("f", found.clone(), &allow, &mut used);
        assert_eq!(
            left,
            [
                "$.body.mainly: missing in Kanbot",
                "$.body.other: extra in Kanbot"
            ]
        );
        assert_eq!(used, BTreeSet::from([0]));
        let left = unexpected("other-fixture", found, &allow, &mut BTreeSet::new());
        assert_eq!(left.len(), 4);
    }
}
