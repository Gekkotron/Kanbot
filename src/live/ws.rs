//! The WebSocket hub: push-only, no data in messages; pages reload through REST.
//!
//! First message `{"type":"hello"}`, inbound messages ignored. Each client has a queue of
//! [`QUEUE_MAX`] messages; a client whose queue overflows is dropped, as is one whose send
//! takes longer than [`SEND_TIMEOUT`].

use std::sync::{Arc, Mutex};
use std::time::Duration;

use axum::extract::ws::{CloseFrame, Message, WebSocket};
use serde_json::{Value, json};
use tokio::sync::mpsc;

pub const QUEUE_MAX: usize = 200;
pub const SEND_TIMEOUT: Duration = Duration::from_secs(2);
/// WebSocket close code for a policy violation (a refused Origin).
pub const CLOSE_POLICY: u16 = 1008;

/// Fans messages out to every connected page. Cheap to clone; `publish` never blocks and
/// works from any thread.
#[derive(Clone, Default)]
pub struct Hub {
    clients: Arc<Mutex<Vec<mpsc::Sender<Value>>>>,
}

impl Hub {
    pub fn new() -> Self {
        Self::default()
    }

    /// Queue `msg` for every client; a client with a full queue is dropped.
    pub fn publish(&self, msg: Value) {
        let Ok(mut clients) = self.clients.lock() else {
            return;
        };
        clients.retain(|tx| tx.try_send(msg.clone()).is_ok());
    }

    /// Register a client; messages published from now on arrive on the receiver.
    pub fn subscribe(&self) -> mpsc::Receiver<Value> {
        let (tx, rx) = mpsc::channel(QUEUE_MAX);
        if let Ok(mut clients) = self.clients.lock() {
            clients.push(tx);
        }
        rx
    }

    /// Connected clients (closed ones are pruned on the next publish).
    pub fn client_count(&self) -> usize {
        self.clients
            .lock()
            .map(|c| c.iter().filter(|tx| !tx.is_closed()).count())
            .unwrap_or(0)
    }
}

/// `scheme://host:port/path` to `host:port`, lowercased.
fn netloc(origin: &str) -> String {
    let rest = origin.split_once("://").map_or(origin, |(_, r)| r);
    let end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
    rest[..end].to_lowercase()
}

/// Whether a WebSocket upgrade may proceed: no Origin (not a browser), an Origin whose
/// host is the request's Host, or one listed in `KANBAN_CORS_ORIGINS` (`cors`).
pub fn origin_allowed(origin: Option<&str>, host: Option<&str>, cors: &[String]) -> bool {
    let Some(origin) = origin.filter(|o| !o.is_empty()) else {
        return true;
    };
    let host = host.unwrap_or("").to_lowercase();
    if !host.is_empty() && netloc(origin) == host {
        return true;
    }
    let origin = origin.trim_end_matches('/');
    cors.iter()
        .any(|o| !o.is_empty() && o.trim_end_matches('/') == origin)
}

/// Close a refused connection with code 1008.
pub async fn refuse(mut socket: WebSocket) {
    let frame = CloseFrame {
        code: CLOSE_POLICY,
        reason: "origin not allowed".into(),
    };
    let _ = socket.send(Message::Close(Some(frame))).await;
}

async fn send(socket: &mut WebSocket, msg: &Value) -> bool {
    let text = Message::Text(msg.to_string().into());
    matches!(
        tokio::time::timeout(SEND_TIMEOUT, socket.send(text)).await,
        Ok(Ok(()))
    )
}

/// Greet a client, then forward hub messages until either side goes away.
pub async fn serve_client(mut socket: WebSocket, hub: Hub) {
    if !send(&mut socket, &json!({"type": "hello"})).await {
        return;
    }
    let mut rx = hub.subscribe();
    loop {
        tokio::select! {
            msg = rx.recv() => {
                let Some(msg) = msg else { break };
                if !send(&mut socket, &msg).await {
                    break;
                }
            }
            inbound = socket.recv() => match inbound {
                Some(Ok(Message::Close(_))) | Some(Err(_)) | None => break,
                Some(Ok(_)) => {}
            },
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cors(list: &[&str]) -> Vec<String> {
        list.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn no_origin_is_fine() {
        assert!(origin_allowed(None, Some("127.0.0.1:7777"), &[]));
        assert!(origin_allowed(Some(""), None, &[]));
    }

    #[test]
    fn same_host_is_fine_case_insensitively() {
        let host = Some("Localhost:7777");
        assert!(origin_allowed(Some("http://localhost:7777"), host, &[]));
        assert!(origin_allowed(Some("https://LOCALHOST:7777/x"), host, &[]));
        assert!(!origin_allowed(Some("http://localhost:8888"), host, &[]));
        assert!(!origin_allowed(Some("http://evil.example"), None, &[]));
    }

    #[test]
    fn listed_origins_are_fine_ignoring_a_trailing_slash() {
        let list = cors(&["https://web.example", ""]);
        assert!(origin_allowed(
            Some("https://web.example/"),
            Some("a:1"),
            &list
        ));
        assert!(!origin_allowed(
            Some("https://other.example"),
            Some("a:1"),
            &list
        ));
    }

    #[test]
    fn publish_reaches_every_subscriber_in_order() {
        let hub = Hub::new();
        let (mut a, mut b) = (hub.subscribe(), hub.subscribe());
        hub.publish(json!({"n": 1}));
        hub.publish(json!({"n": 2}));
        for rx in [&mut a, &mut b] {
            assert_eq!(rx.try_recv().unwrap(), json!({"n": 1}));
            assert_eq!(rx.try_recv().unwrap(), json!({"n": 2}));
        }
        assert_eq!(hub.client_count(), 2);
    }

    #[test]
    fn a_stalled_client_is_dropped_and_others_are_not() {
        let hub = Hub::new();
        let mut healthy = hub.subscribe();
        let stalled = hub.subscribe();
        for i in 0..=QUEUE_MAX {
            hub.publish(json!({"n": i}));
            let _ = healthy.try_recv();
        }
        assert_eq!(hub.client_count(), 1);
        drop(stalled);
        hub.publish(json!({"n": "last"}));
        assert_eq!(healthy.try_recv().unwrap(), json!({"n": "last"}));
    }

    #[test]
    fn a_closed_client_is_pruned() {
        let hub = Hub::new();
        drop(hub.subscribe());
        assert_eq!(hub.client_count(), 0);
        hub.publish(json!({}));
        assert_eq!(hub.clients.lock().unwrap().len(), 0);
    }
}
