//! `orca`, the Orca command line (docs/superpowers/specs/2026-12-11-orca-launcher-design.md):
//! thin typed calls that build the exact command lines and read the `--json` answers. Every
//! answer is an envelope `{"ok": bool, "result": …}` or `{"ok": false, "error": {"code",
//! "message"}}`; a failure becomes the text [`super::orca_errors`] classifies.

use std::path::{Path, PathBuf};
use std::time::Duration;

use serde_json::Value;

use super::Cmd;
use super::cmd::{CmdOutput, CmdSpec};
use super::launcher::Created;
use super::orca_parse::{
    OrcaAgent, TerminalRow, agents, created_worktree, last_text, launched, models, not_ready,
    removed, terminals, whole,
};
use super::se::{AGENT_TIMEOUT, CREATE_TIMEOUT, WORKTREE_TIMEOUT, tool_path};
use super::se_errors::KILLED;
use crate::domain::model_id;
use crate::domain::provider::Provider;

/// The `--limit` of `orca worktree list`: every worktree, not Orca's first 200.
const LIST_LIMIT: &str = "100000";

/// What `orca` answered.
pub(super) struct Reply {
    pub out: CmdOutput,
    pub json: Option<Value>,
}

/// The `orca` binary, run through a [`Cmd`].
pub struct Orca<'a> {
    cmd: &'a dyn Cmd,
    bin: PathBuf,
}

impl<'a> Orca<'a> {
    pub fn new(cmd: &'a dyn Cmd, bin: &Path) -> Self {
        Orca {
            cmd,
            bin: bin.to_path_buf(),
        }
    }

    /// `orca <args> --json`, killed at `timeout`.
    pub(super) fn exec(&self, args: &[&str], timeout: Duration) -> Result<Reply, String> {
        let spec = CmdSpec::new(self.bin.as_os_str())
            .args(args.iter().chain(&["--json"]))
            .env("PATH", tool_path(&self.bin))
            .timeout(timeout);
        let out = self
            .cmd
            .run(&spec)
            .map_err(|e| format!("orca not runnable ({e})"))?;
        let json = serde_json::from_str(&out.stdout).ok();
        Ok(Reply { out, json })
    }

    /// A failed call's text: `orca <a> <b> failed (<exit>): [<code>] <message>`, the code
    /// and message from the answer's `error`; without one, its stderr or stdout; `orca <a>
    /// <b> failed (signal): timed out` when Kanbot killed it at its timeout.
    pub(super) fn failure(args: &[&str], reply: &Reply) -> String {
        let cmd = args[..2.min(args.len())].join(" ");
        if reply.out.timed_out {
            return format!("orca {cmd} failed {KILLED}");
        }
        let err = reply.json.as_ref().and_then(|j| j.get("error"));
        let field = |k: &str| {
            err.and_then(|e| e.get(k))
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
        };
        let sent = match err.and_then(|e| e.pointer("/data/requestSent")) {
            Some(Value::Bool(true)) => " (sent)",
            Some(Value::Bool(false)) => " (not sent)",
            _ => "",
        };
        let operation = err
            .and_then(|e| e.pointer("/data/operationId"))
            .and_then(Value::as_str)
            .filter(|id| {
                id.chars()
                    .all(|c| c.is_ascii_alphanumeric() || "-_.:".contains(c))
            })
            .map(|id| format!(" (operation {id})"))
            .unwrap_or_default();
        let raw = match (field("code"), field("message")) {
            (Some(c), m) => {
                let m: String = m.unwrap_or_default().chars().take(200).collect();
                format!("[{c}] {m}{operation}{sent}")
            }
            (None, Some(m)) => m.to_string(),
            (None, None) if !reply.out.stderr.trim().is_empty() => reply.out.stderr.clone(),
            (None, None) => reply.out.stdout.clone(),
        };
        let detail = if raw.starts_with('[') {
            raw.trim().to_string()
        } else {
            raw.trim().chars().take(200).collect()
        };
        let code = reply
            .out
            .code
            .map_or("signal".to_string(), |c| c.to_string());
        format!("orca {cmd} failed ({code}): {detail}")
    }

    /// A call whose answer must say `"ok": true`: its `result` (`null` when it has none).
    pub(super) fn call(&self, args: &[&str], timeout: Duration) -> Result<Value, String> {
        let reply = self.exec(args, timeout)?;
        let ok = reply.json.as_ref().and_then(|j| j.get("ok")) == Some(&Value::Bool(true));
        if reply.out.success() && ok {
            let json = reply.json.unwrap_or_default();
            return Ok(json.get("result").cloned().unwrap_or(Value::Null));
        }
        Err(Self::failure(args, &reply))
    }

    /// Like [`Orca::call`], but an answer with one of the error codes `none` is `Ok(None)`.
    pub(super) fn call_or_none(
        &self,
        args: &[&str],
        none: &[&str],
        timeout: Duration,
    ) -> Result<Option<Value>, String> {
        match self.call(args, timeout) {
            Ok(v) => Ok(Some(v)),
            Err(e) if super::orca_errors::code(&e).is_some_and(|c| none.contains(&c)) => Ok(None),
            Err(e) => Err(e),
        }
    }

    /// `orca status --json`: fails unless the runtime is reachable and ready. The command
    /// answers `"ok": true` even when the app is closed, so the result decides.
    pub fn status(&self) -> Result<(), String> {
        let result = self.call(&["status"], AGENT_TIMEOUT)?;
        match not_ready(&result) {
            None => Ok(()),
            Some(state) => Err(format!(
                "orca status failed (0): [runtime_unavailable] Orca is not reachable (runtime \
                 {state})"
            )),
        }
    }

    /// `orca repo list --json` and `orca worktree list --limit <LIST_LIMIT> --json` (Orca
    /// lists 200 worktrees by default). A list Orca says it cut short is an error: a pass
    /// never decides on a partial inventory.
    pub fn lists(&self, timeout: Duration) -> Result<(Value, Value), String> {
        let repos = self.call(&["repo", "list"], timeout)?;
        whole(&repos, "repos").map_err(|w| format!("orca repo list failed (0): {w}"))?;
        let args = ["worktree", "list", "--limit", LIST_LIMIT];
        let worktrees = self.call(&args, timeout)?;
        whole(&worktrees, "worktrees")
            .map_err(|w| format!("orca worktree list failed (0): {w}"))?;
        Ok((repos, worktrees))
    }

    /// `orca agent list --worktree path:<worktree> --json`; `None` when Orca has no such
    /// worktree.
    pub fn agent_list(&self, worktree: &str) -> Result<Option<Vec<OrcaAgent>>, String> {
        let sel = format!("path:{worktree}");
        let args = ["agent", "list", "--worktree", &sel];
        Ok(self
            .call_or_none(&args, &["selector_not_found"], AGENT_TIMEOUT)?
            .map(|r| agents(&r)))
    }

    /// `orca agent read --id <id> --limit 5 --json`: the newest message when the agent wrote
    /// it. A few entries, as the newest may be a tool call. `None` for an agent Orca no
    /// longer knows or has no transcript of.
    pub fn agent_read(&self, id: &str) -> Result<Option<String>, String> {
        let args = ["agent", "read", "--id", id, "--limit", "5"];
        let none = ["agent_unknown", "agent_no_transcript"];
        Ok(self
            .call_or_none(&args, &none, AGENT_TIMEOUT)?
            .and_then(|r| last_text(&r)))
    }

    /// `orca agent send --id <id> --text <text> --json`; `false` when the agent cannot take
    /// it: Orca no longer knows it, or it runs in a terminal (Orca sends only to chats).
    pub fn agent_send(&self, id: &str, text: &str) -> Result<bool, String> {
        let args = ["agent", "send", "--id", id, "--text", text];
        let none = ["agent_unknown", "agent_terminal_unsupported"];
        Ok(self.call_or_none(&args, &none, AGENT_TIMEOUT)?.is_some())
    }

    /// `orca worktree create --repo id:<repo> --name <name> --branch <name> --comment
    /// <label> --setup skip --no-parent --json`: a blank worktree, its branch named exactly,
    /// no setup hooks, not filed under whatever worktree Kanbot runs in.
    pub fn worktree_create(&self, repo: &str, label: &str, name: &str) -> Result<Created, String> {
        let repo = format!("id:{repo}");
        let args = [
            "worktree",
            "create",
            "--repo",
            &repo,
            "--name",
            name,
            "--branch",
            name,
            "--comment",
            label,
            "--setup",
            "skip",
            "--no-parent",
        ];
        self.call(&args, CREATE_TIMEOUT)
            .map(|r| created_worktree(&r))
    }

    /// `orca agent launch --agent <provider> --worktree path:<worktree> [--model <m>] --prompt
    /// <prompt> [--retry-launch <operation>] --json`, as a chat or a terminal per the
    /// person's Orca setting. A model is first mapped to an id of `orca agent models --agent
    /// <provider>` ([`model_id::resolve`]). `retry` is the operation id of an earlier launch
    /// whose reply was lost: Orca then replays that launch's outcome instead of starting
    /// another agent.
    pub fn agent_launch(
        &self,
        worktree: &str,
        provider: Provider,
        model: Option<&str>,
        label: &str,
        prompt: &str,
        retry: Option<&str>,
    ) -> Result<Created, String> {
        let model = model.and_then(|m| self.catalog_model(provider, m, label));
        let sel = format!("path:{worktree}");
        let agent = provider.as_str();
        let mut args = vec!["agent", "launch", "--agent", agent, "--worktree", &sel];
        if let Some(m) = model.as_deref() {
            args.extend(["--model", m]);
        }
        args.extend(["--prompt", prompt]);
        if let Some(op) = retry {
            args.extend(["--retry-launch", op]);
        }
        self.call(&args, WORKTREE_TIMEOUT).map(|r| launched(&r))
    }

    /// `model` as Orca accepts it for `provider`: `orca agent models --agent <provider> --json`.
    fn catalog_model(&self, provider: Provider, model: &str, label: &str) -> Option<String> {
        let args = ["agent", "models", "--agent", provider.as_str()];
        let catalog = self
            .call(&args, AGENT_TIMEOUT)
            .map(|r| models(&r))
            .unwrap_or_default();
        let resolved = model_id::resolve(model, &catalog);
        if resolved.as_deref() != Some(model) {
            let to = resolved.as_deref().unwrap_or("the provider's default");
            tracing::warn!("dispatch: {label}: model {model} launched as {to}");
        }
        resolved
    }

    /// `orca worktree rm --worktree id:<id> [--force] --json`. The answer's `removed` decides:
    /// Orca can answer `ok` (and exit 1) yet keep a checkout at the path.
    pub fn worktree_rm(&self, id: &str, force: bool) -> Result<(), String> {
        let sel = format!("id:{id}");
        let mut args = vec!["worktree", "rm", "--worktree", &sel];
        if force {
            args.push("--force");
        }
        let reply = self.exec(&args, WORKTREE_TIMEOUT)?;
        let json = reply.json.as_ref();
        let ok = json.and_then(|j| j.get("ok")) == Some(&Value::Bool(true));
        if !ok || reply.out.timed_out {
            return Err(Self::failure(&args, &reply));
        }
        let result = json.and_then(|j| j.get("result")).unwrap_or(&Value::Null);
        removed(result).map_err(|why| {
            let code = reply.out.code.map_or("signal".into(), |c| c.to_string());
            format!("orca worktree rm failed ({code}): {why}")
        })
    }

    /// `orca terminal close --worktree <selector> --all --json`: stops every terminal of the
    /// worktree and its agents, pinned tabs too, keeps its files. The CLI cannot put a
    /// workspace to sleep.
    pub fn terminals_close(&self, selector: &str) -> Result<(), String> {
        let args = ["terminal", "close", "--worktree", selector, "--all"];
        self.call(&args, WORKTREE_TIMEOUT).map(|_| ())
    }

    /// The live terminals of `worktree`: `orca terminal list --worktree path:<worktree>
    /// --limit 1000 --json`. A list Orca says it cut short is an error (`[list_truncated]`), as
    /// in [`Orca::lists`]: an old agent's terminal past the last row would be left running, so
    /// the relaunch closes the whole worktree instead.
    pub fn terminal_list(&self, worktree: &str) -> Result<Vec<TerminalRow>, String> {
        let sel = format!("path:{worktree}");
        let args = ["terminal", "list", "--worktree", &sel, "--limit", "1000"];
        let r = self.call(&args, AGENT_TIMEOUT)?;
        whole(&r, "terminals").map_err(|w| format!("orca terminal list failed (0): {w}"))?;
        Ok(terminals(&r))
    }

    /// `orca terminal close --terminal <handle> --json`: that one pane, not its tab nor the
    /// worktree's other terminals. A terminal that already ended counts as closed. Orca
    /// refuses a pane whose tab is pinned (`terminal_tab_pinned`) and has no force flag for
    /// it; only [`Orca::terminals_close`] closes such a tab.
    pub fn terminal_close(&self, handle: &str) -> Result<(), String> {
        let args = ["terminal", "close", "--terminal", handle];
        let gone = [
            "terminal_not_found",
            "terminal_handle_stale",
            "terminal_gone",
        ];
        self.call_or_none(&args, &gone, WORKTREE_TIMEOUT)
            .map(|_| ())
    }
}

#[cfg(test)]
#[path = "orca_tests.rs"]
mod tests;
