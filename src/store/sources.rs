//! A project's plan source (`project_sources`, docs/BEHAVIOR.md, B.1.1), read-only here.

use rusqlite::{Connection, OptionalExtension};
use serde_json::Value;

use super::Result;

/// The plan files a project was connected with: the `files` list of its source config, or
/// its single `file`. Empty when the project has no source.
pub fn plan_files(conn: &Connection, project_id: &str) -> Result<Vec<String>> {
    let raw: Option<String> = conn
        .query_row(
            "SELECT config FROM project_sources WHERE project_id=?1",
            [project_id],
            |r| r.get(0),
        )
        .optional()?;
    let config: Value = raw
        .and_then(|r| serde_json::from_str(&r).ok())
        .unwrap_or(Value::Null);
    let strings = |v: &Value| -> Vec<String> {
        v.as_array()
            .map(|a| {
                a.iter()
                    .filter_map(|x| x.as_str().map(String::from))
                    .collect()
            })
            .unwrap_or_default()
    };
    let files = strings(&config["files"]);
    if !files.is_empty() {
        return Ok(files);
    }
    Ok(config["file"]
        .as_str()
        .filter(|f| !f.is_empty())
        .map(|f| vec![f.to_string()])
        .unwrap_or_default())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::testutil::temp_store;

    fn set(conn: &Connection, config: &str) {
        conn.execute(
            "INSERT OR REPLACE INTO project_sources (project_id, type, config, created_at) \
             VALUES ('default', 'plan_md', ?1, '2026-01-01T00:00:00+00:00')",
            [config],
        )
        .unwrap();
    }

    #[test]
    fn files_win_over_file_and_no_source_is_empty() {
        let (_d, s) = temp_store();
        s.write(|tx| {
            assert!(plan_files(tx, "default")?.is_empty());
            set(tx, r#"{"file": "PLAN.md"}"#);
            assert_eq!(plan_files(tx, "default")?, vec!["PLAN.md"]);
            set(tx, r#"{"files": ["A.md", "B.md"], "file": "PLAN.md"}"#);
            assert_eq!(plan_files(tx, "default")?, vec!["A.md", "B.md"]);
            set(tx, "not json");
            assert!(plan_files(tx, "default")?.is_empty());
            Ok(())
        })
        .unwrap();
    }
}
