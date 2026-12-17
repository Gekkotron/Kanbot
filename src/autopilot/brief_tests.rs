use super::*;
use crate::domain::provider::Provider;

fn input<'a>(images: &'a [String]) -> BriefInput<'a> {
    BriefInput {
        card_id: "T-012",
        project_name: "Demo",
        board_url: "http://127.0.0.1:7777",
        board_id: "demo",
        goal: "ship the thing",
        title: "Add {{target}} support",
        priority: "high",
        size: "M",
        description: "Do it.\nCarefully.",
        acceptance: "It works.",
        images,
        target: "main",
        git_name: Some("Bot Name"),
        git_email: Some("bot@example.test"),
        coauthor: Some("Claude <noreply@anthropic.com>"),
        provider: Provider::Claude,
        gh_user: Some("bot"),
        comments: &[],
    }
}

#[test]
fn fills_the_card_project_and_target() {
    let imgs = vec!["/att/a.png".to_string(), "/att/b.png".to_string()];
    let b = render(&input(&imgs));
    assert!(b.starts_with(
        "You are a worker on kanban card T-012 from the Demo board (http://127.0.0.1:7777, project `demo`).\n\
         Project goal: ship the thing (keep the change in line with it)\n"
    ));
    assert!(b.contains("`X-Kanban-Actor: claude:T-012`"));
    assert!(
        b.contains("Card title: Add {{target}} support\n"),
        "values are not re-scanned"
    );
    assert!(b.contains(
        "Priority: high\nSize: M\nDescription:\nDo it.\nCarefully.\nAcceptance:\nIt works.\n"
    ));
    assert!(b.contains("Images (open each with your Read tool):\n/att/a.png\n/att/b.png\n"));
    assert!(b.contains("POST /api/tasks/T-012/links {\"type\":\"pr\",\"value\":url}"));
    assert!(b.contains("check target_branch is main."));
    assert!(b.contains("`gh pr create --base main`"));
    assert!(b.contains("never push to main"));
    assert!(!b.contains("{{goal_line}}") && !b.contains("{{coauthor}}"));
}

#[test]
fn an_unsized_card_asks_the_worker_to_size_it() {
    let mut i = input(&[]);
    i.size = " ";
    let b = render(&i);
    assert!(b.contains(
        "Size: not set yet: size it in step 1 (S, M, L or XL) with PATCH /api/tasks/T-012 {\"size\"}.\n"
    ));
    assert!(
        b.contains("PATCH /api/tasks/T-012 {\"size\"};"),
        "listed in the board API"
    );
    assert!(b.contains("set the card's size if it has none"));
}

#[test]
fn identity_comes_from_the_variables() {
    let b = render(&input(&[]));
    assert!(b.contains("`Co-Authored-By: Claude <noreply@anthropic.com>`"));
    assert!(b.contains(
        "Commit as Bot Name <bot@example.test>: `git -c user.name=Bot Name -c user.email=bot@example.test commit`."
    ));
    assert!(b.contains(
        "`git push -u origin <branch>` with `GH_TOKEN=$(gh auth token --user bot)` (the upstream must be set) and open a PR"
    ));
}

#[test]
fn missing_identity_leaves_the_lines_out() {
    let mut i = input(&[]);
    i.git_name = None;
    i.gh_user = None;
    i.goal = "  ";
    i.acceptance = "";
    let b = render(&i);
    assert!(
        !b.contains("Commit as"),
        "no identity line without a git name"
    );
    assert!(b.contains(
        "`git push -u origin <branch>` (the upstream must be set) and open a PR with `gh pr create"
    ));
    assert!(!b.contains("GH_TOKEN"));
    assert!(!b.contains("Project goal"));
    assert!(!b.contains("Images"));
    assert!(b.contains("Acceptance:\nnone given: define it in your plan\n"));
    // the dropped optional lines leave no blank line behind
    assert!(b.contains("`demo`).\nWork only in this worktree"), "{b}");
}

#[test]
fn the_human_comments_come_after_the_acceptance_with_the_history_pointer() {
    let comments = vec![
        "first".to_string(),
        "new test results: 3 fail\n".to_string(),
    ];
    let mut i = input(&[]);
    i.comments = &comments;
    let b = render(&i);
    assert!(b.contains(
        "Acceptance:\nIt works.\nComments from the human on this card, oldest first (read the \
         whole history with the `kanban_get` MCP tool or GET http://127.0.0.1:7777/api/tasks/T-012):\n\
         ---\nfirst\n---\nnew test results: 3 fail\n---\n\n"
    ), "{b}");
    let many: Vec<String> = (0..4).map(|n| format!("{n}").repeat(2000)).collect();
    i.comments = &many;
    let b = render(&i);
    assert!(b.contains("(1 older comment(s) not shown)\n---\n111"));
    assert!(!b.contains(&"0".repeat(2000)));
}

#[test]
fn no_comments_leave_no_line() {
    let b = render(&input(&[]));
    assert!(!b.contains("Comments from the human"));
    assert!(b.contains("Acceptance:\nIt works.\n\nBoard API"), "{b}");
}

#[test]
fn the_brief_tells_the_worker_how_to_move_a_card_safely() {
    let b = render(&input(&[]));
    assert!(b.contains("`kanban_move` MCP tool"), "{b}");
    assert!(b.contains("`curl -sS --fail-with-body`"), "{b}");
    assert!(b.contains("read the card again"), "{b}");
    assert!(b.contains("never keep them in a shell variable"), "{b}");
}

#[test]
fn the_template_has_no_home_paths_or_personal_names() {
    for bad in ["/Users/", "/home/", "Gekkotron"] {
        assert!(!TEMPLATE.contains(bad), "{bad}");
    }
}

#[test]
fn codex_brief() {
    let mut i = input(&[]);
    i.provider = Provider::Codex;
    i.coauthor = None;
    let b = render(&i);
    assert!(b.contains("`X-Kanban-Actor: codex:T-012`"), "{b}");
    assert!(b.contains("`🤖 Generated with Codex`"), "{b}");
    assert!(!b.contains("Co-Authored-By"), "{b}");
    assert!(
        !b.contains("Claude Code") && !b.contains("claude.com"),
        "{b}"
    );
    assert!(b.contains("the repo's CLAUDE.md or AGENTS.md, the relevant docs"));
    assert!(!b.contains("{{coauthor_step}}") && !b.contains("{{pr_footer}}"));
    assert!(!b.contains("\n\n\n"), "no empty step left behind");
}

#[test]
fn gemini_brief_with_an_explicit_coauthor() {
    let mut i = input(&[]);
    i.provider = Provider::Gemini;
    i.coauthor = Some("Co <c@x.test>");
    let b = render(&i);
    assert!(b.contains("`X-Kanban-Actor: gemini:T-012`"));
    assert!(b.contains("`🤖 Generated with Gemini CLI`"));
    assert!(b.contains("`Co-Authored-By: Co <c@x.test>`"));
}

#[test]
fn claude_brief_unchanged() {
    let b = render(&input(&[]));
    assert!(b.contains("`🤖 Generated with [Claude Code](https://claude.com/claude-code)`"));
    assert!(b.contains("Commit your work, with a message ending with `Co-Authored-By: Claude <noreply@anthropic.com>`."));
    assert!(b.contains("Read the repo's CLAUDE.md or AGENTS.md, the relevant docs"));
    let mut none = input(&[]);
    none.coauthor = None;
    assert!(render(&none).contains("`Co-Authored-By: Claude <noreply@anthropic.com>`"));
}
