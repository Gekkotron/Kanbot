//! `kanbot serve`: open the database, start the history tail and serve the board.

use std::sync::Arc;
use std::time::Duration;

use crate::api::{ApiConfig, AppState, router, split_list};
use crate::config::{Config, env_var};
use crate::live::Tail;
use crate::store::{OpenMode, Store, import};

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

/// Run the board until Ctrl-C.
pub async fn run(config: Config, addr: String) -> Result<(), String> {
    let store = Store::open(&config.db_path, OpenMode::Create).map_err(|e| e.to_string())?;
    match import::import_json_state(&store, &config.data_dir) {
        Ok(report) => tracing::info!("worker import: {report:?}"),
        Err(e) => return Err(format!("worker import failed: {e}")),
    }
    let state = AppState::new(store.clone(), ApiConfig::from_env(&config));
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
    eprintln!(
        "kanbot: board at http://{addr} (database {})",
        config.db_path.display()
    );
    let served = axum::serve(listener, router(state))
        .with_graceful_shutdown(async {
            let _ = tokio::signal::ctrl_c().await;
        })
        .await;
    tail_task.abort();
    served.map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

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
    fn events_interval_is_lenient() {
        assert_eq!(events_interval(None), Duration::from_secs(1));
        assert_eq!(events_interval(Some("0.25")), Duration::from_millis(250));
        assert_eq!(events_interval(Some("junk")), Duration::from_secs(1));
        assert_eq!(events_interval(Some("0")), Duration::from_secs(1));
    }
}
