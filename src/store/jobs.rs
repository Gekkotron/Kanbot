//! Read access to the review job queue (`command_jobs`), for the board and `/api/agents`
//! (docs/BEHAVIOR.md, B.1.1 and A.2.2). Queue logic itself belongs to the review phase.

use rusqlite::Connection;

use super::Result;

/// One queued or running job.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Job {
    pub task_id: String,
    pub rule: String,
    pub running: bool,
    pub started_at: Option<String>,
    /// 1-based place in line among the queued jobs of the same rule; `None` when running.
    pub position: Option<i64>,
}

/// Running jobs first, then queued jobs in queue order, each with its place in line.
pub fn list(conn: &Connection) -> Result<Vec<Job>> {
    let mut st = conn.prepare(
        "SELECT task_id, rule_name, state, started_at FROM command_jobs \
         ORDER BY CASE state WHEN 'running' THEN 0 ELSE 1 END, queued_at, rowid",
    )?;
    let rows = st.query_map([], |r| {
        Ok((
            r.get::<_, String>(0)?,
            r.get::<_, String>(1)?,
            r.get::<_, String>(2)?,
            r.get::<_, Option<String>>(3)?,
        ))
    })?;
    let mut places: std::collections::HashMap<String, i64> = Default::default();
    let mut out = Vec::new();
    for row in rows {
        let (task_id, rule, state, started_at) = row?;
        let running = state == "running";
        let position = (!running).then(|| {
            let n = places.entry(rule.clone()).or_insert(0);
            *n += 1;
            *n
        });
        out.push(Job {
            task_id,
            rule,
            running,
            started_at,
            position,
        });
    }
    Ok(out)
}
