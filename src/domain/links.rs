//! Card links: `[{"type": ..., "value": ...}]` (docs/BEHAVIOR.md, B.1.4 and B.1.5).

use serde_json::Value;

use super::Invalid;
use super::followup::canonical_pr_url;
use super::pyrepr::{repr_json, repr_list};

pub const LINK_TYPES: [&str; 5] = ["memory", "file", "pr", "url", "plan"];

/// Validate a list of link objects and return `(type, value)` pairs, value trimmed.
///
/// `link_type` is accepted as an alias of `type` (the MCP tool uses that name).
pub fn normalize_links(links: &[Value]) -> Result<Vec<(String, String)>, Invalid> {
    links
        .iter()
        .enumerate()
        .map(|(i, link)| normalize_link(i, link))
        .collect()
}

/// Validate one link given as separate type and value (the `add_link` path).
pub fn parse_link(type_: &str, value: &str) -> Result<(String, String), Invalid> {
    let link = serde_json::json!({"type": type_, "value": value});
    normalize_link(0, &link)
}

fn normalize_link(i: usize, link: &Value) -> Result<(String, String), Invalid> {
    let Value::Object(obj) = link else {
        return Err(Invalid(format!(
            "links[{i}] must be an object with 'type' and 'value'"
        )));
    };
    let type_ = obj
        .get("type")
        .or_else(|| obj.get("link_type"))
        .unwrap_or(&Value::Null);
    let type_str = match type_ {
        Value::String(s) if LINK_TYPES.contains(&s.as_str()) => s.clone(),
        other => {
            return Err(Invalid(format!(
                "links[{i}].type must be one of {}, got {}",
                repr_list(&LINK_TYPES),
                repr_json(other)
            )));
        }
    };
    match obj.get("value") {
        Some(Value::String(v)) if !v.trim().is_empty() => {
            let value = if type_str == "pr" {
                canonical_pr_url(v.trim())
            } else {
                v.trim()
            };
            Ok((type_str, value.to_string()))
        }
        _ => Err(Invalid(format!(
            "links[{i}].value must be a non-empty string"
        ))),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn valid_links_are_trimmed() {
        let got = normalize_links(&[
            json!({"type": "pr", "value": "  https://x/pull/1 "}),
            json!({"link_type": "memory", "value": "notes"}),
        ])
        .unwrap();
        assert_eq!(
            got,
            vec![
                ("pr".to_string(), "https://x/pull/1".to_string()),
                ("memory".to_string(), "notes".to_string())
            ]
        );
    }

    #[test]
    fn a_pr_link_drops_one_trailing_slash_and_other_links_keep_it() {
        let got = normalize_links(&[
            json!({"type": "pr", "value": "https://github.com/o/r/pull/7/"}),
            json!({"type": "url", "value": "https://example.com/a/"}),
        ])
        .unwrap();
        assert_eq!(
            got,
            vec![
                (
                    "pr".to_string(),
                    "https://github.com/o/r/pull/7".to_string()
                ),
                ("url".to_string(), "https://example.com/a/".to_string()),
            ]
        );
    }

    #[test]
    fn non_object_link() {
        assert_eq!(
            normalize_links(&[json!("pr")]).unwrap_err().0,
            "links[0] must be an object with 'type' and 'value'"
        );
    }

    #[test]
    fn unknown_type_quotes_the_value_like_python() {
        let err = normalize_links(&[
            json!({"type": "pr", "value": "a"}),
            json!({"type": "doc", "value": "a"}),
        ])
        .unwrap_err();
        assert_eq!(
            err.0,
            "links[1].type must be one of ['memory', 'file', 'pr', 'url', 'plan'], got 'doc'"
        );
        let err = normalize_links(&[json!({"value": "a"})]).unwrap_err();
        assert!(err.0.ends_with("got None"), "{}", err.0);
    }

    #[test]
    fn empty_value() {
        for v in [
            json!({"type": "url", "value": "  "}),
            json!({"type": "url"}),
            json!({"type": "url", "value": 3}),
        ] {
            assert_eq!(
                normalize_links(&[v]).unwrap_err().0,
                "links[0].value must be a non-empty string"
            );
        }
    }

    #[test]
    fn single_link() {
        assert_eq!(
            parse_link("plan", " p.md ").unwrap(),
            ("plan".to_string(), "p.md".to_string())
        );
        assert!(parse_link("nope", "x").is_err());
    }
}
