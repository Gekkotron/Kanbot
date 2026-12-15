//! The `settings` table (docs/BEHAVIOR.md, B.1.4 and A.1.1). Range checks on values
//! belong to the HTTP layer; this module stores ints as text.

use rusqlite::Connection;

use super::{Result, StoreError};
use crate::config::env_var;
use crate::domain::review_settings::{REVIEW_SETTINGS_KEYS, ReviewSettings};
use crate::domain::settings::{SETTINGS_KEYS, Settings};
use crate::domain::worker_settings::{KEY_WORKER, KEY_WORKER_MODEL, WorkerSettings};

/// The settings, with defaults for missing rows. `review_env` is the raw
/// `KANBAN_REVIEW_MAX_CONCURRENT`.
pub fn get_settings(conn: &Connection, review_env: Option<&str>) -> Result<Settings> {
    let mut out = Settings::defaults(review_env);
    let mut st = conn.prepare("SELECT key, value FROM settings")?;
    let rows = st.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))?;
    for row in rows {
        let (k, v) = row?;
        out.apply(&k, &v);
    }
    Ok(out)
}

/// [`get_settings`] with the review default read from the environment.
pub fn current(conn: &Connection) -> Result<Settings> {
    get_settings(conn, env_var("KANBAN_REVIEW_MAX_CONCURRENT").as_deref())
}

/// Upsert settings rows. Unknown keys are refused before anything is written.
pub fn update_settings(conn: &Connection, values: &[(&str, i64)]) -> Result<()> {
    if let Some((k, _)) = values.iter().find(|(k, _)| !SETTINGS_KEYS.contains(k)) {
        return Err(StoreError::Invalid(format!("unknown setting: {k}")));
    }
    for (k, v) in values {
        conn.execute(
            "INSERT INTO settings (key, value) VALUES (?1, ?2) \
             ON CONFLICT(key) DO UPDATE SET value=excluded.value",
            (k, v.to_string()),
        )?;
    }
    Ok(())
}

/// The review provider settings, with defaults for missing rows.
pub fn review_settings(conn: &Connection) -> Result<ReviewSettings> {
    let mut out = ReviewSettings::default();
    let mut st = conn.prepare("SELECT key, value FROM settings")?;
    let rows = st.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))?;
    for row in rows {
        let (k, v) = row?;
        out.apply(&k, &v);
    }
    Ok(out)
}

/// The worker agent settings, with defaults for missing rows.
pub fn worker_settings(conn: &Connection) -> Result<WorkerSettings> {
    let mut out = WorkerSettings::default();
    let mut st = conn.prepare("SELECT key, value FROM settings")?;
    let rows = st.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))?;
    for row in rows {
        let (k, v) = row?;
        out.apply(&k, &v);
    }
    Ok(out)
}

/// Upsert review provider text rows; `None` or an empty value deletes the row. Unknown
/// keys are refused before anything is written.
pub fn set_text_settings(conn: &Connection, values: &[(&str, Option<&str>)]) -> Result<()> {
    if let Some((k, _)) = values.iter().find(|(k, _)| {
        !REVIEW_SETTINGS_KEYS.contains(k) && ![KEY_WORKER, KEY_WORKER_MODEL].contains(k)
    }) {
        return Err(StoreError::Invalid(format!("unknown setting: {k}")));
    }
    for (k, v) in values {
        match v.map(str::trim).filter(|v| !v.is_empty()) {
            Some(v) => {
                conn.execute(
                    "INSERT INTO settings (key, value) VALUES (?1, ?2) \
                     ON CONFLICT(key) DO UPDATE SET value=excluded.value",
                    (k, v),
                )?;
            }
            None => {
                conn.execute("DELETE FROM settings WHERE key = ?1", [k])?;
            }
        }
    }
    Ok(())
}

/// Store the automation pause flag (`POST /api/automation/pause`).
pub fn set_paused(conn: &Connection, paused: bool) -> Result<()> {
    update_settings(conn, &[("automation_paused", i64::from(paused))])
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::testutil::temp_store;

    #[test]
    fn defaults_then_updates() {
        let (_dir, store) = temp_store();
        let s = store.read(|c| get_settings(c, Some("3"))).unwrap();
        assert_eq!(s, Settings::defaults(Some("3")));
        store
            .write(|tx| update_settings(tx, &[("max_workers_total", 6), ("autopilot_enabled", 1)]))
            .unwrap();
        let s = store.read(|c| get_settings(c, None)).unwrap();
        assert_eq!(s.max_workers_total, 6);
        assert!(s.autopilot_enabled);
        assert_eq!(s.max_workers_per_project, 2);
    }

    #[test]
    fn usage_keys_are_stored_and_read_back() {
        let (_dir, store) = temp_store();
        let s = store.read(|c| get_settings(c, None)).unwrap();
        assert_eq!(
            (s.usage_hold_5h, s.usage_hold_week, s.usage_pace),
            (90, 98, true)
        );
        store
            .write(|tx| {
                update_settings(
                    tx,
                    &[
                        ("usage_hold_5h", 0),
                        ("usage_hold_week", 80),
                        ("usage_pace", 0),
                    ],
                )
            })
            .unwrap();
        let s = store.read(|c| get_settings(c, None)).unwrap();
        assert_eq!(
            (s.usage_hold_5h, s.usage_hold_week, s.usage_pace),
            (0, 80, false)
        );
    }

    #[test]
    fn unknown_key_writes_nothing() {
        let (_dir, store) = temp_store();
        let err = store
            .write(|tx| update_settings(tx, &[("max_workers_total", 9), ("colour", 1)]))
            .unwrap_err();
        assert_eq!(err.to_string(), "unknown setting: colour");
        assert_eq!(
            store
                .read(|c| get_settings(c, None))
                .unwrap()
                .max_workers_total,
            4
        );
    }

    #[test]
    fn pause_flag() {
        let (_dir, store) = temp_store();
        assert!(
            !store
                .read(|c| get_settings(c, None))
                .unwrap()
                .automation_paused
        );
        store.write(|tx| set_paused(tx, true)).unwrap();
        assert!(
            store
                .read(|c| get_settings(c, None))
                .unwrap()
                .automation_paused
        );
        store.write(|tx| set_paused(tx, false)).unwrap();
        assert!(
            !store
                .read(|c| get_settings(c, None))
                .unwrap()
                .automation_paused
        );
    }

    #[test]
    fn review_settings_round_trip_and_delete_on_empty() {
        use crate::domain::provider::Provider;
        let (_dir, store) = temp_store();
        assert_eq!(
            store.read(review_settings).unwrap(),
            ReviewSettings::default()
        );
        store
            .write(|tx| {
                set_text_settings(
                    tx,
                    &[
                        ("review_provider", Some("groq")),
                        ("review_model", Some("m")),
                        ("groq_api_key", Some("gsk_x")),
                    ],
                )
            })
            .unwrap();
        let s = store.read(review_settings).unwrap();
        assert_eq!(s.reviewer, Provider::Groq);
        assert_eq!(s.reviewer_model, "m");
        assert_eq!(s.groq_key.as_deref(), Some("gsk_x"));
        store
            .write(|tx| {
                set_text_settings(tx, &[("groq_api_key", Some("")), ("review_model", None)])
            })
            .unwrap();
        let s = store.read(review_settings).unwrap();
        assert_eq!((s.groq_key, s.reviewer_model.as_str()), (None, ""));
        assert_eq!(s.reviewer, Provider::Groq);
    }

    #[test]
    fn text_settings_refuse_unknown_keys_and_write_nothing() {
        let (_dir, store) = temp_store();
        let err = store
            .write(|tx| {
                set_text_settings(tx, &[("review_model", Some("m")), ("max_load", Some("3"))])
            })
            .unwrap_err();
        assert_eq!(err.to_string(), "unknown setting: max_load");
        assert_eq!(store.read(review_settings).unwrap().reviewer_model, "");
    }
}
