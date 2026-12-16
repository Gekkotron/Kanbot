//! The HTTP API (docs/BEHAVIOR.md, B.2): one router file per area, assembled here around a
//! shared [`AppState`]. Store calls block, so handlers run them through
//! [`AppState::blocking`].

// Handlers are `pub` so the OpenAPI document can list them; their request types stay private.
#![allow(private_interfaces)]

mod actor;
mod agents;
mod attachments;
mod autopilot;
mod board;
mod connect;
mod errors;
mod guard;
mod lan;
mod openapi;
mod pages;
mod phone_access;
mod projects;
mod review;
mod review_followup;
mod review_usage;
mod settings;
mod settings_review;
mod sources;
mod stats;
mod system;
mod system_update;
mod task_extras;
mod tasks;
mod usage;
mod worker_log;
mod ws_route;

use std::path::PathBuf;
use std::sync::Arc;

use axum::Router;
use axum::routing::{get, post};
use serde_json::Value;
use tokio::sync::Notify;
use tower_http::cors::{Any, CorsLayer};

pub use actor::{ACTOR_HEADER, valid_actor};
pub use errors::{ApiError, ApiResult};
pub use guard::host_name;
pub use lan::lan_router;
pub use system_update::auto_tick;

use crate::autopilot::runner::Runner;
use crate::config::{Config, env_var};
use crate::ext::claude_auth::Lookup;
use crate::ext::{Cmd, SystemCmd};
use crate::hooks::{Hooks, NoHooks};
use crate::live::ws::Hub;
use crate::load::LoadGate;
use crate::mcp::connect::ConnectEnv;
use crate::phone::{PhoneAccess, addr as phone_addr};
use crate::review::queue::ReviewService;
use crate::selfupdate::{UpdateEnv, Updater};
use crate::store::DefaultProject;
use crate::store::Store;
use crate::usage_gates::UsageGates;

/// Settings the handlers read, resolved once at start-up.
#[derive(Debug, Clone)]
pub struct ApiConfig {
    /// `KANBAN_ACTOR`, default `user`.
    pub default_actor: String,
    /// Raw `KANBAN_MCP_HUMAN_ONLY`.
    pub human_only: Option<String>,
    /// `KANBAN_CORS_ORIGINS`, split.
    pub cors_origins: Vec<String>,
    /// Host names besides the loopback ones that requests may carry in `Host`: the listen
    /// host (`KANBAN_HOST` or `--host`) and the host of `KANBAN_URL`. A wildcard (`0.0.0.0`,
    /// `::`) lets any `Host` in.
    pub hosts: Vec<String>,
    pub attachments_dir: PathBuf,
    pub data_dir: PathBuf,
    pub db_path: PathBuf,
    pub default_project_id: String,
    pub version: &'static str,
    /// How `POST /api/projects/{id}/connect` writes entries: this binary, the board's URL.
    pub connect_env: ConnectEnv,
    /// Where `/api/system/claude-auth-*` looks for the `claude` binary.
    pub claude: Lookup,
    /// Claude Code's data dir, where the worker log reads session transcripts:
    /// `CLAUDE_CONFIG_DIR`, else `~/.claude`.
    pub claude_dir: Option<PathBuf>,
    /// Where `/api/system/update` takes a new build from and installs it.
    pub update: UpdateEnv,
}

impl ApiConfig {
    /// Also let in the host the board listens on (`addr` is `host:port` or `[v6]:port`).
    pub fn with_listen_addr(mut self, addr: &str) -> Self {
        let host = guard::host_name(addr);
        if !host.is_empty() && !self.hosts.contains(&host) {
            self.hosts.push(host);
        }
        self
    }

    /// Read the environment, with paths from `config`.
    pub fn from_env(config: &Config) -> Self {
        ApiConfig {
            default_actor: env_var("KANBAN_ACTOR").unwrap_or_else(|| "user".into()),
            human_only: std::env::var("KANBAN_MCP_HUMAN_ONLY").ok(),
            cors_origins: env_var("KANBAN_CORS_ORIGINS")
                .map(|raw| split_list(&raw))
                .unwrap_or_default(),
            hosts: env_var("KANBAN_HOST")
                .into_iter()
                .chain(env_var("KANBAN_URL").and_then(|u| guard::url_host(&u)))
                .collect(),
            attachments_dir: config.attachments_dir.clone(),
            data_dir: config.data_dir.clone(),
            db_path: config.db_path.clone(),
            default_project_id: DefaultProject::from_env().id,
            version: env!("CARGO_PKG_VERSION"),
            connect_env: ConnectEnv::from_process(),
            claude: Lookup::from_process(),
            claude_dir: crate::worklog::claude_dir(
                env_var,
                directories::BaseDirs::new().as_ref().map(|b| b.home_dir()),
            ),
            update: UpdateEnv::from_process(),
        }
    }

    /// Fixed settings for tests, with every directory under `dir`.
    pub fn for_tests(dir: &std::path::Path) -> Self {
        ApiConfig {
            default_actor: "user".into(),
            human_only: None,
            cors_origins: Vec::new(),
            hosts: Vec::new(),
            attachments_dir: dir.join("attachments"),
            data_dir: dir.to_path_buf(),
            db_path: dir.join("tasks.db"),
            default_project_id: "default".into(),
            version: env!("CARGO_PKG_VERSION"),
            connect_env: ConnectEnv {
                command: "/test/bin/kanbot".into(),
                board_url: "http://board.test".into(),
                home: None,
            },
            claude: Lookup::default(),
            claude_dir: Some(dir.join("claude")),
            update: UpdateEnv {
                exe: Some(dir.join("bin/kanbot")),
                ..UpdateEnv::default()
            },
        }
    }
}

/// A comma list, trimmed, without empty items.
pub fn split_list(raw: &str) -> Vec<String> {
    raw.split(',')
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(String::from)
        .collect()
}

/// Everything a handler needs. Cheap to clone.
#[derive(Clone)]
pub struct AppState {
    pub store: Store,
    pub hub: Hub,
    /// Wakes the history tail now instead of at its next poll.
    pub kick: Arc<Notify>,
    pub hooks: Arc<dyn Hooks>,
    pub cfg: Arc<ApiConfig>,
    /// The autopilot's runner; `None` when it was not started.
    pub autopilot: Option<Arc<Runner>>,
    /// The review queue; `None` when it was not started.
    pub review: Option<Arc<ReviewService>>,
    /// How the system routes run `claude` and the native pickers.
    pub cmd: Arc<dyn Cmd>,
    /// The self-update started from the board, and when this server started.
    pub updater: Arc<Updater>,
    /// The load hold shared by the dispatcher and the review queue (`crate::load`).
    pub load: Arc<LoadGate>,
    /// The usage gates (one per CLI) shared by the dispatcher and the review queue
    /// (`crate::usage`).
    pub usage: Arc<UsageGates>,
    /// Phone access: its switch, token and LAN listener (`crate::phone`).
    pub phone: Arc<PhoneAccess>,
    /// Whether this state serves the LAN listener (phone access) rather than loopback.
    pub lan: bool,
}

impl AppState {
    pub fn new(store: Store, cfg: ApiConfig) -> Self {
        let hub = Hub::new();
        AppState {
            store,
            load: Arc::new(LoadGate::system(hub.clone())),
            usage: UsageGates::off(),
            hub,
            kick: Arc::new(Notify::new()),
            hooks: Arc::new(NoHooks),
            cfg: Arc::new(cfg),
            autopilot: None,
            review: None,
            cmd: Arc::new(SystemCmd),
            updater: Arc::new(Updater::new(crate::domain::time::now_iso())),
            phone: Arc::new(PhoneAccess::new(
                &format!(
                    "{}:{}",
                    crate::serve::DEFAULT_HOST,
                    crate::serve::DEFAULT_PORT
                ),
                phone_addr::system(),
            )),
            lan: false,
        }
    }

    pub fn with_phone(mut self, phone: Arc<PhoneAccess>) -> Self {
        self.phone = phone;
        self
    }

    pub fn with_cmd(mut self, cmd: Arc<dyn Cmd>) -> Self {
        self.cmd = cmd;
        self
    }

    pub fn with_load(mut self, load: Arc<LoadGate>) -> Self {
        self.load = load;
        self
    }

    pub fn with_usage(mut self, usage: Arc<UsageGates>) -> Self {
        self.usage = usage;
        self
    }

    pub fn with_review(mut self, review: Arc<ReviewService>) -> Self {
        self.review = Some(review);
        self
    }

    pub fn with_autopilot(mut self, runner: Arc<Runner>) -> Self {
        self.autopilot = Some(runner);
        self
    }

    pub fn with_hooks(mut self, hooks: Arc<dyn Hooks>) -> Self {
        self.hooks = hooks;
        self
    }

    /// Run blocking store work off the async threads.
    pub async fn blocking<T, F>(&self, f: F) -> ApiResult<T>
    where
        T: Send + 'static,
        F: FnOnce(&AppState) -> ApiResult<T> + Send + 'static,
    {
        let state = self.clone();
        tokio::task::spawn_blocking(move || f(&state))
            .await
            .map_err(|e| {
                ApiError::status(
                    axum::http::StatusCode::INTERNAL_SERVER_ERROR,
                    format!("handler failed: {e}"),
                )
            })?
    }

    /// Let the history tail look at the database right away.
    pub fn kick(&self) {
        self.kick.notify_one();
    }

    /// Push a data-free message to every connected page.
    pub fn publish(&self, msg: Value) {
        self.hub.publish(msg);
    }

    /// Push the `task` message for a card (after a REST change the tail cannot see, like
    /// links or attachments).
    pub fn publish_task(&self, task_id: &str, project_id: &str, action: &str) {
        self.publish(serde_json::json!({
            "type": "task", "id": task_id, "project_id": project_id, "action": action
        }));
    }
}

/// The whole application, as the loopback listener serves it.
pub fn router(state: AppState) -> Router {
    let app = base_routes(&state).merge(phone_access::routes());
    finish(app, state)
}

/// Every route both listeners serve.
fn base_routes(state: &AppState) -> Router<AppState> {
    Router::new()
        .merge(pages::routes())
        .merge(board::routes())
        .merge(projects::routes())
        .merge(tasks::routes())
        .merge(task_extras::routes())
        .merge(attachments::routes())
        .merge(settings::routes())
        .merge(settings_review::routes())
        .merge(autopilot::routes())
        .merge(connect::routes())
        .merge(review::routes())
        .merge(review_followup::routes())
        .merge(review_usage::routes())
        .merge(sources::routes())
        .merge(stats::routes())
        .merge(system::routes())
        .merge(system_update::routes())
        .merge(usage::routes())
        .merge(worker_log::routes())
        .merge(crate::mcp::http::routes(state))
        .route("/openapi.json", get(openapi::document))
        .route("/ws", get(ws_route::ws_route))
        .route("/api/_kick", post(board::kick))
}

/// CORS when configured, the Host and Origin guard, and the state.
fn finish(mut app: Router<AppState>, state: AppState) -> Router {
    if !state.cfg.cors_origins.is_empty() {
        let origins: Vec<_> = state
            .cfg
            .cors_origins
            .iter()
            .filter_map(|o| o.trim_end_matches('/').parse().ok())
            .collect();
        app = app.layer(
            CorsLayer::new()
                .allow_origin(origins)
                .allow_methods(Any)
                .allow_headers(Any),
        );
    }
    app.layer(axum::middleware::from_fn_with_state(
        state.clone(),
        guard::guard,
    ))
    .with_state(state)
}

#[cfg(test)]
mod tests_autopilot;
#[cfg(test)]
mod tests_board;
#[cfg(test)]
mod tests_board_auto;
#[cfg(test)]
mod tests_comment_edit;
#[cfg(test)]
mod tests_connect;
#[cfg(test)]
mod tests_guard;
#[cfg(test)]
mod tests_load;
#[cfg(test)]
mod tests_misc;
#[cfg(test)]
mod tests_phone;
#[cfg(test)]
mod tests_phone_lan;
#[cfg(test)]
mod tests_projects;
#[cfg(test)]
mod tests_projects_launcher;
#[cfg(test)]
mod tests_review;
#[cfg(test)]
mod tests_review_budget;
#[cfg(test)]
mod tests_review_followup;
#[cfg(test)]
mod tests_review_ondemand;
#[cfg(test)]
mod tests_review_usage;
#[cfg(test)]
mod tests_settings_review;
#[cfg(test)]
mod tests_sources;
#[cfg(test)]
mod tests_sources_plan;
#[cfg(test)]
mod tests_start;
#[cfg(test)]
mod tests_static;
#[cfg(test)]
mod tests_stats;
#[cfg(test)]
mod tests_system;
#[cfg(test)]
mod tests_task_extras;
#[cfg(test)]
mod tests_tasks;
#[cfg(test)]
mod tests_update;
#[cfg(test)]
mod tests_usage;
#[cfg(test)]
mod tests_usage_gates;
#[cfg(test)]
mod tests_worker_log;
#[cfg(test)]
mod tests_worker_provider;
#[cfg(test)]
pub(crate) mod testutil;
