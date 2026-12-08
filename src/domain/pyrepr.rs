//! Python `repr()` of strings and JSON values.
//!
//! The error texts in the contract were written by a Python server as `{value!r}`, and
//! clients match on them, so values are quoted the same way: `'text'`, `None`, `True`.

use serde_json::Value;

/// `repr(s)` for a Python `str`.
pub fn repr_str(s: &str) -> String {
    let quote = if s.contains('\'') && !s.contains('"') {
        '"'
    } else {
        '\''
    };
    let mut out = String::with_capacity(s.len() + 2);
    out.push(quote);
    for c in s.chars() {
        match c {
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if c == quote => {
                out.push('\\');
                out.push(c);
            }
            c if (c as u32) < 0x20 || (0x7f..=0xa0).contains(&(c as u32)) => {
                out.push_str(&format!("\\x{:02x}", c as u32));
            }
            c => out.push(c),
        }
    }
    out.push(quote);
    out
}

/// `repr(v)` for the Python value a JSON document decodes to.
pub fn repr_json(v: &Value) -> String {
    match v {
        Value::Null => "None".to_string(),
        Value::Bool(true) => "True".to_string(),
        Value::Bool(false) => "False".to_string(),
        Value::Number(n) => n.to_string(),
        Value::String(s) => repr_str(s),
        Value::Array(items) => {
            let parts: Vec<String> = items.iter().map(repr_json).collect();
            format!("[{}]", parts.join(", "))
        }
        Value::Object(map) => {
            let parts: Vec<String> = map
                .iter()
                .map(|(k, v)| format!("{}: {}", repr_str(k), repr_json(v)))
                .collect();
            format!("{{{}}}", parts.join(", "))
        }
    }
}

/// `repr(list_of_str)`, e.g. `['memory', 'file']`.
pub fn repr_list(items: &[&str]) -> String {
    let parts: Vec<String> = items.iter().map(|s| repr_str(s)).collect();
    format!("[{}]", parts.join(", "))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn plain_strings_use_single_quotes() {
        assert_eq!(repr_str("wip"), "'wip'");
        assert_eq!(repr_str(""), "''");
    }

    #[test]
    fn single_quote_inside_switches_to_double_quotes() {
        assert_eq!(repr_str("it's"), "\"it's\"");
        assert_eq!(repr_str("it's \"x\""), "'it\\'s \"x\"'");
    }

    #[test]
    fn escapes_backslash_and_control_chars() {
        assert_eq!(repr_str("a\\b"), "'a\\\\b'");
        assert_eq!(repr_str("a\nb\tc"), "'a\\nb\\tc'");
        assert_eq!(repr_str("\u{1}"), "'\\x01'");
    }

    #[test]
    fn non_ascii_is_kept() {
        assert_eq!(repr_str("в работе"), "'в работе'");
    }

    #[test]
    fn json_values_print_like_python() {
        assert_eq!(repr_json(&json!(null)), "None");
        assert_eq!(repr_json(&json!(true)), "True");
        assert_eq!(repr_json(&json!(5)), "5");
        assert_eq!(repr_json(&json!(["a", 1])), "['a', 1]");
        assert_eq!(repr_json(&json!({"k": false})), "{'k': False}");
    }

    #[test]
    fn list_of_names() {
        assert_eq!(repr_list(&["pr", "url"]), "['pr', 'url']");
    }
}
