//! Throwaway databases for store tests.

use tempfile::TempDir;

use super::{DefaultProject, OpenMode, Store};

/// A fresh, migrated database in a temp dir (kept alive by the returned guard).
pub fn temp_store() -> (TempDir, Store) {
    let dir = tempfile::tempdir().expect("temp dir");
    let store = Store::open_with(
        &dir.path().join("tasks.db"),
        OpenMode::Create,
        &DefaultProject::default(),
    )
    .expect("open store");
    (dir, store)
}

/// Insert a card with the given id into project `default`.
pub fn add_task(store: &Store, id: &str) {
    store
        .write(|tx| {
            tx.execute(
                "INSERT INTO tasks (id, title, created_at, moved_at, project_id) \
                 VALUES (?1, ?1, '2026-12-01T00:00:00+00:00', '2026-12-01T00:00:00+00:00', 'default')",
                [id],
            )?;
            Ok(())
        })
        .expect("insert task");
}
