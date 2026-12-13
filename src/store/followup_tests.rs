use super::*;
use crate::domain::followup::OpenFinding;
use crate::store::settings::set_text_settings;
use crate::store::testutil::{add_task, temp_store};

const URL: &str = "https://github.com/o/r/pull/72";
const ACTOR: &str = "agent:review";

fn req() -> FollowUp {
    FollowUp {
        pr_url: URL.into(),
        findings: vec![
            OpenFinding {
                severity: "nit".into(),
                file: "src/a.rs".into(),
                line: Some(12),
                summary: "leaks the token".into(),
            },
            OpenFinding {
                severity: "nit".into(),
                file: "src/b.rs".into(),
                line: None,
                summary: "retry lost".into(),
            },
        ],
    }
}

/// `(title, status, size, project, acceptance)` of a card.
fn row(store: &crate::store::Store, id: &str) -> (String, String, String, String, String) {
    store
        .read(|c| {
            Ok(c.query_row(
                "SELECT title, status, size, project_id, acceptance FROM tasks WHERE id = ?1",
                [id],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)),
            )?)
        })
        .unwrap()
}

fn links(store: &crate::store::Store, id: &str) -> Vec<(String, String)> {
    store
        .read(|c| {
            let mut st = c.prepare("SELECT type, value FROM task_links WHERE task_id = ?1")?;
            let rows = st
                .query_map([id], |r| Ok((r.get(0)?, r.get(1)?)))?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            Ok(rows)
        })
        .unwrap()
}

#[test]
fn files_one_unsized_backlog_card_linking_the_pr_in_the_parent_project() {
    let (_dir, store) = temp_store();
    add_task(&store, "T-522");
    let (id, created) = store.write(|tx| file(tx, "T-522", &req(), ACTOR)).unwrap();
    assert!(created);
    assert_ne!(id, "T-522");
    let (title, status, size, project, acceptance) = row(&store, &id);
    assert_eq!(title, "Review follow-up: 2 open findings of PR #72 (T-522)");
    assert_eq!(
        (status.as_str(), size.as_str(), project.as_str()),
        ("backlog", "", "default")
    );
    assert_eq!(acceptance, ACCEPTANCE);
    assert_eq!(links(&store, &id), vec![("url".into(), URL.into())]);
    let description: String = store
        .read(|c| {
            Ok(
                c.query_row("SELECT description FROM tasks WHERE id = ?1", [&id], |r| {
                    r.get(0)
                })?,
            )
        })
        .unwrap();
    assert!(description.contains("- [nit] src/a.rs:12 — leaks the token\n"));
    assert!(description.contains("of T-522 was merged"));
}

#[test]
fn a_second_call_for_the_same_pr_files_nothing_even_once_archived() {
    let (_dir, store) = temp_store();
    add_task(&store, "T-522");
    let (first, _) = store.write(|tx| file(tx, "T-522", &req(), ACTOR)).unwrap();
    store
        .write(|tx| task_ops::archive(tx, &first, true, ACTOR, None))
        .unwrap();
    let mut fewer = req();
    fewer.findings.pop();
    let (again, created) = store.write(|tx| file(tx, "T-522", &fewer, ACTOR)).unwrap();
    assert_eq!((again.as_str(), created), (first.as_str(), false));
    let cards: i64 = store
        .read(|c| Ok(c.query_row("SELECT COUNT(*) FROM tasks", [], |r| r.get(0))?))
        .unwrap();
    assert_eq!(cards, 2);
}

#[test]
fn a_card_someone_else_made_linking_the_pr_is_not_the_follow_up() {
    let (_dir, store) = temp_store();
    add_task(&store, "T-522");
    store
        .write(|tx| {
            let mut other = NewTask::new("notes", "default");
            other.links = vec![json!({"type": "url", "value": URL})];
            task_ops::create(tx, &other, "user")
        })
        .unwrap();
    let (_, created) = store.write(|tx| file(tx, "T-522", &req(), ACTOR)).unwrap();
    assert!(created);
}

#[test]
fn the_setting_puts_the_card_in_approved() {
    let (_dir, store) = temp_store();
    add_task(&store, "T-522");
    store
        .write(|tx| set_text_settings(tx, &[("review_followup_status", Some("approved"))]))
        .unwrap();
    let (id, _) = store.write(|tx| file(tx, "T-522", &req(), ACTOR)).unwrap();
    assert_eq!(row(&store, &id).1, "approved");
}

#[test]
fn an_unknown_parent_or_no_findings_is_refused() {
    let (_dir, store) = temp_store();
    let err = store
        .write(|tx| file(tx, "T-999", &req(), ACTOR))
        .unwrap_err();
    assert!(matches!(err, StoreError::NotFound(_)), "{err:?}");
    add_task(&store, "T-522");
    let mut empty = req();
    empty.findings.clear();
    let err = store
        .write(|tx| file(tx, "T-522", &empty, ACTOR))
        .unwrap_err();
    assert_eq!(err.to_string(), "findings must not be empty");
}

#[test]
fn a_trailing_slash_url_and_a_pr_wide_finding_still_file_the_card() {
    let (_dir, store) = temp_store();
    add_task(&store, "T-522");
    let mut odd = req();
    odd.pr_url = format!("{URL}/");
    odd.findings.insert(
        0,
        OpenFinding {
            severity: "nit".into(),
            file: String::new(),
            line: None,
            summary: "the whole change".into(),
        },
    );
    odd.findings.push(OpenFinding {
        severity: "nit".into(),
        file: "src/c.rs".into(),
        line: None,
        summary: " ".into(),
    });
    let (id, created) = store.write(|tx| file(tx, "T-522", &odd, ACTOR)).unwrap();
    assert!(created);
    assert_eq!(
        links(&store, &id),
        vec![("url".to_string(), URL.to_string())]
    );
    let (title, _, _, _, _) = row(&store, &id);
    assert_eq!(title, "Review follow-up: 3 open findings of PR #72 (T-522)");
    let (_, again) = store.write(|tx| file(tx, "T-522", &req(), ACTOR)).unwrap();
    assert!(
        !again,
        "the slash-less URL finds the card filed with the slash"
    );
}
