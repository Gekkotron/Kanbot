//! The worker brief: `templates/worker-brief.md` filled from the card, its project, its
//! human comments and the repo's target branch (docs/BEHAVIOR.md, A.1.8). The identity
//! parts come from the environment; without a git name and email the commit-identity line
//! is left out.

use std::path::PathBuf;

use super::discover::ProjectInfo;
use super::{Ctx, es};
use crate::domain::comment_route::{BRIEF_COMMENTS_CHARS, brief_comments};
use crate::store::{history, tasks};

const TEMPLATE: &str = include_str!("../../templates/worker-brief.md");

/// What goes into a brief.
#[derive(Debug, Clone, Default)]
pub struct BriefInput<'a> {
    pub card_id: &'a str,
    pub project_name: &'a str,
    pub board_url: &'a str,
    pub board_id: &'a str,
    /// The project's goal; blank leaves the goal line out.
    pub goal: &'a str,
    pub title: &'a str,
    pub priority: &'a str,
    /// Blank: the card is not sized yet and the worker is asked to size it.
    pub size: &'a str,
    pub description: &'a str,
    /// Blank becomes "none given: define it in your plan".
    pub acceptance: &'a str,
    /// Absolute paths of the card's attachments.
    pub images: &'a [String],
    pub target: &'a str,
    pub git_name: Option<&'a str>,
    pub git_email: Option<&'a str>,
    pub coauthor: &'a str,
    pub gh_user: Option<&'a str>,
    /// The card's human comments, oldest first; the brief carries the newest ones.
    pub comments: &'a [String],
}

/// Placeholders whose line is dropped when they render empty.
const OPTIONAL: [&str; 4] = ["goal_line", "images_line", "comments_line", "identity_line"];

fn value(input: &BriefInput, key: &str) -> String {
    match key {
        "card_id" => input.card_id.into(),
        "project_name" => input.project_name.into(),
        "board_url" => input.board_url.into(),
        "board_id" => input.board_id.into(),
        "title" => input.title.into(),
        "priority" => input.priority.into(),
        "description" => input.description.into(),
        "size_line" if input.size.trim().is_empty() => format!(
            "Size: not set yet: size it in step 1 (S, M, L or XL) with PATCH /api/tasks/{} {{\"size\"}}.",
            input.card_id
        ),
        "size_line" => format!("Size: {}", input.size.trim()),
        "target" => input.target.into(),
        "coauthor" => input.coauthor.into(),
        "acceptance" if input.acceptance.trim().is_empty() => {
            "none given: define it in your plan".into()
        }
        "acceptance" => input.acceptance.into(),
        "goal_line" if input.goal.trim().is_empty() => String::new(),
        "goal_line" => format!(
            "Project goal: {} (keep the change in line with it)",
            input.goal.trim()
        ),
        "images_line" if input.images.is_empty() => String::new(),
        "images_line" => format!(
            "Images (open each with your Read tool):\n{}",
            input.images.join("\n")
        ),
        "comments_line" => comments_block(input),
        "identity_line" => match (input.git_name, input.git_email) {
            (Some(name), Some(email)) => format!(
                "   Commit as {name} <{email}>: `git -c user.name={name} -c user.email={email} commit`."
            ),
            _ => String::new(),
        },
        "gh_token" => input
            .gh_user
            .map(|u| format!(" with `GH_TOKEN=$(gh auth token --user {u})`"))
            .unwrap_or_default(),
        _ => String::new(),
    }
}

/// The human comments of the card: the newest in full while they fit
/// [`BRIEF_COMMENTS_CHARS`], and where to read the rest. Empty without comments.
fn comments_block(input: &BriefInput) -> String {
    if input.comments.is_empty() {
        return String::new();
    }
    let (kept, left_out) = brief_comments(input.comments, BRIEF_COMMENTS_CHARS);
    let mut out = format!(
        "Comments from the human on this card, oldest first (read the whole history with the \
         `kanban_get` MCP tool or GET {}/api/tasks/{}):",
        input.board_url, input.card_id
    );
    if left_out > 0 {
        out.push_str(&format!("\n({left_out} older comment(s) not shown)"));
    }
    for text in kept {
        out.push_str("\n---\n");
        out.push_str(text.trim_end());
    }
    out.push_str("\n---");
    out
}

/// Replace every `{{name}}` of `template` in one pass (values are never scanned again), and
/// drop a line that holds only an optional placeholder that came out empty.
fn fill(template: &str, input: &BriefInput) -> String {
    let mut out = String::with_capacity(template.len() + 512);
    for line in template.split_inclusive('\n') {
        let bare = line.trim_end_matches('\n');
        if let Some(key) = bare.strip_prefix("{{").and_then(|r| r.strip_suffix("}}"))
            && OPTIONAL.contains(&key)
        {
            let v = value(input, key);
            if v.is_empty() {
                continue;
            }
            out.push_str(&v);
            out.push_str(&line[bare.len()..]);
            continue;
        }
        let mut rest = line;
        while let Some(start) = rest.find("{{") {
            let Some(len) = rest[start + 2..].find("}}") else {
                break;
            };
            out.push_str(&rest[..start]);
            out.push_str(&value(input, &rest[start + 2..start + 2 + len]));
            rest = &rest[start + 2 + len + 2..];
        }
        out.push_str(rest);
    }
    out
}

/// The brief for one card.
pub fn render(input: &BriefInput) -> String {
    fill(TEMPLATE, input)
}

/// Write the brief to `<data dir>/briefs/<card>.md`.
pub fn write(ctx: &Ctx, project: &ProjectInfo, card: &tasks::Task) -> Result<PathBuf, String> {
    let images: Vec<String> = card.attachments.iter().map(|a| a.path.clone()).collect();
    let comments: Vec<String> = ctx
        .store
        .read(|c| history::human_comments(c, &card.id))
        .map_err(es)?
        .into_iter()
        .filter_map(|r| r.comment)
        .collect();
    let cfg = &ctx.cfg;
    let text = render(&BriefInput {
        card_id: &card.id,
        project_name: &project.name,
        board_url: &cfg.board_url,
        board_id: &project.id,
        goal: &project.goal,
        title: &card.title,
        priority: &card.priority,
        size: &card.size,
        description: &card.description,
        acceptance: &card.acceptance,
        images: &images,
        target: &project.target,
        git_name: cfg.git_name.as_deref(),
        git_email: cfg.git_email.as_deref(),
        coauthor: &cfg.coauthor,
        gh_user: project.gh_user.as_deref(),
        comments: &comments,
    });
    let dir = cfg.data_dir.join("briefs");
    std::fs::create_dir_all(&dir).map_err(|e| format!("cannot write the brief: {e}"))?;
    let file = dir.join(format!("{}.md", card.id));
    std::fs::write(&file, text).map_err(|e| format!("cannot write the brief: {e}"))?;
    Ok(file)
}

#[cfg(test)]
mod tests {
    use super::*;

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
            coauthor: "Claude <noreply@anthropic.com>",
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
        assert!(b.contains("`git push -u origin <branch>` (the upstream must be set) and open a PR with `gh pr create"));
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
    fn the_template_has_no_home_paths_or_personal_names() {
        for bad in ["/Users/", "/home/", "Gekkotron"] {
            assert!(!TEMPLATE.contains(bad), "{bad}");
        }
    }
}
