//! The worker brief: `templates/worker-brief.md` filled from the card, its project, its
//! human comments and the repo's target branch (docs/BEHAVIOR.md, A.1.8). The identity
//! parts come from the environment; without a git name and email the commit-identity line
//! is left out.

use std::path::PathBuf;

use super::config::DEFAULT_COAUTHOR;
use super::discover::ProjectInfo;
use super::{Ctx, es};
use crate::domain::comment_route::{BRIEF_COMMENTS_CHARS, brief_comments};
use crate::domain::provider::Provider;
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
    /// The `Co-Authored-By` value; `None` (`KANBAN_COAUTHOR` unset) is Claude's default, and
    /// no trailer for the other CLIs.
    pub coauthor: Option<&'a str>,
    /// The CLI the worker runs on: its actor prefix, PR footer and trailer.
    pub provider: Provider,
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
        "actor_prefix" => input.provider.as_str().into(),
        "pr_footer" => pr_footer(input.provider).into(),
        "coauthor_step" => match coauthor(input) {
            Some(c) => format!(", with a message ending with `Co-Authored-By: {c}`"),
            None => String::new(),
        },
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

/// The line that ends a PR body.
fn pr_footer(provider: Provider) -> &'static str {
    match provider {
        Provider::Codex => "🤖 Generated with Codex",
        Provider::Gemini => "🤖 Generated with Gemini CLI",
        _ => "🤖 Generated with [Claude Code](https://claude.com/claude-code)",
    }
}

/// The trailer value: the configured one, else Claude's default for Claude, else none.
fn coauthor<'a>(input: &BriefInput<'a>) -> Option<&'a str> {
    match (input.coauthor, input.provider) {
        (Some(c), _) => Some(c),
        (None, Provider::Claude) => Some(DEFAULT_COAUTHOR),
        (None, _) => None,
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
pub fn write(
    ctx: &Ctx,
    project: &ProjectInfo,
    card: &tasks::Task,
    provider: Provider,
) -> Result<PathBuf, String> {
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
        coauthor: cfg.coauthor.as_deref(),
        provider,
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
#[path = "brief_tests.rs"]
mod tests;
