//! Starting an agent in a worktree and the model catalog (docs/BEHAVIOR.md, A.2 and A.4).

use serde_json::Value;

use super::se::{AGENT_TIMEOUT, Se, WORKTREE_TIMEOUT};
use crate::domain::model_id;
use crate::domain::provider::Provider;

/// Whether a failed launch says the provider cannot run in super.engineering: it is off for
/// the workspace or its CLI is not installed (`provider '<p>' is not enabled for this
/// workspace`). The provider must be named, so another tool's "is not installed" is not
/// taken for it. Like [`super::se_errors::is_refusal`], no card can start on that provider
/// until it is fixed.
pub fn provider_refusal(error: &str) -> bool {
    error.contains("provider '")
        && ["is not enabled for this workspace", "is not installed"]
            .iter()
            .any(|w| error.contains(w))
}

impl Se<'_> {
    /// Step two: start the agent in an existing worktree: `se layout run tabs --worktree
    /// <path> --provider <provider> [--model <m>] --label <l> --prompt <brief text> --output
    /// json`. Without a model the provider picks its default; a model is first mapped to an
    /// id of the provider's catalog ([`model_id::resolve`]), or passed as is when `se` lists
    /// no catalog for the provider (Gemini). Its `--from-file` takes a
    /// JSON-lines layout, not a prompt.
    pub fn layout_run_tabs(
        &self,
        worktree: &str,
        provider: Provider,
        model: Option<&str>,
        label: &str,
        prompt: &str,
    ) -> Result<Value, String> {
        let model = model.and_then(|m| self.catalog_model(m, label, provider));
        let model = model.as_deref();
        let mut args = vec![
            "layout",
            "run",
            "tabs",
            "--worktree",
            worktree,
            "--provider",
            provider.as_str(),
        ];
        if let Some(m) = model {
            args.extend(["--model", m]);
        }
        args.extend(["--label", label, "--prompt", prompt]);
        let reply = self.exec(&args, &["--output", "json"], WORKTREE_TIMEOUT)?;
        match reply.json {
            Some(j) if reply.out.success() && j.is_object() => Ok(j),
            _ => Err(Self::failure(&args, &reply)),
        }
    }

    /// `model` as `se` accepts it for `provider`, read from `se chat providers --json`. A
    /// provider the catalog does not list keeps the model unchanged.
    fn catalog_model(&self, model: &str, label: &str, provider: Provider) -> Option<String> {
        let reply = self.exec(&["chat", "providers"], &["--json"], AGENT_TIMEOUT);
        let catalog = match reply {
            Ok(r) if r.out.success() => r
                .json
                .map(|j| model_id::provider_models(&j, provider.as_str())),
            _ => None,
        };
        let catalog = catalog.unwrap_or_default();
        let resolved = model_id::resolve(model, &catalog);
        if resolved.as_deref() != Some(model) {
            let to = resolved.as_deref().unwrap_or("the provider's default");
            tracing::warn!("dispatch: {label}: model {model} launched as {to}");
        }
        resolved
    }
}
