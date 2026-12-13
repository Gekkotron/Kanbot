//! The `meta` table: schema version and the card id counter (docs/BEHAVIOR.md, B.1.2 and
//! B.1.3).

use rusqlite::{Connection, OptionalExtension};

use super::Result;
use crate::domain::ids::{format_task_id, parse_counter};

/// The stored schema version; 1 when the row is missing.
pub fn schema_version(conn: &Connection) -> Result<i64> {
    let raw: Option<String> = conn
        .query_row(
            "SELECT value FROM meta WHERE key='schema_version'",
            [],
            |r| r.get(0),
        )
        .optional()?;
    Ok(raw.and_then(|v| v.trim().parse().ok()).unwrap_or(1))
}

/// Take the next card id (`T-001`, ...) from the global counter. Call it inside the
/// `write` that creates the card, so two processes never get the same id.
pub fn allocate_task_id(conn: &Connection) -> Result<String> {
    let raw: Option<String> = conn
        .query_row("SELECT value FROM meta WHERE key='next_id'", [], |r| {
            r.get(0)
        })
        .optional()?;
    let n = parse_counter(raw.as_deref())?;
    conn.execute(
        "INSERT INTO meta(key, value) VALUES ('next_id', ?1) \
         ON CONFLICT(key) DO UPDATE SET value=excluded.value",
        [(n + 1).to_string()],
    )?;
    Ok(format_task_id(n))
}

/// The highest history id the comment intake has handled (Kanbot key `comment_cursor`,
/// A.1.4); `None` before its first pass.
pub fn comment_cursor(conn: &Connection) -> Result<Option<i64>> {
    let raw: Option<String> = conn
        .query_row(
            "SELECT value FROM meta WHERE key='comment_cursor'",
            [],
            |r| r.get(0),
        )
        .optional()?;
    Ok(raw.and_then(|v| v.trim().parse().ok()))
}

pub fn set_comment_cursor(conn: &Connection, id: i64) -> Result<()> {
    conn.execute(
        "INSERT INTO meta(key, value) VALUES ('comment_cursor', ?1) \
         ON CONFLICT(key) DO UPDATE SET value=excluded.value",
        [id.to_string()],
    )?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::testutil::temp_store;

    #[test]
    fn the_comment_cursor_starts_unset() {
        let (_dir, store) = temp_store();
        assert_eq!(store.read(comment_cursor).unwrap(), None);
        store.write(|tx| set_comment_cursor(tx, 42)).unwrap();
        store.write(|tx| set_comment_cursor(tx, 43)).unwrap();
        assert_eq!(store.read(comment_cursor).unwrap(), Some(43));
    }

    #[test]
    fn ids_come_from_the_global_counter() {
        let (_dir, store) = temp_store();
        let a = store.write(|tx| allocate_task_id(tx)).unwrap();
        let b = store.write(|tx| allocate_task_id(tx)).unwrap();
        assert_eq!((a.as_str(), b.as_str()), ("T-001", "T-002"));
        let next: String = store
            .read(|c| {
                Ok(
                    c.query_row("SELECT value FROM meta WHERE key='next_id'", [], |r| {
                        r.get(0)
                    })?,
                )
            })
            .unwrap();
        assert_eq!(next, "3");
    }

    #[test]
    fn a_rolled_back_allocation_is_not_used_up() {
        let (_dir, store) = temp_store();
        let _ = store.write(|tx| {
            allocate_task_id(tx)?;
            Err::<(), _>(crate::store::StoreError::Invalid("abort".into()))
        });
        assert_eq!(store.write(|tx| allocate_task_id(tx)).unwrap(), "T-001");
    }

    #[test]
    fn counter_widens_past_999() {
        let (_dir, store) = temp_store();
        store
            .write(|tx| {
                tx.execute("UPDATE meta SET value='1000' WHERE key='next_id'", [])?;
                Ok(())
            })
            .unwrap();
        assert_eq!(store.write(|tx| allocate_task_id(tx)).unwrap(), "T-1000");
    }

    #[test]
    fn missing_version_row_reads_as_one() {
        let (_dir, store) = temp_store();
        let v = store
            .write(|tx| {
                tx.execute("DELETE FROM meta WHERE key='schema_version'", [])?;
                schema_version(tx)
            })
            .unwrap();
        assert_eq!(v, 1);
    }
}
