//! `/mcp`: the same tools over streamable HTTP, on the board's own store.

use std::sync::Arc;

use axum::Router;
use axum::body::Body;
use axum::extract::Request;
use axum::response::Response;
use axum::routing::any;
use rmcp::transport::streamable_http_server::session::local::LocalSessionManager;
use rmcp::transport::streamable_http_server::{StreamableHttpServerConfig, StreamableHttpService};

use super::handler::{HTTP_ACTOR, KanbanServer};
use super::{Core, Settings};
use crate::api::{ApiConfig, AppState};

/// The `/mcp` route with settings from the environment.
pub fn routes(state: &AppState) -> Router<AppState> {
    routes_with(state, settings(&state.cfg, Settings::from_env()))
}

/// Settings for the board's own `/mcp`: the board's human-only list and default project.
pub fn settings(cfg: &ApiConfig, mut env: Settings) -> Settings {
    env.actor = HTTP_ACTOR.into();
    env.human_only = cfg.human_only.clone();
    env.default_project_id = cfg.default_project_id.clone();
    env
}

/// The `/mcp` route with explicit settings (tests).
pub fn routes_with(state: &AppState, settings: Settings) -> Router<AppState> {
    let notify = Arc::clone(&state.kick);
    let core = Arc::new(Core::new(
        state.store.clone(),
        &state.cfg.attachments_dir,
        settings,
        Arc::new(move || notify.notify_one()),
    ));
    // One answer per request, no sessions: the tools never push anything to the client.
    let config = StreamableHttpServerConfig::default()
        .with_legacy_session_mode(false)
        .with_json_response(true)
        .disable_allowed_hosts();
    let service = Arc::new(StreamableHttpService::new(
        move || Ok(KanbanServer::http(Arc::clone(&core))),
        Arc::new(LocalSessionManager::default()),
        config,
    ));
    Router::new().route(
        "/mcp",
        any(move |req: Request| {
            let service = Arc::clone(&service);
            async move { service.handle(req).await.map(Body::new) as Response }
        }),
    )
}
