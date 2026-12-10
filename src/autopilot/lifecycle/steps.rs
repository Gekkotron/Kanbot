//! The steps of the lifecycle scenario, in order. Each one acts like a person, the worker
//! or GitHub would, runs the autopilot (or the review runner) and checks what the board
//! shows and what reached the outside world.

use super::scene::Scene;
use super::world::{ITEM_ID, PR_URL};
use crate::domain::question::{MESSAGE_PREFIX, RELAY_PREFIX, SENT};
use crate::domain::stopped::RESUME_PROMPT;
use crate::domain::worker::WorkerState;
use crate::review::Mode;

const ASKED: &str = "❓ Worker asks: ";
const QUESTION: &str = "Should the export be CSV or JSON?";
const ANSWER: &str = "CSV, with a header row.";
const FOLLOW_UP: &str = "Please also add a CHANGELOG entry.";
const OVERLOADED: &str = r#"API Error: 529 {"type":"overloaded_error","message":"Overloaded"}"#;

fn agent_state(s: &Scene) -> String {
    s.agent_status().expect("the card shows its worker").state
}

/// Step 1: the card is Approved, so the dispatcher claims it and starts one worker in a
/// new worktree; the worker takes the card to In progress.
pub fn start(s: &Scene) {
    let r = s.pass();
    assert!(r.ends_with(&format!("dispatch: started {}", s.card)), "{r}");
    assert_eq!(s.status(), "analyst");
    let w = s.worker();
    let (path, name) = s.world().worktree.clone().expect("a worktree");
    assert_eq!(w.state, WorkerState::Running);
    assert_eq!(w.worktree.as_deref(), Some(path.as_str()));
    assert_eq!(w.branch.as_deref(), Some(name.as_str()));
    assert_eq!(w.target.as_deref(), Some("agent-1"));
    assert_eq!(s.world().creates, [name]);
    assert_eq!(s.world().launches.len(), 1);
    assert!(
        s.world().launches[0].contains(&s.card),
        "the brief names the card"
    );
    s.worker_moves("in_progress", "analyst");
    let r = s.pass();
    assert!(r.starts_with("sync: synced 1 card(s)"), "{r}");
    assert_eq!(agent_state(s), "working");
}

/// Steps 2, 3 and 5: the worker asks a question; super.engineering and the board both restart
/// before the person answers. No second worker is started, and when the same conversation
/// comes back it gets the answer given meanwhile, once, without the question being asked
/// again (T-353), and the card leaves `question` in that same pass (T-411).
pub fn question_across_a_restart(s: &mut Scene) {
    s.worker_waits(&format!(
        "I read the code.\n\nQUESTION FOR HUMAN: {QUESTION}"
    ));
    s.pass();
    assert_eq!(agent_state(s), "question");
    assert_eq!(s.count_comments(ASKED), 1);
    assert!(s.comments().iter().any(|c| c.contains(QUESTION)));

    // super.engineering restarted: the agent is not listed until its tab is opened.
    let asleep = s.world().agent.take();
    s.restart();
    s.time_passes(60);
    s.human_comments(ANSWER);
    let r = s.pass();
    assert!(r.contains("dispatch: nothing to start"), "{r}");
    assert_eq!(agent_state(s), "gone");
    let w = s.worker();
    assert_eq!(w.state, WorkerState::Running, "a gone worker keeps its row");
    assert!(w.gone_since.is_some());
    assert_eq!(s.world().creates.len(), 1, "no second worktree");
    assert_eq!(s.world().launches.len(), 1, "no second agent");
    assert!(s.world().sent.is_empty(), "nothing to send to while gone");

    // The tab is opened: the same conversation, still waiting on its question.
    s.world().agent = asleep;
    s.pass();
    assert_eq!(
        s.world().sent,
        [format!("{RELAY_PREFIX}{ANSWER}")],
        "the answer given meanwhile reaches the worker"
    );
    assert_eq!(
        s.count_comments(ASKED),
        1,
        "the question is not asked again"
    );
    assert_eq!(s.count_comments(SENT), 1);
    assert_eq!(
        agent_state(s),
        "working",
        "the card leaves question in the pass that sent the answer"
    );
    assert!(s.worker().gone_since.is_none());
}

/// Steps 3 and 4: the worker opens a PR and moves the card to Testing, which releases it. A
/// person moves the card back and comments: the released worker is re-opened and gets the
/// comment (a9ccd52). It then stops on a transient API error and is resumed (T-398).
pub fn pr_then_back_to_work(s: &Scene) {
    s.worker_opens_pr("b2c3d4e5f6071829");
    let r = s.pass();
    assert!(r.contains(&format!("released {} (done)", s.card)), "{r}");
    let w = s.worker();
    assert_eq!(w.state, WorkerState::Done);
    assert_eq!(w.released_by.as_deref(), Some("kanban-sync"));
    let st = s.agent_status().expect("status");
    assert_eq!(st.pr_url.as_deref(), Some(PR_URL));
    assert_eq!(st.ci.as_deref(), Some("pending"));

    s.time_passes(60);
    s.human_moves("in_progress", "testing");
    s.human_comments(FOLLOW_UP);
    let sent = s.world().sent.len();
    let r = s.pass();
    assert!(r.contains(&format!("re-opened {}", s.card)), "{r}");
    assert!(r.contains("dispatch: nothing to start"), "{r}");
    let w = s.worker();
    assert_eq!(w.state, WorkerState::Running, "the same row runs again");
    assert_eq!(
        s.world().sent[sent..],
        [format!("{MESSAGE_PREFIX}{FOLLOW_UP}")],
        "the re-opened worker gets the comment in the same pass"
    );
    assert_eq!(s.count_comments("↺ the card is back in in_progress"), 1);
    assert_eq!(s.count_comments(SENT), 2);

    s.worker_waits(OVERLOADED);
    s.pass();
    assert_eq!(
        s.world().sent.last().map(String::as_str),
        Some(RESUME_PROMPT)
    );
    assert_eq!(s.count_comments("↻ resumed after: API Error: 529"), 1);
    s.pass();
    assert_eq!(s.world().sent.len(), sent + 2, "one resume per error");
}

/// Step 3, end: the worker pushes the follow-up and returns the card to Testing; CI goes green, an
/// automatic review is asked for, and the review runner merges and moves the card to Done.
pub fn green_ci_and_review_merge(s: &Scene) {
    s.worker_pushes("c3d4e5f607182930");
    s.worker_waits("Added the CHANGELOG entry.");
    s.worker_moves("testing", "in_progress");
    s.ci_goes_green();
    let r = s.pass();
    assert!(r.contains(&format!("released {} (done)", s.card)), "{r}");
    assert_eq!(
        s.agent_status().expect("status").ci.as_deref(),
        Some("success")
    );
    assert!(
        s.f.hooks.reviews.lock().unwrap().contains(&s.card),
        "the sync asks for an automatic review"
    );

    assert_eq!(s.review(Mode::Auto), 0);
    assert_eq!(s.status(), "done");
    assert_eq!(s.world().merges, 1);
    assert_eq!(
        s.world().pr.as_ref().map(|p| p.state.as_str()),
        Some("MERGED")
    );
    assert_eq!(s.count_comments("✅ merged #7 at c3d4e5f"), 1);
}

/// Step 6: the card is Done, so the sync deletes the worktree. super.engineering refuses the plain
/// delete because the branch has no upstream; the HEAD is the PR head, so the forced delete
/// runs (T-401).
pub fn cleanup(s: &Scene) {
    s.world().refuse_plain_delete = true;
    let (path, name) = s.world().worktree.clone().expect("a worktree");
    let r = s.pass();
    assert!(
        r.contains(&format!("worktrees {} (deleted)", s.card)),
        "{r}"
    );
    assert!(
        s.f.fake
            .calls()
            .iter()
            .any(|c| c.contains(&format!("worktree delete {ITEM_ID} --force"))),
        "the forced delete ran"
    );
    assert!(s.world().deleted);
    assert!(!std::path::Path::new(&path).exists());
    assert_eq!(s.count_comments(&format!("worktree {name} deleted")), 1);
    assert_eq!(s.worker().worktree_cleanup.as_deref(), Some("deleted"));
    assert!(s.agent_status().is_none(), "a done card shows no worker");
}
