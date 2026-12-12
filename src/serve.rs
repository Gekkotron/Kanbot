//! `kanbot serve`: open the database, start the history tail and serve the board.

use std::sync::Arc;
use std::time::Duration;

use crate::api::{ApiConfig, AppState, router, split_list};
use crate::autopilot::runner::{AutopilotHooks, Runner};
use crate::autopilot::{AutopilotConfig, Ctx, SeCache};
use crate::config::{Config, env_var};
use crate::domain::provider::Provider;
use crate::ext::usage::{ClaudeUsage, UsageSource};
use crate::ext::usage_codex::CodexUsage;
use crate::ext::usage_gemini::GeminiUsage;
use crate::ext::{Cmd, SystemCmd};
use crate::hooks::{Combined, Hooks};
use crate::live::Tail;
use crate::phone::{PhoneAccess, addr as phone_addr};
use crate::review::ReviewConfig;
use crate::review::hooks::ReviewHooks;
use crate::review::queue::ReviewService;
use crate::store::settings as store_settings;
use crate::store::{OpenMode, Store, import};
use crate::usage::UsageGate;
use crate::usage_gates::{Snapshot, UsageGates};

pub const DEFAULT_HOST: &str = "127.0.0.1";
pub const DEFAULT_PORT: u16 = 7777;
const DEFAULT_QUIET_ACTORS: &str = "plan-import,maintenance";

/// The address to listen on: the flag, else `KANBAN_HOST` / `KANBAN_PORT`, else
/// `127.0.0.1:7777`.
pub fn listen_addr(
    host: Option<&str>,
    port: Option<u16>,
    env: impl Fn(&str) -> Option<String>,
) -> Result<String, String> {
    let host = host
        .map(String::from)
        .or_else(|| env("KANBAN_HOST"))
        .unwrap_or_else(|| DEFAULT_HOST.into());
    let port = match (port, env("KANBAN_PORT")) {
        (Some(p), _) => p,
        (None, Some(raw)) => raw
            .parse()
            .map_err(|_| format!("KANBAN_PORT is not a port number: {raw}"))?,
        (None, None) => DEFAULT_PORT,
    };
    Ok(if host.contains(':') {
        format!("[{host}]:{port}")
    } else {
        format!("{host}:{port}")
    })
}

/// The history tail's poll interval in seconds (`KANBAN_EVENTS_INTERVAL`, default 1).
pub fn events_interval(raw: Option<&str>) -> Duration {
    let secs = raw
        .and_then(|s| s.parse::<f64>().ok())
        .filter(|s| s.is_finite() && *s > 0.0)
        .unwrap_or(1.0);
    Duration::from_secs_f64(secs)
}

/// The board's URL as workers should call it: the address it listens on, with a wildcard
/// host replaced by the loopback one.
pub fn board_url_for(addr: &str) -> String {
    let addr = addr
        .replace("0.0.0.0", "127.0.0.1")
        .replace("[::]", "127.0.0.1");
    format!("http://{addr}")
}

/// Run the board until Ctrl-C.
pub async fn run(config: Config, addr: String) -> Result<(), String> {
    let store = Store::open(&config.db_path, OpenMode::Create).map_err(|e| e.to_string())?;
    match import::import_json_state(&store, &config.data_dir) {
        Ok(report) => tracing::info!("worker import: {report:?}"),
        Err(e) => return Err(format!("worker import failed: {e}")),
    }
    let state = AppState::new(
        store.clone(),
        ApiConfig::from_env(&config).with_listen_addr(&addr),
    );
    let mut autopilot_cfg = AutopilotConfig::from_env(&config.data_dir);
    if env_var("KANBAN_URL").is_none() {
        autopilot_cfg.board_url = board_url_for(&addr);
    }
    let mut review_cfg = ReviewConfig::from_env(&config.data_dir);
    if env_var("KANBAN_URL").is_none() {
        review_cfg.board_url = board_url_for(&addr);
    }
    let log_dir = review_cfg.log_dir.clone();
    let cmd: Arc<dyn Cmd> = Arc::new(SystemCmd);
    let gates = usage_gates(&cmd, &config, &store, &state);
    let state = state.with_usage(gates);
    let review = ReviewService::new(
        store.clone(),
        Arc::clone(&cmd),
        state.hub.clone(),
        review_cfg,
        config.attachments_dir.clone(),
        state.load.clone(),
        state.usage.clone(),
    );
    let review_hooks: Arc<dyn Hooks> = Arc::new(ReviewHooks::new(Arc::clone(&review)));
    let runner = Runner::standard(Ctx {
        store: store.clone(),
        cmd,
        cfg: Arc::new(autopilot_cfg),
        hub: state.hub.clone(),
        hooks: Arc::clone(&review_hooks),
        att_dir: config.attachments_dir.clone(),
        se_cache: Arc::new(SeCache::default()),
        backoff: Arc::default(),
        cleanup_retry: Arc::default(),
        forced: Arc::default(),
        provider_holds: Arc::default(),
        awake: Arc::default(),
        load: state.load.clone(),
        usage: state.usage.clone(),
    });
    let hooks = Combined {
        review: review_hooks,
        dispatcher: Arc::new(AutopilotHooks::new(Arc::clone(&runner))),
    };
    let state = state
        .with_hooks(Arc::new(hooks))
        .with_autopilot(Arc::clone(&runner))
        .with_review(Arc::clone(&review))
        .with_phone(Arc::new(PhoneAccess::new(&addr, phone_addr::system())));
    let quiet = split_list(
        &std::env::var("KANBAN_EVENTS_QUIET_ACTORS")
            .unwrap_or_else(|_| DEFAULT_QUIET_ACTORS.into()),
    );
    let tail = Tail::new(&store, state.hub.clone(), Arc::clone(&state.hooks), quiet)
        .map_err(|e| e.to_string())?;
    let tail_task = tail.spawn(
        Arc::clone(&state.kick),
        events_interval(env_var("KANBAN_EVENTS_INTERVAL").as_deref()),
    );
    let listener = tokio::net::TcpListener::bind(&addr)
        .await
        .map_err(|e| format!("cannot listen on {addr}: {e}"))?;
    // Phone access left on starts its LAN listener; a failure only shows in Settings.
    let phone_state = state.clone();
    let restored =
        tokio::task::spawn_blocking(move || phone_state.phone.restore(&phone_state)).await;
    if let Ok(Err(e)) = restored {
        tracing::warn!("phone access: cannot read its settings: {e:?}");
    }
    let runner_task = tokio::spawn(Arc::clone(&runner).run());
    let review_task = tokio::spawn(crate::review::serve::run(review));
    let rotate_task = tokio::spawn(crate::logging::rotate::run(log_dir));
    let usage_task = tokio::spawn(usage_tick(state.usage.clone(), store.clone()));
    let update_task = tokio::spawn(update_tick(state.clone()));
    tracing::info!(
        "kanbot: board at http://{addr} (database {})",
        config.db_path.display()
    );
    let served = axum::serve(listener, router(state))
        .with_graceful_shutdown(async {
            let _ = tokio::signal::ctrl_c().await;
        })
        .await;
    runner.stop();
    runner_task.abort();
    review_task.abort();
    tail_task.abort();
    rotate_task.abort();
    usage_task.abort();
    update_task.abort();
    served.map_err(|e| e.to_string())
}

/// How often the usage gate looks whether a read is due (it reads at most every 5 min).
const USAGE_TICK: Duration = Duration::from_secs(60);

/// The gates of the three CLIs, each over its own source. Gemini's quota is per model, so
/// its source reads the worker model when the worker agent is Gemini.
fn usage_gates(
    cmd: &Arc<dyn Cmd>,
    config: &Config,
    store: &Store,
    state: &AppState,
) -> Arc<UsageGates> {
    let scratch = config.data_dir.clone();
    let model = store
        .read(store_settings::worker_settings)
        .ok()
        .filter(|w| w.provider == Provider::Gemini && !w.model.is_empty())
        .map(|w| w.model);
    let gate = |s: Arc<dyn UsageSource>, cli: &'static str| {
        Arc::new(UsageGate::new(s, state.hub.clone()).for_cli(cli))
    };
    Arc::new(UsageGates {
        claude: gate(
            Arc::new(ClaudeUsage::from_process(Arc::clone(cmd), scratch.clone())),
            "",
        ),
        codex: gate(
            Arc::new(CodexUsage::from_process(Arc::clone(cmd), scratch.clone())),
            "Codex",
        ),
        gemini: gate(
            Arc::new(GeminiUsage::from_process(Arc::clone(cmd), scratch, model)),
            "Gemini CLI",
        ),
    })
}

/// Keep the usage gates fresh while a rule is on or the board looks at them: each CLI in
/// use is read when due. The settings are read once per tick. The first tick comes after
/// [`USAGE_TICK`], not at start.
async fn usage_tick(gates: Arc<UsageGates>, store: Store) {
    let mut every = tokio::time::interval_at(tokio::time::Instant::now() + USAGE_TICK, USAGE_TICK);
    loop {
        every.tick().await;
        let (gates, store) = (gates.clone(), store.clone());
        let _ = tokio::task::spawn_blocking(move || match store.read(Snapshot::read) {
            Ok(snap) => gates.refresh(&snap),
            Err(e) => tracing::warn!("usage: settings unavailable: {e}"),
        })
        .await;
    }
}

/// How often the update tick runs: it fetches `origin/main` at most every 10 min and
/// starts an update only when `auto_update` is on, automation is not paused and the
/// board is idle.
const UPDATE_TICK: Duration = Duration::from_secs(60);

/// Keep the behind count fresh and update by itself when idle
/// (`crate::api::auto_tick`). The first tick comes after [`UPDATE_TICK`].
async fn update_tick(state: AppState) {
    let mut every =
        tokio::time::interval_at(tokio::time::Instant::now() + UPDATE_TICK, UPDATE_TICK);
    let mut last_why = String::new();
    loop {
        every.tick().await;
        let st = state.clone();
        let ran = tokio::task::spawn_blocking(move || {
            crate::api::auto_tick(&st, std::time::Instant::now())
        })
        .await;
        if let Ok(ran) = ran
            && let Some(why) = refusal_to_log(&mut last_why, ran)
        {
            tracing::debug!("update: not updating by itself: {why}");
        }
    }
}

/// A refusal is logged once per reason, not every minute; an update started clears the
/// last reason, so the same refusal after it is logged again.
fn refusal_to_log(last_why: &mut String, ran: Result<u32, String>) -> Option<String> {
    match ran {
        Ok(_) => {
            last_why.clear();
            None
        }
        Err(why) if why == *last_why => None,
        Err(why) => {
            last_why.clone_from(&why);
            Some(why)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_refusal_is_logged_once_until_an_update_starts() {
        let mut last = String::new();
        let busy = || Err::<u32, _>("a worker is running".to_string());
        assert_eq!(
            refusal_to_log(&mut last, busy()).as_deref(),
            Some("a worker is running")
        );
        assert_eq!(refusal_to_log(&mut last, busy()), None);
        assert_eq!(refusal_to_log(&mut last, Ok(4000)), None);
        assert_eq!(
            refusal_to_log(&mut last, busy()).as_deref(),
            Some("a worker is running")
        );
    }

    fn env(pairs: &'static [(&'static str, &'static str)]) -> impl Fn(&str) -> Option<String> {
        move |k| {
            pairs
                .iter()
                .find(|(n, _)| *n == k)
                .map(|(_, v)| v.to_string())
        }
    }

    #[test]
    fn defaults_to_localhost_7777() {
        assert_eq!(listen_addr(None, None, env(&[])).unwrap(), "127.0.0.1:7777");
    }

    #[test]
    fn flags_beat_the_environment() {
        let e = env(&[("KANBAN_HOST", "0.0.0.0"), ("KANBAN_PORT", "9000")]);
        assert_eq!(listen_addr(None, None, &e).unwrap(), "0.0.0.0:9000");
        assert_eq!(
            listen_addr(Some("10.0.0.2"), Some(7799), &e).unwrap(),
            "10.0.0.2:7799"
        );
    }

    #[test]
    fn ipv6_hosts_are_bracketed_and_bad_ports_refused() {
        assert_eq!(
            listen_addr(Some("::1"), Some(1), env(&[])).unwrap(),
            "[::1]:1"
        );
        let err = listen_addr(None, None, env(&[("KANBAN_PORT", "abc")])).unwrap_err();
        assert_eq!(err, "KANBAN_PORT is not a port number: abc");
    }

    #[test]
    fn board_url_uses_the_listen_address() {
        assert_eq!(board_url_for("127.0.0.1:7777"), "http://127.0.0.1:7777");
        assert_eq!(board_url_for("0.0.0.0:9000"), "http://127.0.0.1:9000");
        assert_eq!(board_url_for("[::]:9000"), "http://127.0.0.1:9000");
        assert_eq!(board_url_for("[::1]:9000"), "http://[::1]:9000");
    }

    #[test]
    fn events_interval_is_lenient() {
        assert_eq!(events_interval(None), Duration::from_secs(1));
        assert_eq!(events_interval(Some("0.25")), Duration::from_millis(250));
        assert_eq!(events_interval(Some("junk")), Duration::from_secs(1));
        assert_eq!(events_interval(Some("0")), Duration::from_secs(1));
    }
}
