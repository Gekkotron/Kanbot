//! The best-effort nudge `kanbot mcp` sends the board after a write (`POST /api/_kick`), so
//! agent changes show up at once instead of at the next history poll. Fire and forget: a
//! board that is not running, or any failure, is ignored.
//!
//! A hand-written HTTP/1.1 request over a plain socket keeps the stdio server small: no
//! HTTP client crate and no TLS. Only `http://` URLs are supported.

use std::io::{Read, Write};
use std::net::{TcpStream, ToSocketAddrs};
use std::time::Duration;

use super::Kick;

const TIMEOUT: Duration = Duration::from_millis(500);

/// A kick that does nothing (tests, or a board that cannot be reached).
pub fn none() -> Kick {
    std::sync::Arc::new(|| {})
}

/// A kick that posts to `{base_url}/api/_kick` from a short-lived thread.
pub fn http(base_url: &str) -> Kick {
    let target = parse(base_url);
    std::sync::Arc::new(move || {
        if let Some(t) = target.clone() {
            std::thread::spawn(move || {
                let _ = post(&t);
            });
        }
    })
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct Target {
    host: String,
    port: u16,
    path: String,
}

/// `http://host[:port][/prefix]` to where the request goes; anything else is `None`.
fn parse(base_url: &str) -> Option<Target> {
    let rest = base_url.strip_prefix("http://")?;
    let (authority, prefix) = match rest.find('/') {
        Some(i) => (&rest[..i], rest[i..].trim_end_matches('/')),
        None => (rest, ""),
    };
    let (host, port) = match authority.rsplit_once(':') {
        Some((h, p)) if p.parse::<u16>().is_ok() => (h.to_string(), p.parse().ok()?),
        _ => (authority.to_string(), 80),
    };
    if host.is_empty() {
        return None;
    }
    Some(Target {
        host: host.trim_matches(['[', ']']).to_string(),
        port,
        path: format!("{prefix}/api/_kick"),
    })
}

fn post(t: &Target) -> std::io::Result<()> {
    let addr = (t.host.as_str(), t.port)
        .to_socket_addrs()?
        .next()
        .ok_or_else(|| std::io::Error::other("no address"))?;
    let mut stream = TcpStream::connect_timeout(&addr, TIMEOUT)?;
    stream.set_write_timeout(Some(TIMEOUT))?;
    stream.set_read_timeout(Some(TIMEOUT))?;
    write!(
        stream,
        "POST {} HTTP/1.1\r\nHost: {}:{}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
        t.path, t.host, t.port
    )?;
    // Wait for the answer so the board has read the request before the socket closes.
    let mut sink = [0u8; 256];
    let _ = stream.read(&mut sink);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{BufRead, BufReader};
    use std::net::TcpListener;
    use std::sync::mpsc;

    #[test]
    fn parses_urls_with_and_without_port_and_prefix() {
        let t = |h: &str, p: u16, path: &str| {
            Some(Target {
                host: h.into(),
                port: p,
                path: path.into(),
            })
        };
        assert_eq!(
            parse("http://localhost:7777"),
            t("localhost", 7777, "/api/_kick")
        );
        assert_eq!(parse("http://board.lan"), t("board.lan", 80, "/api/_kick"));
        assert_eq!(parse("http://h:1/base/"), t("h", 1, "/base/api/_kick"));
        assert_eq!(parse("http://[::1]:9"), t("::1", 9, "/api/_kick"));
        assert_eq!(parse("https://x"), None);
        assert_eq!(parse("localhost:1"), None);
    }

    #[test]
    fn posts_to_the_kick_route() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let (tx, rx) = mpsc::channel();
        std::thread::spawn(move || {
            let (mut conn, _) = listener.accept().unwrap();
            let mut line = String::new();
            BufReader::new(conn.try_clone().unwrap())
                .read_line(&mut line)
                .unwrap();
            conn.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 0\r\n\r\n")
                .unwrap();
            tx.send(line).unwrap();
        });
        http(&format!("http://127.0.0.1:{port}"))();
        let line = rx.recv_timeout(Duration::from_secs(5)).unwrap();
        assert_eq!(line.trim(), "POST /api/_kick HTTP/1.1");
    }

    #[test]
    fn a_dead_board_is_ignored() {
        let port = TcpListener::bind("127.0.0.1:0")
            .unwrap()
            .local_addr()
            .unwrap()
            .port();
        http(&format!("http://127.0.0.1:{port}"))();
        http("not a url")();
    }
}
