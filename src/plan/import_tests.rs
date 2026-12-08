use super::*;
use crate::store::testutil::temp_store;

type Row = (String, String, String, String);

/// (title, status, description, actor of the create row), by creation order.
fn cards(store: &Store) -> Vec<Row> {
    store
        .read(|c| {
            let mut st = c.prepare(
                "SELECT t.title, t.status, t.description, h.actor FROM tasks t \
                 JOIN task_history h ON h.task_id = t.id AND h.action = 'create' \
                 ORDER BY t.created_at, t.rowid",
            )?;
            let rows = st.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))?;
            Ok(rows.collect::<rusqlite::Result<_>>()?)
        })
        .unwrap()
}

fn import(store: &Store, text: &str) -> Counts {
    store.write(|tx| import_text(tx, "default", text)).unwrap()
}

#[test]
fn creates_cards_in_their_columns_as_the_quiet_actor() {
    let (_d, store) = temp_store();
    let counts = import(
        &store,
        "# Plan\n## Backlog\n- [ ] one\n## In progress\n- [ ] two\n## Done\n- [ ] three\n",
    );
    assert_eq!(
        counts,
        Counts {
            created: 3,
            skipped: 0
        }
    );
    let got = cards(&store);
    assert_eq!(
        got.iter()
            .map(|r| (r.0.as_str(), r.1.as_str(), r.3.as_str()))
            .collect::<Vec<_>>(),
        [
            ("one", "backlog", "plan-import"),
            ("two", "in_progress", "plan-import"),
            ("three", "done", "plan-import"),
        ]
    );
}

#[test]
fn ticked_boxes_are_done_except_in_a_cancelled_section() {
    let (_d, store) = temp_store();
    import(
        &store,
        "## Backlog\n- [x] a\n## Cancelled\n- [x] b\n- [ ] c\n",
    );
    let got: Vec<_> = cards(&store).into_iter().map(|r| (r.0, r.1)).collect();
    assert_eq!(
        got,
        [
            ("a".into(), "done".into()),
            ("b".into(), "cancelled".into()),
            ("c".into(), "cancelled".into())
        ]
    );
}

#[test]
fn a_second_import_creates_nothing_and_counts_skips() {
    let (_d, store) = temp_store();
    let text = "## Backlog\n- [ ] a\n- [ ] b\n- [ ] a\n";
    assert_eq!(
        import(&store, text),
        Counts {
            created: 2,
            skipped: 1
        }
    );
    assert_eq!(
        import(&store, text),
        Counts {
            created: 0,
            skipped: 3
        }
    );
    assert_eq!(cards(&store).len(), 2);
}

#[test]
fn archived_cards_and_raw_spellings_count_as_known() {
    let (_d, store) = temp_store();
    store
        .write(|tx| {
            let id = task_ops::create(tx, &NewTask::new("old", "default"), "user")?;
            task_ops::archive(tx, &id, true, "user", None)?;
            task_ops::create(tx, &NewTask::new("**bold** raw", "default"), "user")?;
            Ok(())
        })
        .unwrap();
    let counts = import(
        &store,
        "## Backlog\n- [ ] old\n- [ ] **bold** raw\n- [ ] new\n",
    );
    assert_eq!(
        counts,
        Counts {
            created: 1,
            skipped: 2
        }
    );
}

#[test]
fn only_this_projects_titles_count() {
    let (_d, store) = temp_store();
    store
        .write(|tx| {
            tx.execute(
                "INSERT INTO projects (id, name, color, icon, sort_order, created_at) \
                 VALUES ('other', 'Other', '#fff', '', 5, '2026-01-01T00:00:00+00:00')",
                [],
            )?;
            task_ops::create(tx, &NewTask::new("a", "other"), "user")?;
            Ok(())
        })
        .unwrap();
    assert_eq!(import(&store, "## Backlog\n- [ ] a\n").created, 1);
}

#[test]
fn loose_sections_prefix_the_description() {
    let (_d, store) = temp_store();
    import(&store, "## Tier 0\n- [ ] x\n## Backlog\n- [ ] y\n");
    let got = cards(&store);
    assert_eq!(got[0].2, "_From section:_ **Tier 0**\n\n");
    assert_eq!(got[1].2, "");
}

#[test]
fn long_titles_are_cut_and_kept_whole_in_the_description() {
    let (_d, store) = temp_store();
    let long = format!("{}tail", "word ".repeat(30));
    let long = long.trim().to_string();
    assert!(long.chars().count() > MAX_TITLE);
    let text = format!("## Tier 1\n- [ ] {long}\n");
    import(&store, &text);
    let got = cards(&store);
    assert!(got[0].0.ends_with('…'));
    assert!(got[0].0.chars().count() <= MAX_TITLE);
    assert_eq!(
        got[0].2,
        format!("_From section:_ **Tier 1**\n\n{long}\n\n")
    );
    // The shortened title is what a re-import recognizes.
    assert_eq!(
        import(&store, &text),
        Counts {
            created: 0,
            skipped: 1
        }
    );
}

#[test]
fn a_title_of_exactly_the_limit_is_kept() {
    let title = "x".repeat(MAX_TITLE);
    assert_eq!(shorten(&title), (title.clone(), String::new()));
    let (cut, extra) = shorten(&format!("{title}y"));
    assert_eq!(cut.chars().count(), MAX_TITLE);
    assert!(extra.ends_with("\n\n"));
}

#[test]
fn files_are_read_from_disk() {
    let (dir, store) = temp_store();
    let file = dir.path().join("PLAN.md");
    std::fs::write(&file, "## Backlog\n- [ ] from disk\n").unwrap();
    let counts = import_plan_md(&store, "default", &file).unwrap();
    assert_eq!(counts.created, 1);
    assert!(import_plan_md(&store, "default", &dir.path().join("nope.md")).is_err());
}

#[test]
fn counts_add_up() {
    let mut a = Counts {
        created: 1,
        skipped: 2,
    };
    a.add(Counts {
        created: 3,
        skipped: 4,
    });
    assert_eq!(
        a,
        Counts {
            created: 4,
            skipped: 6
        }
    );
}
