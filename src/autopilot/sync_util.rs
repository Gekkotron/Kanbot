//! Small helpers of the sync pass: a one-line clip of an error and the desktop notification.

use super::Ctx;

/// `text` on one line, cut to `max` characters (with `…` when cut).
pub(super) fn clip(text: &str, max: usize) -> String {
    let line = text.split_whitespace().collect::<Vec<_>>().join(" ");
    match line.char_indices().nth(max) {
        Some((at, _)) => format!("{}…", &line[..at]),
        None => line,
    }
}

/// A best-effort desktop notification.
pub(super) fn notify(ctx: &Ctx, msg: &str) {
    let script = format!("display notification \"{msg}\" with title \"Kanban\"");
    let spec = crate::ext::CmdSpec::new("osascript")
        .args(["-e", &script])
        .env("PATH", ctx.cfg.tool_path())
        .timeout(crate::ext::se::AGENT_TIMEOUT);
    if let Err(e) = ctx.cmd.run(&spec) {
        tracing::debug!("sync: notify failed: {e}");
    }
}
