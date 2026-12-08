//! A project's plan source (`project_sources`, docs/BEHAVIOR.md, B.1.1), read-only here.

use rusqlite::{Connection, OptionalExtension, params};
use serde::Serialize;
use serde_json::Value;

use super::Result;
use crate::domain::time::now_iso;

/// A project's source, as `GET /api/projects/{id}/source` shows it.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Source {
    pub project_id: String,
    #[serde(rename = "type")]
    pub kind: String,
    pub config: Value,
    pub last_sync_at: Option<String>,
    pub created_at: String,
}

/// The source of a project, if one is configured.
pub fn get(conn: &Connection, project_id: &str) -> Result<Option<Source>> {
    let row = conn
        .query_row(
            "SELECT project_id, type, config, last_sync_at, created_at \
             FROM project_sources WHERE project_id=?1",
            [project_id],
            |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, String>(2)?,
                    r.get(3)?,
                    r.get(4)?,
                ))
            },
        )
        .optional()?;
    let Some((project_id, kind, config, last_sync_at, created_at)) = row else {
        return Ok(None);
    };
    Ok(Some(Source {
        project_id,
        kind,
        config: serde_json::from_str(&config)?,
        last_sync_at,
        created_at,
    }))
}

/// Set a project's source; replacing one keeps its `created_at` and `last_sync_at`.
pub fn set(conn: &Connection, project_id: &str, kind: &str, config: &Value) -> Result<()> {
    conn.execute(
        "INSERT INTO project_sources (project_id, type, config, created_at) \
         VALUES (?1, ?2, ?3, ?4) \
         ON CONFLICT(project_id) DO UPDATE SET type=excluded.type, config=excluded.config",
        params![project_id, kind, serde_json::to_string(config)?, now_iso()],
    )?;
    Ok(())
}

/// Stamp `last_sync_at` with now.
pub fn touch_sync(conn: &Connection, project_id: &str) -> Result<()> {
    conn.execute(
        "UPDATE project_sources SET last_sync_at=?1 WHERE project_id=?2",
        params![now_iso(), project_id],
    )?;
    Ok(())
}

/// Remove a project's source; nothing happens when it has none.
pub fn delete(conn: &Connection, project_id: &str) -> Result<()> {
    conn.execute(
        "DELETE FROM project_sources WHERE project_id=?1",
        [project_id],
    )?;
    Ok(())
}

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

    fn put_raw(conn: &Connection, config: &str) {
        conn.execute(
            "INSERT OR REPLACE INTO project_sources (project_id, type, config, created_at) \
             VALUES ('default', 'plan_md', ?1, '2026-01-01T00:00:00+00:00')",
            [config],
        )
        .unwrap();
    }

    #[test]
    fn set_get_touch_and_delete() {
        let (_d, s) = temp_store();
        s.write(|tx| {
            assert_eq!(get(tx, "default")?, None);
            set(
                tx,
                "default",
                "plan_md",
                &serde_json::json!({"file": "PLAN.md"}),
            )?;
            let first = get(tx, "default")?.unwrap();
            assert_eq!(first.kind, "plan_md");
            assert_eq!(first.config["file"], "PLAN.md");
            assert_eq!(first.last_sync_at, None);
            touch_sync(tx, "default")?;
            set(
                tx,
                "default",
                "plan_md",
                &serde_json::json!({"files": ["é.md"]}),
            )?;
            let again = get(tx, "default")?.unwrap();
            assert_eq!(again.created_at, first.created_at);
            assert!(again.last_sync_at.is_some());
            assert_eq!(again.config["files"][0], "é.md");
            delete(tx, "default")?;
            delete(tx, "default")?;
            assert_eq!(get(tx, "default")?, None);
            Ok(())
        })
        .unwrap();
    }

    #[test]
    fn files_win_over_file_and_no_source_is_empty() {
        let (_d, s) = temp_store();
        s.write(|tx| {
            assert!(plan_files(tx, "default")?.is_empty());
            put_raw(tx, r#"{"file": "PLAN.md"}"#);
            assert_eq!(plan_files(tx, "default")?, vec!["PLAN.md"]);
            put_raw(tx, r#"{"files": ["A.md", "B.md"], "file": "PLAN.md"}"#);
            assert_eq!(plan_files(tx, "default")?, vec!["A.md", "B.md"]);
            put_raw(tx, "not json");
            assert!(plan_files(tx, "default")?.is_empty());
            Ok(())
        })
        .unwrap();
    }
}
