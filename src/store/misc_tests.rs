//! History pages, blockers, attachments, agent status, projects and snapshots.

use std::path::Path;

use super::agent_status::{self, NewAgentStatus};
use super::projects::{self, NewProject, ProjectPatch};
use super::task_ops::{self, NewTask};
use super::testutil::{add_task, temp_store};
use super::{attachments, blockers, history, snapshot, tasks};

const PNG: &[u8] = b"\x89PNG\r\n\x1a\n0000";

#[test]
fn history_pages_walk_backwards() {
    let (_d, s) = temp_store();
    add_task(&s, "T-001");
    s.write(|tx| {
        for i in 0..5 {
            task_ops::comment(tx, "T-001", &format!("c{i}"), "u")?;
        }
        Ok(())
    })
    .unwrap();
    let (page, total) = s.read(|c| history::page(c, "T-001", 2, None)).unwrap();
    assert_eq!(total, 5);
    let texts: Vec<_> = page.iter().filter_map(|h| h.comment.clone()).collect();
    assert_eq!(texts, vec!["c3", "c4"]);
    let (older, _) = s
        .read(|c| history::page(c, "T-001", 2, Some(page[0].id)))
        .unwrap();
    assert_eq!(
        older
            .iter()
            .filter_map(|h| h.comment.clone())
            .collect::<Vec<_>>(),
        vec!["c1", "c2"]
    );
    assert!(s.read(|c| history::page(c, "T-9", 2, None)).is_err());
    let max = s.read(history::max_id).unwrap();
    assert_eq!(s.read(|c| history::since(c, max - 1, 10)).unwrap().len(), 1);
}

#[test]
fn blockers_validate_dedupe_and_detect_cycles() {
    let (_d, s) = temp_store();
    for id in ["T-001", "T-002", "T-003"] {
        add_task(&s, id);
    }
    let set = |t: &str, ids: &[&str]| {
        let ids: Vec<String> = ids.iter().map(|s| s.to_string()).collect();
        s.write(|tx| blockers::set(tx, t, &ids, "u"))
    };
    assert_eq!(
        set("T-001", &["T-003", " T-002", "T-003", ""]).unwrap(),
        vec!["T-003", "T-002"]
    );
    assert_eq!(set("T-001", &["T-002", "T-003"]).unwrap().len(), 2);
    let n = s.read(|c| history::count(c, "T-001")).unwrap();
    assert_eq!(n, 1, "an unchanged set writes nothing");
    assert_eq!(
        set("T-001", &["T-001"]).unwrap_err().to_string(),
        "T-001 cannot block itself"
    );
    assert_eq!(
        set("T-001", &["T-9", "T-8"]).unwrap_err().to_string(),
        "unknown blocker task(s): T-9, T-8"
    );
    assert_eq!(
        set("T-9", &[]).unwrap_err().to_string(),
        "task T-9 not found"
    );
    assert_eq!(
        set("T-002", &["T-001"]).unwrap_err().to_string(),
        "blockers would create a cycle: T-002 → T-001 → T-002"
    );
    set("T-001", &[]).unwrap();
    let last = s.read(|c| history::for_task(c, "T-001", Some(1))).unwrap();
    assert_eq!(last[0].comment.as_deref(), Some("blockers: —"));
}

#[test]
fn sniffing_and_filenames() {
    assert_eq!(attachments::sniff_image(PNG), Some(("image/png", "png")));
    assert_eq!(
        attachments::sniff_image(b"\xff\xd8\xff\xe0"),
        Some(("image/jpeg", "jpg"))
    );
    assert_eq!(
        attachments::sniff_image(b"GIF89a.."),
        Some(("image/gif", "gif"))
    );
    assert_eq!(
        attachments::sniff_image(b"RIFF1234WEBPxx"),
        Some(("image/webp", "webp"))
    );
    assert_eq!(attachments::sniff_image(b"RIFF1234WAVE"), None);
    assert_eq!(attachments::sniff_image(b"<svg>"), None);
    assert_eq!(
        attachments::clean_filename(Some("C:\\x\\a\u{1}b.png "), "png"),
        "ab.png"
    );
    assert_eq!(attachments::clean_filename(Some("../"), "gif"), "image.gif");
    assert_eq!(attachments::clean_filename(None, "png"), "image.png");
    assert_eq!(
        attachments::clean_filename(Some(&"x".repeat(200)), "png").len(),
        120
    );
}

#[test]
fn attachments_round_trip_on_disk() {
    let (dir, s) = temp_store();
    let files = dir.path().join("files");
    add_task(&s, "T-001");
    let a = s
        .write(|tx| attachments::add(tx, &files, "T-001", PNG, Some("p/shot.png"), "u"))
        .unwrap();
    assert_eq!(
        (a.filename.as_str(), a.mime.as_str(), a.size),
        ("shot.png", "image/png", 12)
    );
    assert_eq!(a.id.len(), 16);
    assert_eq!(a.url, format!("/api/tasks/T-001/attachments/{}", a.id));
    assert!(Path::new(&a.path).is_file());
    let card = s
        .read(|c| tasks::get_required(c, &files, "T-001", None))
        .unwrap();
    assert_eq!(card.attachments, vec![a.clone()]);
    assert_eq!(card.history.last().unwrap().action, "attach");
    let (meta, path) = s
        .read(|c| attachments::get(c, &files, "T-001", &a.id))
        .unwrap()
        .unwrap();
    assert_eq!((meta, path.is_file()), (a.clone(), true));
    assert!(
        s.read(|c| attachments::get(c, &files, "T-002", &a.id))
            .unwrap()
            .is_none()
    );
    assert!(
        s.write(|tx| attachments::delete(tx, &files, "T-001", &a.id, "u"))
            .unwrap()
    );
    assert!(!Path::new(&a.path).exists());
    assert!(
        !s.write(|tx| attachments::delete(tx, &files, "T-001", &a.id, "u"))
            .unwrap()
    );
}

#[test]
fn attachments_refuse_bad_files() {
    let (dir, s) = temp_store();
    add_task(&s, "T-001");
    let add =
        |data: &[u8]| s.write(|tx| attachments::add(tx, dir.path(), "T-001", data, None, "u"));
    assert_eq!(
        add(b"hello").unwrap_err().to_string(),
        "only PNG, JPEG, GIF or WebP images can be attached"
    );
    let mut big = PNG.to_vec();
    big.resize(attachments::MAX_BYTES + 1, 0);
    let err = add(&big).unwrap_err();
    assert!(matches!(err, super::StoreError::TooLarge(_)));
    assert_eq!(err.to_string(), "image is 10 MB; the limit is 10 MB");
    for _ in 0..attachments::MAX_PER_TASK {
        add(PNG).unwrap();
    }
    assert_eq!(
        add(PNG).unwrap_err().to_string(),
        "a card holds at most 20 images; remove one first"
    );
    assert!(
        s.write(|tx| attachments::add(tx, dir.path(), "T-9", PNG, None, "u"))
            .is_err()
    );
}

#[test]
fn agent_status_lifecycle_and_validation() {
    let (_d, s) = temp_store();
    add_task(&s, "T-001");
    let new = |state: &str, ci: &str| NewAgentStatus {
        state: state.into(),
        ci: ci.into(),
        ..Default::default()
    };
    let st = s
        .write(|tx| agent_status::set(tx, "T-001", &new("question", "none"), "agent:x"))
        .unwrap();
    assert_eq!(
        (st.state.as_str(), st.source.as_str()),
        ("question", "agent:x")
    );
    let err = s
        .write(|tx| agent_status::set(tx, "T-001", &new("bad", "none"), "u"))
        .unwrap_err();
    assert_eq!(
        err.to_string(),
        "invalid state 'bad'; expected one of ('working', 'question', 'approval', 'idle', 'gone', 'unknown')"
    );
    let err = s
        .write(|tx| agent_status::set(tx, "T-001", &new("idle", "red"), "u"))
        .unwrap_err();
    assert!(
        err.to_string()
            .starts_with("invalid ci 'red'; expected one of (")
    );
    let long = NewAgentStatus {
        detail: Some("x".repeat(2001)),
        ..new("idle", "none")
    };
    assert_eq!(
        s.write(|tx| agent_status::set(tx, "T-001", &long, "u"))
            .unwrap_err()
            .to_string(),
        "detail exceeds 2000 characters"
    );
    assert!(
        s.write(|tx| agent_status::set(tx, "T-9", &new("idle", "none"), "u"))
            .is_err()
    );
    let map = s
        .read(|c| agent_status::for_tasks(c, &["T-001".into()]))
        .unwrap();
    assert_eq!(map["T-001"].state, "question");
    let p = s.read(|c| projects::list(c, false)).unwrap();
    assert_eq!(p[0].needs_me, 1);
    assert!(s.write(|tx| agent_status::clear(tx, "T-001")).unwrap());
    assert!(!s.write(|tx| agent_status::clear(tx, "T-001")).unwrap());
}

#[test]
fn projects_create_update_archive_and_list() {
    let (_d, s) = temp_store();
    assert!(projects::valid_id("ab") && projects::valid_id("a-1"));
    assert!(!projects::valid_id("a") && !projects::valid_id("1a") && !projects::valid_id("Ab"));
    let p = s
        .write(|tx| projects::create(tx, &NewProject::new("demo", "Demo app")))
        .unwrap();
    assert_eq!(
        (p.icon.as_str(), p.sort_order, p.priority.as_str()),
        ("D", 1, "normal")
    );
    let err = s
        .write(|tx| projects::create(tx, &NewProject::new("demo", "x")))
        .unwrap_err();
    assert_eq!(err.to_string(), "project demo already exists");
    assert!(
        s.write(|tx| projects::create(tx, &NewProject::new("Bad", "x")))
            .is_err()
    );
    let patch = ProjectPatch {
        max_workers: Some(Some(3)),
        auto_merge: Some(true),
        path: Some("/p".into()),
        ..Default::default()
    };
    assert_eq!((p.auto_refill, p.refill_min), (false, 5), "off by default");
    let p = s.write(|tx| projects::update(tx, "demo", &patch)).unwrap();
    assert_eq!(
        (p.max_workers, p.auto_merge, p.path.as_deref()),
        (Some(3), true, Some("/p"))
    );
    let refill = ProjectPatch {
        auto_refill: Some(true),
        refill_min: Some(8),
        ..Default::default()
    };
    let p = s.write(|tx| projects::update(tx, "demo", &refill)).unwrap();
    assert_eq!((p.auto_refill, p.refill_min), (true, 8));
    assert_eq!(p.launcher, "se", "super.engineering by default");
    let orca = ProjectPatch {
        launcher: Some("orca".into()),
        ..Default::default()
    };
    let p = s.write(|tx| projects::update(tx, "demo", &orca)).unwrap();
    assert_eq!(p.launcher, "orca");
    let junk = ProjectPatch {
        launcher: Some("Orca".into()),
        ..Default::default()
    };
    assert!(s.write(|tx| projects::update(tx, "demo", &junk)).is_err());
    let back = ProjectPatch {
        launcher: Some("se".into()),
        ..Default::default()
    };
    let p = s.write(|tx| projects::update(tx, "demo", &back)).unwrap();
    assert_eq!(p.launcher, "se");
    let clear = ProjectPatch {
        max_workers: Some(None),
        path: Some(String::new()),
        ..Default::default()
    };
    let p = s.write(|tx| projects::update(tx, "demo", &clear)).unwrap();
    assert_eq!((p.max_workers, p.path.clone()), (None, None));
    let keep = s
        .write(|tx| projects::update(tx, "demo", &ProjectPatch::default()))
        .unwrap();
    assert_eq!(keep, p);
    let bad = ProjectPatch {
        priority: Some("High".into()),
        ..Default::default()
    };
    assert!(s.write(|tx| projects::update(tx, "demo", &bad)).is_err());
    assert_eq!(
        s.write(|tx| projects::update(tx, "zzz", &ProjectPatch::default()))
            .unwrap_err()
            .to_string(),
        "project zzz not found"
    );
    s.write(|tx| projects::archive(tx, "demo", true)).unwrap();
    assert_eq!(s.read(|c| projects::list(c, false)).unwrap().len(), 1);
    assert_eq!(s.read(|c| projects::list(c, true)).unwrap().len(), 2);
}

#[test]
fn project_list_counts_live_cards_only() {
    let (_d, s) = temp_store();
    s.write(|tx| {
        task_ops::create(tx, &NewTask::new("a", "default"), "u")?;
        let mut n = NewTask::new("b", "default");
        n.status = "done".into();
        task_ops::create(tx, &n, "u")?;
        task_ops::create(tx, &n, "u")?;
        task_ops::archive(tx, "T-003", true, "u", None)
    })
    .unwrap();
    let p = &s.read(|c| projects::list(c, false)).unwrap()[0];
    assert_eq!(p.total_tasks, 2);
    assert_eq!(
        serde_json::to_string(&p.task_counts).unwrap(),
        r#"{"backlog":1,"done":1}"#
    );
    let plain = s.read(|c| projects::get_required(c, "default")).unwrap();
    assert_eq!((plain.total_tasks, plain.task_counts.len()), (0, 0));
}

#[test]
fn snapshot_has_everything_and_saves_a_dated_file() {
    let (dir, s) = temp_store();
    add_task(&s, "T-001");
    s.write(|tx| task_ops::archive(tx, "T-001", true, "u", None))
        .unwrap();
    let snap = s.read(|c| snapshot::snapshot(c, dir.path())).unwrap();
    assert_eq!(snap["schema_version"], 5);
    assert_eq!(snap["projects"].as_array().unwrap().len(), 1);
    assert_eq!(snap["tasks"][0]["history"].as_array().unwrap().len(), 1);
    let file = s
        .read(|c| snapshot::save(c, dir.path(), &dir.path().join("snapshots")))
        .unwrap();
    let name = file.file_name().unwrap().to_string_lossy().into_owned();
    assert!(name.ends_with(".json") && name.len() == 15, "{name}");
    assert!(
        std::fs::read_to_string(&file)
            .unwrap()
            .contains("\n  \"projects\"")
    );
}

#[test]
fn a_running_worker_stopped_on_an_error_counts_in_needs_me() {
    let (_d, s) = temp_store();
    add_task(&s, "T-001");
    let stopped = NewAgentStatus {
        state: "idle".into(),
        ci: "none".into(),
        detail: Some("API Error: Your computer went to sleep mid-response.".into()),
        ..Default::default()
    };
    s.write(|tx| agent_status::set(tx, "T-001", &stopped, "agent:kanban-sync"))
        .unwrap();
    let needs = |s: &super::Store| s.read(|c| projects::list(c, false)).unwrap()[0].needs_me;
    assert_eq!(needs(&s), 0, "no running worker: a leftover status");
    let row = super::workers::NewWorker::claim("T-001", "default", "2026-12-09T00:00:00+00:00");
    s.write(|tx| super::workers::insert(tx, &row)).unwrap();
    assert_eq!(
        needs(&s),
        1,
        "a running worker stopped on an error needs a person"
    );
    let plain = NewAgentStatus {
        state: "idle".into(),
        ci: "none".into(),
        ..Default::default()
    };
    s.write(|tx| agent_status::set(tx, "T-001", &plain, "agent:kanban-sync"))
        .unwrap();
    assert_eq!(needs(&s), 0, "an idle worker without an error does not");
}
