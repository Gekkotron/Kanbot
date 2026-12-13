//! `GET /ws`: the live feed's upgrade (docs/BEHAVIOR.md, B.2.5), with its Origin check. On
//! the LAN listener a client also ends when its token stops being valid.

use axum::extract::{Extension, State, WebSocketUpgrade};
use axum::http::{HeaderMap, header};
use axum::response::Response;
use tokio::sync::watch;

use super::AppState;
use super::lan::Revocation;
use crate::live::ws::{self, origin_allowed};

/// What ends a client when its token stops being valid (phone access turned off, or
/// Disconnect phones): on the LAN listener the receiver the gate took before it checked the
/// token, else a fresh one, so a socket the gate did not mark still ends on the next
/// revoke. `None` on loopback.
pub(super) fn revocation_of(
    state: &AppState,
    gate: Option<Revocation>,
) -> Option<watch::Receiver<u64>> {
    gate.map(|Revocation(closed)| closed)
        .or_else(|| state.lan.then(|| state.phone.closed()))
}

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
    let closed = revocation_of(&state, revocation.map(|Extension(r)| r));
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
