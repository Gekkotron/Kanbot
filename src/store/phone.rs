//! Phone access in the `settings` table (docs/BEHAVIOR.md, B.7): `phone_access_enabled`
//! (0/1) and `phone_access_token` (hex text). These rows are not part of `GET
//! /api/settings`; only the phone-access routes read them.

use rusqlite::{Connection, OptionalExtension};

use super::Result;

pub const ENABLED_KEY: &str = "phone_access_enabled";
pub const TOKEN_KEY: &str = "phone_access_token";

/// What is stored.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Saved {
    pub enabled: bool,
    pub token: Option<String>,
}

fn value(conn: &Connection, key: &str) -> Result<Option<String>> {
    Ok(conn
        .query_row("SELECT value FROM settings WHERE key=?1", [key], |r| {
            r.get::<_, String>(0)
        })
        .optional()?)
}

fn put(conn: &Connection, key: &str, value: &str) -> Result<()> {
    conn.execute(
        "INSERT INTO settings (key, value) VALUES (?1, ?2) \
         ON CONFLICT(key) DO UPDATE SET value=excluded.value",
        (key, value),
    )?;
    Ok(())
}

/// The stored state; no rows means off.
pub fn saved(conn: &Connection) -> Result<Saved> {
    let enabled = value(conn, ENABLED_KEY)?.is_some_and(|v| v.trim() == "1");
    let token = value(conn, TOKEN_KEY)?.filter(|t| !t.is_empty());
    Ok(Saved { enabled, token })
}

/// Turn phone access on with `token`.
pub fn turn_on(conn: &Connection, token: &str) -> Result<()> {
    put(conn, ENABLED_KEY, "1")?;
    put(conn, TOKEN_KEY, token)
}

/// Turn phone access off and delete the token, so every phone has to pair again.
pub fn turn_off(conn: &Connection) -> Result<()> {
    put(conn, ENABLED_KEY, "0")?;
    conn.execute("DELETE FROM settings WHERE key=?1", [TOKEN_KEY])?;
    Ok(())
}

/// Replace the token (Disconnect phones, or a missing token at start).
pub fn set_token(conn: &Connection, token: &str) -> Result<()> {
    put(conn, TOKEN_KEY, token)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::settings::get_settings;
    use crate::store::testutil::temp_store;

    #[test]
    fn off_by_default() {
        let (_dir, store) = temp_store();
        assert_eq!(store.read(saved).unwrap(), Saved::default());
    }

    #[test]
    fn on_off_and_a_new_token_round_trip() {
        let (_dir, store) = temp_store();
        store.write(|tx| turn_on(tx, "t1")).unwrap();
        assert_eq!(
            store.read(saved).unwrap(),
            Saved {
                enabled: true,
                token: Some("t1".into())
            }
        );
        store.write(|tx| set_token(tx, "t2")).unwrap();
        assert_eq!(store.read(saved).unwrap().token.as_deref(), Some("t2"));
        store.write(|tx| turn_off(tx)).unwrap();
        assert_eq!(store.read(saved).unwrap(), Saved::default());
        let rows: i64 = store
            .read(|c| {
                Ok(c.query_row(
                    "SELECT COUNT(*) FROM settings WHERE key=?1",
                    [TOKEN_KEY],
                    |r| r.get(0),
                )?)
            })
            .unwrap();
        assert_eq!(rows, 0, "turning off deletes the token row");
    }

    #[test]
    fn the_board_settings_ignore_these_rows() {
        let (_dir, store) = temp_store();
        let before = store.read(|c| get_settings(c, None)).unwrap();
        store.write(|tx| turn_on(tx, "abc")).unwrap();
        assert_eq!(store.read(|c| get_settings(c, None)).unwrap(), before);
    }
}
