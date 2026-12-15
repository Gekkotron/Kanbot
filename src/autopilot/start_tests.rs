use super::*;
use crate::autopilot::testutil::Fixture;
use crate::ext::cmd::CmdOutput;

pub(super) struct Case {
    pub(super) f: Fixture,
    pub(super) project: ProjectInfo,
    pub(super) cand: Candidate,
    pub(super) wt: String,
}

pub(super) fn case(title: &str) -> Case {
    let f = Fixture::new();
    let repo = f.project("demo", "normal");
    let id = f.card_in("demo", title, "approved", "high");
    let project = ProjectInfo {
        id: "demo".into(),
        name: "Demo".into(),
        path: Some(repo),
        priority: "normal".into(),
        max_workers: None,
        launcher: crate::domain::launcher::SE,
        description: String::new(),
        goal: "ship it".into(),
        se_project: Some("se-1".into()),
        se_workspace: Some("ws-1".into()),
        target: "develop".into(),
        gh_user: Some("bot".into()),
        problem: None,
        approved: Vec::new(),
        auto_refill: false,
        refill_min: 5,
    };
    let cand = Candidate {
        project_id: "demo".into(),
        project_priority: "normal".into(),
        card_id: id,
        title: title.into(),
        priority: "high".into(),
        moved_at: String::new(),
    };
    let wt = f.dir.path().join("wt-abc").to_string_lossy().into_owned();
    Case {
        f,
        project,
        cand,
        wt,
    }
}

pub(super) fn created(wt: &str) -> CmdOutput {
    CmdOutput::ok(
        serde_json::json!({"response": {"worktree": {"path": wt},
            "agent": {"stable_target_id": "terminal:1"}}})
        .to_string(),
    )
}

pub(super) fn start(c: &Case) -> Start {
    start_card(&c.f.ctx, &Caps::default(), &[], &c.project, &c.cand)
}

pub(super) fn rows(c: &Case) -> Vec<crate::store::workers::Worker> {
    c.f.ctx.store.read(workers::list).unwrap()
}

#[test]
fn short_titles_are_cut_at_a_word() {
    assert_eq!(short_title("Short"), "Short");
    let exact = "a".repeat(40);
    assert_eq!(short_title(&exact), exact);
    assert_eq!(
        short_title("Add worker caps to the dispatcher and more words"),
        "Add worker caps to the dispatcher and"
    );
    assert_eq!(
        short_title(&"x".repeat(60)),
        "x".repeat(40),
        "no space: hard cut"
    );
    let boundary = format!("{} tail", "b".repeat(40));
    assert_eq!(short_title(&boundary), "b".repeat(40));
    assert_eq!(short_title("  padded  "), "padded");
}

#[test]
fn a_started_card_gets_a_worktree_a_label_and_two_comments() {
    let c = case("Add the thing");
    c.f.fake.on("/fake/bin/se worktree create", created(&c.wt));
    c.f.fake.on(
        "/fake/bin/se layout run",
        CmdOutput::ok(r#"{"response":{"stable_target_id":"terminal:2"}}"#),
    );
    c.f.fake.on("git -C", CmdOutput::ok("feat/t-001\n"));
    let label = format!("{} Add the thing", c.cand.card_id);
    assert_eq!(start(&c), Start::Started(label.clone()));
    let id = &c.cand.card_id;
    assert_eq!(c.f.status(id), "analyst");
    let brief = c.f.dir.path().join("briefs").join(format!("{id}.md"));
    assert_eq!(
        c.f.fake.calls()[0],
        format!(
            "/fake/bin/se worktree create --workspace ws-1 --project se-1 --label {label} \
             --worktree-name kb-{}-add-the-thing --background --json",
            id.to_lowercase()
        )
    );
    assert_eq!(
        c.f.fake.calls()[1],
        format!(
            "/fake/bin/se layout run tabs --worktree {} --provider claude --label {label} \
             --prompt {} --output json",
            c.wt,
            std::fs::read_to_string(&brief).unwrap()
        )
    );
    assert_eq!(
        c.f.fake.calls()[2],
        format!("git -C {} rev-parse --abbrev-ref HEAD", c.wt)
    );
    let row = &rows(&c)[0];
    assert_eq!(
        (
            row.state,
            row.worktree.as_deref(),
            row.target.as_deref(),
            row.branch.as_deref(),
            row.label.as_str()
        ),
        (
            WorkerState::Running,
            Some(c.wt.as_str()),
            Some("terminal:2"),
            Some("feat/t-001"),
            label.as_str()
        )
    );
    let comments = c.f.comments(id);
    let started = comments.len() - 1;
    assert_eq!(
        comments[started - 1],
        ("autopilot".into(), CLAIM_COMMENT.into())
    );
    assert_eq!(
        comments[started],
        (
            "autopilot".into(),
            format!("autopilot: worker started in worktree wt-abc (label \"{label}\")")
        )
    );
    let text = std::fs::read_to_string(&brief).unwrap();
    assert!(text.contains(&format!("kanban card {id} from the Demo board")));
    assert!(text.contains("Project goal: ship it"));
    assert!(text.contains("`gh pr create --base develop`"));
    assert!(!text.contains("{{"), "no placeholder is left");
}

#[test]
fn a_refused_move_deletes_the_row_and_skips_the_card() {
    let c = case("Moved by a human");
    c.f.ctx
        .store
        .write(|tx| task_ops::move_to(tx, &c.cand.card_id, "in_progress", "user", None, None, None))
        .unwrap();
    let out = start(&c);
    assert!(
        matches!(out, Start::Skipped(ref m) if m.contains("someone else moved it")),
        "{out:?}"
    );
    assert!(rows(&c).is_empty(), "the claim row is deleted");
    assert_eq!(c.f.status(&c.cand.card_id), "in_progress");
    assert!(c.f.fake.calls().is_empty(), "se is never called");
}

#[test]
fn a_se_failure_sends_the_card_back_to_approved_with_the_reason() {
    let c = case("Will fail");
    c.f.fake.on(
        "/fake/bin/se worktree create",
        CmdOutput::fail(1, "no capacity"),
    );
    let out = start(&c);
    let Start::Failed(msg) = out else {
        panic!("{out:?}")
    };
    assert_eq!(msg, "se worktree create failed (1): no capacity");
    let id = &c.cand.card_id;
    assert_eq!(c.f.status(id), "approved");
    assert!(rows(&c).is_empty());
    let last = c.f.comments(id).pop().unwrap();
    assert_eq!(last.0, "autopilot");
    assert_eq!(
        last.1,
        "autopilot: could not start a worker: se worktree create failed (1): no capacity"
    );
}

#[test]
fn se_missing_is_a_failure_too() {
    let c = case("No se");
    c.f.fake.missing("/fake/bin/se");
    assert!(matches!(start(&c), Start::Failed(m) if m.contains("se not runnable")));
    assert_eq!(c.f.status(&c.cand.card_id), "approved");
}

#[test]
fn the_cap_check_and_the_insert_agree() {
    let c = case("Capped");
    let caps = Caps {
        total: 1,
        per_project: 2,
    };
    let other = c.f.card("elsewhere", "in_progress");
    c.f.worker(&other, "default", WorkerState::Running, None);
    let out = start_card(&c.f.ctx, &caps, &[], &c.project, &c.cand);
    assert!(matches!(out, Start::Refused(Refusal::Total(_))), "{out:?}");
    assert_eq!(
        c.f.status(&c.cand.card_id),
        "approved",
        "a refusal writes nothing"
    );
    assert_eq!(rows(&c).len(), 1);
}

#[test]
fn a_per_project_override_caps_the_project() {
    let mut c = case("Capped here");
    c.project.max_workers = Some(1);
    let other = c.f.card_in("demo", "running", "in_progress", "normal");
    c.f.worker(&other, "demo", WorkerState::Running, Some("/wt/x"));
    let out = start(&c);
    assert!(
        matches!(out, Start::Refused(Refusal::Project(_))),
        "{out:?}"
    );
}

#[test]
fn a_waiting_high_priority_project_holds_the_last_slot() {
    let c = case("Normal card");
    let caps = Caps {
        total: 2,
        per_project: 2,
    };
    let other = c.f.card_in("demo", "running", "in_progress", "normal");
    c.f.worker(&other, "demo", WorkerState::Running, Some("/wt/x"));
    let high = ["hot".to_string()];
    let out = start_card(&c.f.ctx, &caps, &high, &c.project, &c.cand);
    assert!(
        matches!(out, Start::Refused(Refusal::Project(ref m)) if m.contains("held")),
        "{out:?}"
    );
}

#[test]
fn a_card_that_already_has_a_worker_is_skipped() {
    let c = case("Twice");
    c.f.worker(&c.cand.card_id, "demo", WorkerState::Running, None);
    assert!(matches!(start(&c), Start::Skipped(m) if m.contains("already")));
    assert_eq!(rows(&c).len(), 1);
}

/// Start a card of `size` with the default model table, and return the launch line, the
/// row's model and the last comment.
fn start_sized(size: &str) -> (String, Option<String>, String) {
    let mut c = case("Size me");
    let mut cfg = (*c.f.ctx.cfg).clone();
    cfg.worker_models = crate::autopilot::model::WorkerModels::from_env(None, None);
    c.f.ctx.cfg = std::sync::Arc::new(cfg);
    c.f.ctx
        .store
        .write(|tx| {
            tx.execute(
                "UPDATE tasks SET size=?2 WHERE id=?1",
                [c.cand.card_id.as_str(), size],
            )?;
            Ok(())
        })
        .unwrap();
    c.f.fake.on("/fake/bin/se worktree create", created(&c.wt));
    c.f.fake.on(
        "/fake/bin/se layout run",
        CmdOutput::ok(r#"{"response":{"stable_target_id":"terminal:2"}}"#),
    );
    c.f.fake.on("git -C", CmdOutput::ok("feat/t-001\n"));
    assert!(matches!(start(&c), Start::Started(_)));
    let calls = c.f.fake.calls();
    let launch = calls
        .iter()
        .rfind(|l| l.contains(" layout run "))
        .unwrap()
        .clone();
    let model = rows(&c)[0].model.clone();
    let comment = c.f.comments(&c.cand.card_id).pop().unwrap().1;
    (launch, model, comment)
}

#[test]
fn a_small_card_starts_on_the_small_model_and_says_so() {
    let (launch, model, comment) = start_sized("S");
    assert!(
        launch.contains("--provider claude --model haiku --label "),
        "{launch}"
    );
    assert_eq!(model.as_deref(), Some("haiku"));
    assert!(comment.ends_with(" Size me\", model haiku)"), "{comment}");
    let (launch, model, _) = start_sized("XL");
    assert!(launch.contains("--model opus "), "{launch}");
    assert_eq!(model.as_deref(), Some("opus"));
}

#[test]
fn an_unsized_card_starts_on_the_provider_default() {
    let (launch, model, comment) = start_sized("");
    assert!(!launch.contains("--model"), "{launch}");
    assert_eq!(model, None);
    assert!(comment.ends_with(" Size me\")"), "{comment}");
}
