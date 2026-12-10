use super::*;
use crate::domain::review_usage::Tokens;
use crate::store::StoreError;
use crate::store::testutil::{add_task, temp_store};

fn call(kind: &str, input: i64, cost: Option<f64>) -> ReviewCall {
    ReviewCall::new(
        kind,
        1,
        Tokens {
            input,
            output: 10,
            cache_read: 100,
            cache_creation: 5,
            cost_usd: cost,
            num_turns: Some(2),
            model: Some("m".into()),
        },
        None,
    )
}

fn put(store: &crate::store::Store, id: &str, c: &ReviewCall, ts: &str) {
    store.write(|tx| insert(tx, id, c, ts)).unwrap();
}

#[test]
fn a_card_sums_its_calls_and_has_none_before_the_first() {
    let (_d, store) = temp_store();
    add_task(&store, "T-001");
    assert_eq!(store.read(|c| card_totals(c, "T-001")).unwrap(), None);
    put(
        &store,
        "T-001",
        &call("review", 1, Some(0.25)),
        "2026-12-10T10:00:00+00:00",
    );
    put(
        &store,
        "T-001",
        &call("fix", 2, None),
        "2026-12-10T10:05:00+00:00",
    );
    assert_eq!(
        store.read(|c| card_totals(c, "T-001")).unwrap(),
        Some(Totals {
            calls: 2,
            input_tokens: 3,
            output_tokens: 20,
            cache_read_tokens: 200,
            cache_creation_tokens: 10,
            cost_usd: Some(0.25),
        })
    );
}

#[test]
fn a_card_without_any_reported_cost_has_no_cost() {
    let (_d, store) = temp_store();
    add_task(&store, "T-001");
    put(
        &store,
        "T-001",
        &call("review", 1, None),
        "2026-12-10T10:00:00+00:00",
    );
    let t = store.read(|c| card_totals(c, "T-001")).unwrap().unwrap();
    assert_eq!((t.calls, t.cost_usd), (1, None));
}

#[test]
fn an_unknown_card_or_a_bad_call_is_refused() {
    let (_d, store) = temp_store();
    add_task(&store, "T-001");
    let err = store
        .write(|tx| insert(tx, "T-999", &call("review", 1, None), "x"))
        .unwrap_err();
    assert!(matches!(err, StoreError::NotFound(_)), "{err:?}");
    let err = store
        .write(|tx| insert(tx, "T-001", &call("chat", 1, None), "x"))
        .unwrap_err();
    assert!(matches!(err, StoreError::Invalid(_)), "{err:?}");
}

#[test]
fn top_cards_keep_the_window_and_project_and_sort_by_cost_then_tokens() {
    let (_d, store) = temp_store();
    for id in ["T-001", "T-002", "T-003", "T-004"] {
        add_task(&store, id);
    }
    store
        .write(|tx| {
            tx.execute(
                "INSERT INTO projects (id, name, created_at) VALUES ('other', 'O', 'x')",
                [],
            )?;
            tx.execute(
                "UPDATE tasks SET project_id = 'other' WHERE id = 'T-004'",
                [],
            )?;
            Ok(())
        })
        .unwrap();
    let recent = "2026-12-10T10:00:00+00:00";
    put(&store, "T-001", &call("review", 1, Some(0.1)), recent);
    put(&store, "T-002", &call("review", 1, Some(0.9)), recent);
    put(&store, "T-003", &call("review", 500, None), recent);
    put(
        &store,
        "T-003",
        &call("fix", 1, Some(5.0)),
        "2026-12-01T00:00:00+00:00",
    );
    put(&store, "T-004", &call("review", 1, Some(3.0)), recent);
    let since = "2026-12-09T10:00:00+00:00";
    let top = store.read(|c| top_cards(c, since, None, 10)).unwrap();
    let ids: Vec<&str> = top.iter().map(|c| c.id.as_str()).collect();
    assert_eq!(ids, ["T-004", "T-002", "T-001", "T-003"]);
    assert_eq!(top[3].totals.calls, 1, "the old call is outside the window");
    let only = store
        .read(|c| top_cards(c, since, Some("default"), 2))
        .unwrap();
    let ids: Vec<&str> = only.iter().map(|c| c.id.as_str()).collect();
    assert_eq!(ids, ["T-002", "T-001"]);
    let json = serde_json::to_value(&only[0]).unwrap();
    assert_eq!(json["title"], "T-002");
    assert_eq!(json["project_id"], "default");
    assert_eq!(json["calls"], 1);
    assert_eq!(json["cost_usd"], 0.9);
}

#[test]
fn the_table_is_additive_and_cascades_with_its_card() {
    use rusqlite::Connection;

    use crate::store::{DefaultProject, OpenMode, Store};

    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("tasks.db");
    let open = || Store::open_with(&path, OpenMode::Create, &DefaultProject::default()).unwrap();
    drop(open());
    {
        // A v14 file written by a kanbot from before the table.
        let conn = Connection::open(&path).unwrap();
        conn.execute_batch(
            "DROP TABLE review_usage;
             INSERT INTO tasks (id, title, created_at, moved_at)
               VALUES ('T-001', 't', '2026-01-01T00:00:00+00:00', '2026-01-01T00:00:00+00:00');",
        )
        .unwrap();
    }
    let store = open();
    put(
        &store,
        "T-001",
        &call("review", 1, None),
        "2026-12-10T00:00:00+00:00",
    );
    let version: String = store
        .read(|c| {
            Ok(c.query_row(
                "SELECT value FROM meta WHERE key = 'schema_version'",
                [],
                |r| r.get(0),
            )?)
        })
        .unwrap();
    assert_eq!(version, "14", "an older server still accepts the file");
    drop(store);
    // An older server's base schema, which knows nothing of the table, runs on the file
    // untouched; its card delete still goes through and takes the rows with it.
    let conn = Connection::open(&path).unwrap();
    conn.execute_batch(include_str!("schema.sql")).unwrap();
    conn.execute_batch("PRAGMA foreign_keys=ON; DELETE FROM tasks WHERE id='T-001';")
        .unwrap();
    let left: i64 = conn
        .query_row("SELECT COUNT(*) FROM review_usage", [], |r| r.get(0))
        .unwrap();
    assert_eq!(left, 0);
}
