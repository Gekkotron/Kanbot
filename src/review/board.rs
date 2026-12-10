//! The board as the review runner sees it: its REST API, acting as `agent:review`
//! (docs/BEHAVIOR.md, A.2.3). A hand-written HTTP/1.1 client over a plain socket, like the
//! stdio MCP's kick: no HTTP client crate and no TLS, so only `http://` URLs work.

use std::io::{Read, Write};
use std::net::{TcpStream, ToSocketAddrs};
use std::time::Duration;

use serde_json::{Value, json};

use crate::domain::actor::REVIEW_ACTOR;
use crate::domain::followup::FollowUp;
use crate::domain::review_usage::ReviewCall;

const TIMEOUT: Duration = Duration::from_secs(20);

/// What the runner needs from the board.
pub trait Board {
    /// `GET /api/tasks/{id}?history_limit=0`.
    fn task(&self, id: &str) -> Result<Value, String>;
    /// The project from `GET /api/projects`.
    fn project(&self, id: &str) -> Result<Value, String>;
    /// `POST /api/tasks/{id}/comment`. Errors are swallowed: a comment is never worth
    /// stopping the review for.
    fn comment(&self, id: &str, text: &str);
    /// `POST /api/tasks/{id}/move` with `expected_from`. `Ok(false)` when the board refuses
    /// (a 4xx: the card moved meanwhile); `Err` for anything else.
    fn move_to(
        &self,
        id: &str,
        to: &str,
        comment: &str,
        expected_from: &str,
    ) -> Result<bool, String>;
    /// `POST /api/tasks/{id}/review-usage` (Kanbot). Errors are swallowed like a comment's:
    /// the tokens are worth a log line, not a stopped review.
    fn review_usage(&self, id: &str, call: &ReviewCall);
    /// `POST /api/tasks/{id}/review-followup` (Kanbot, T-561): the follow-up card's id, and
    /// `false` when one was filed before for that PR.
    fn followup(&self, id: &str, req: &FollowUp) -> Result<(String, bool), String>;
}

/// `http://host[:port][/prefix]`.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Target {
    host: String,
    port: u16,
    prefix: String,
}

fn parse(base: &str) -> Option<Target> {
    let rest = base.strip_prefix("http://")?;
    let (authority, prefix) = match rest.find('/') {
        Some(i) => (&rest[..i], rest[i..].trim_end_matches('/')),
        None => (rest, ""),
    };
    let (host, port) = match authority.rsplit_once(':') {
        Some((h, p)) if p.parse::<u16>().is_ok() => (h, p.parse().ok()?),
        _ => (authority, 80),
    };
    (!host.is_empty()).then(|| Target {
        host: host.trim_matches(['[', ']']).to_string(),
        port,
        prefix: prefix.to_string(),
    })
}

/// The real board, over HTTP.
pub struct HttpBoard {
    target: Option<Target>,
}

impl HttpBoard {
    pub fn new(base_url: &str) -> Self {
        HttpBoard {
            target: parse(base_url.trim_end_matches('/')),
        }
    }

    /// Status code and parsed JSON body (`null` when empty).
    fn request(
        &self,
        method: &str,
        path: &str,
        body: Option<&Value>,
    ) -> Result<(u16, Value), String> {
        let t = self
            .target
            .as_ref()
            .ok_or("KANBAN_URL must be an http:// URL")?;
        let addr = (t.host.as_str(), t.port)
            .to_socket_addrs()
            .map_err(|e| e.to_string())?
            .next()
            .ok_or("no address for the board")?;
        let mut stream = TcpStream::connect_timeout(&addr, TIMEOUT).map_err(|e| e.to_string())?;
        stream
            .set_read_timeout(Some(TIMEOUT))
            .map_err(|e| e.to_string())?;
        stream
            .set_write_timeout(Some(TIMEOUT))
            .map_err(|e| e.to_string())?;
        let payload = body.map(Value::to_string).unwrap_or_default();
        let mut head = format!(
            "{method} {}{path} HTTP/1.1\r\nHost: {}:{}\r\nX-Kanban-Actor: {REVIEW_ACTOR}\r\nAccept: application/json\r\nConnection: close\r\n",
            t.prefix, t.host, t.port
        );
        if body.is_some() {
            head.push_str(&format!(
                "Content-Type: application/json\r\nContent-Length: {}\r\n",
                payload.len()
            ));
        }
        head.push_str("\r\n");
        stream
            .write_all(head.as_bytes())
            .and_then(|_| stream.write_all(payload.as_bytes()))
            .map_err(|e| e.to_string())?;
        let mut raw = Vec::new();
        stream.read_to_end(&mut raw).map_err(|e| e.to_string())?;
        parse_response(&raw)
    }
}

/// Split a `Connection: close` response into its status and JSON body.
fn parse_response(raw: &[u8]) -> Result<(u16, Value), String> {
    let split = raw
        .windows(4)
        .position(|w| w == b"\r\n\r\n")
        .ok_or("the board sent an incomplete answer")?;
    let head = String::from_utf8_lossy(&raw[..split]);
    let status = head
        .lines()
        .next()
        .and_then(|l| l.split_whitespace().nth(1))
        .and_then(|s| s.parse::<u16>().ok())
        .ok_or("the board sent no status")?;
    let chunked = head.lines().any(|l| {
        l.to_ascii_lowercase().starts_with("transfer-encoding:")
            && l.to_ascii_lowercase().contains("chunked")
    });
    let body = &raw[split + 4..];
    let body = if chunked {
        dechunk(body)?
    } else {
        body.to_vec()
    };
    if body.iter().all(u8::is_ascii_whitespace) {
        return Ok((status, Value::Null));
    }
    let value = serde_json::from_slice(&body)
        .unwrap_or_else(|_| Value::String(String::from_utf8_lossy(&body).into_owned()));
    Ok((status, value))
}

fn dechunk(mut rest: &[u8]) -> Result<Vec<u8>, String> {
    let mut out = Vec::new();
    loop {
        let eol = rest
            .windows(2)
            .position(|w| w == b"\r\n")
            .ok_or("bad chunked body")?;
        let size = std::str::from_utf8(&rest[..eol])
            .ok()
            .and_then(|s| usize::from_str_radix(s.split(';').next()?.trim(), 16).ok())
            .ok_or("bad chunk size")?;
        rest = &rest[eol + 2..];
        if size == 0 {
            return Ok(out);
        }
        if rest.len() < size + 2 {
            return Err("truncated chunked body".into());
        }
        out.extend_from_slice(&rest[..size]);
        rest = &rest[size + 2..];
    }
}

fn detail(body: &Value) -> String {
    body.get("detail")
        .map(|d| d.as_str().map_or_else(|| d.to_string(), String::from))
        .unwrap_or_else(|| body.to_string())
}

impl Board for HttpBoard {
    fn task(&self, id: &str) -> Result<Value, String> {
        let (code, body) =
            self.request("GET", &format!("/api/tasks/{id}?history_limit=0"), None)?;
        if code == 200 {
            Ok(body)
        } else {
            Err(format!(
                "board: GET task {id} gave {code}: {}",
                detail(&body)
            ))
        }
    }

    fn project(&self, id: &str) -> Result<Value, String> {
        let (code, body) = self.request("GET", "/api/projects", None)?;
        if code != 200 {
            return Err(format!("board: GET projects gave {code}"));
        }
        body.get("projects")
            .and_then(Value::as_array)
            .and_then(|ps| {
                ps.iter()
                    .find(|p| p.get("id").and_then(Value::as_str) == Some(id))
            })
            .cloned()
            .ok_or_else(|| format!("project {id} not found"))
    }

    fn comment(&self, id: &str, text: &str) {
        let body = json!({"text": text});
        match self.request("POST", &format!("/api/tasks/{id}/comment"), Some(&body)) {
            Ok((code, _)) if code < 300 => {}
            Ok((code, b)) => {
                tracing::warn!("review: could not comment on {id} ({code}): {}", detail(&b))
            }
            Err(e) => tracing::warn!("review: could not comment on {id}: {e}"),
        }
    }

    fn move_to(
        &self,
        id: &str,
        to: &str,
        comment: &str,
        expected_from: &str,
    ) -> Result<bool, String> {
        let body = json!({"to_status": to, "comment": comment, "expected_from": expected_from});
        let (code, b) = self.request("POST", &format!("/api/tasks/{id}/move"), Some(&body))?;
        match code {
            200..=299 => Ok(true),
            400..=499 => {
                tracing::warn!(
                    "review: move {id} {expected_from}->{to} refused: {}",
                    detail(&b)
                );
                Ok(false)
            }
            _ => Err(format!("board: move {id} gave {code}: {}", detail(&b))),
        }
    }

    fn review_usage(&self, id: &str, call: &ReviewCall) {
        let body = serde_json::to_value(call).unwrap_or_default();
        let path = format!("/api/tasks/{id}/review-usage");
        match self.request("POST", &path, Some(&body)) {
            Ok((code, _)) if code < 300 => {}
            Ok((code, b)) => tracing::warn!(
                "review: could not record the tokens of {id} ({code}): {}",
                detail(&b)
            ),
            Err(e) => tracing::warn!("review: could not record the tokens of {id}: {e}"),
        }
    }

    fn followup(&self, id: &str, req: &FollowUp) -> Result<(String, bool), String> {
        let body = serde_json::to_value(req).map_err(|e| e.to_string())?;
        let path = format!("/api/tasks/{id}/review-followup");
        let (code, b) = self.request("POST", &path, Some(&body))?;
        let card = b.get("id").and_then(Value::as_str).map(String::from);
        match (code, card) {
            (200 | 201, Some(card)) => Ok((card, code == 201)),
            _ => Err(format!(
                "board: follow-up of {id} gave {code}: {}",
                detail(&b)
            )),
        }
    }
}

#[cfg(test)]
#[path = "board_tests.rs"]
mod tests;
