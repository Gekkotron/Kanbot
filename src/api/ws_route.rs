//! `GET /ws`: the live feed's upgrade (docs/BEHAVIOR.md, B.2.5), with its Origin check. On
//! the LAN listener a client also ends when its token stops being valid.

use axum::extract::{Extension, State, WebSocketUpgrade};
use axum::http::{HeaderMap, header};
use axum::response::Response;

use super::AppState;
use super::lan::Revocation;
use crate::live::ws::{self, origin_allowed};

pub async fn ws_route(
    State(state): State<AppState>,
    headers: HeaderMap,
    revocation: Option<Extension<Revocation>>,
    upgrade: WebSocketUpgrade,
) -> Response {
    let text = |name| headers.get(name).and_then(|v| v.to_str().ok());
    let allowed = origin_allowed(
        text(header::ORIGIN),
        text(header::HOST),
        &state.cfg.cors_origins,
    );
    // On the LAN listener the gate passed the token and took the epoch receiver: a client
    // ends when its token stops being valid (phone access turned off, or Disconnect phones).
    let closed = revocation.map(|Extension(Revocation(closed))| closed);
    upgrade.on_upgrade(move |socket| async move {
        match (allowed, closed) {
            (false, _) => ws::refuse(socket).await,
            (true, None) => ws::serve_client(socket, state.hub).await,
            (true, Some(mut closed)) => {
                tokio::select! {
                    _ = ws::serve_client(socket, state.hub) => {}
                    _ = closed.changed() => {}
                }
            }
        }
    })
}
