use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpListener;
use std::sync::mpsc;

use super::*;

/// Serve one canned answer per entry, in order, and report each request's text.
fn serve(answers: Vec<String>) -> (String, mpsc::Receiver<String>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://127.0.0.1:{}", listener.local_addr().unwrap().port());
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        for answer in answers {
            let (mut conn, _) = listener.accept().unwrap();
            let mut reader = BufReader::new(conn.try_clone().unwrap());
            let mut head = String::new();
            let mut len = 0;
            loop {
                let mut line = String::new();
                reader.read_line(&mut line).unwrap();
                if line == "\r\n" || line.is_empty() {
                    break;
                }
                if let Some(v) = line.to_ascii_lowercase().strip_prefix("content-length:") {
                    len = v.trim().parse().unwrap();
                }
                head.push_str(&line);
            }
            let mut body = vec![0u8; len];
            reader.read_exact(&mut body).unwrap();
            tx.send(format!("{head}\n{}", String::from_utf8(body).unwrap()))
                .unwrap();
            conn.write_all(answer.as_bytes()).unwrap();
        }
    });
    (url, rx)
}

fn json_answer(code: &str, body: &str) -> String {
    format!(
        "HTTP/1.1 {code}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    )
}

#[test]
fn urls_parse_with_port_and_prefix() {
    let t = |h: &str, p: u16, pre: &str| {
        Some(Target {
            host: h.into(),
            port: p,
            prefix: pre.into(),
        })
    };
    assert_eq!(parse("http://localhost:7777"), t("localhost", 7777, ""));
    assert_eq!(parse("http://b.lan/base/"), t("b.lan", 80, "/base"));
    assert_eq!(parse("http://[::1]:9"), t("::1", 9, ""));
    assert_eq!(parse("https://x"), None);
}

#[test]
fn task_and_project_reads_send_the_review_actor() {
    let (url, rx) = serve(vec![
        json_answer("200 OK", r#"{"id":"T-1","status":"testing"}"#),
        json_answer(
            "200 OK",
            r#"{"projects":[{"id":"a"},{"id":"b","auto_merge":true}]}"#,
        ),
        json_answer("200 OK", r#"{"projects":[]}"#),
    ]);
    let board = HttpBoard::new(&url);
    assert_eq!(board.task("T-1").unwrap()["status"], "testing");
    let first = rx.recv().unwrap();
    assert!(first.starts_with("GET /api/tasks/T-1?history_limit=0 HTTP/1.1"));
    assert!(first.contains("X-Kanban-Actor: agent:review"));
    assert_eq!(board.project("b").unwrap()["auto_merge"], true);
    assert_eq!(board.project("zz").unwrap_err(), "project zz not found");
}

#[test]
fn move_posts_expected_from_and_maps_status_codes() {
    let (url, rx) = serve(vec![
        json_answer("200 OK", r#"{"id":"T-1"}"#),
        json_answer("409 Conflict", r#"{"detail":"someone moved it"}"#),
        json_answer("500 Internal Server Error", r#"{"detail":"boom"}"#),
    ]);
    let board = HttpBoard::new(&url);
    assert_eq!(
        board.move_to("T-1", "done", "✅ merged #7 at abc1234", "testing"),
        Ok(true)
    );
    let req = rx.recv().unwrap();
    assert!(req.starts_with("POST /api/tasks/T-1/move HTTP/1.1"));
    let body: Value = serde_json::from_str(req.split_once("\n\n").unwrap().1).unwrap();
    assert_eq!(
        body,
        json!({"to_status":"done","comment":"✅ merged #7 at abc1234","expected_from":"testing"})
    );
    assert_eq!(board.move_to("T-1", "done", "c", "testing"), Ok(false));
    assert!(
        board
            .move_to("T-1", "done", "c", "testing")
            .unwrap_err()
            .contains("500")
    );
}

#[test]
fn comments_never_fail_and_chunked_bodies_decode() {
    let (url, rx) = serve(vec![json_answer("201 Created", r#"{"ok":true}"#)]);
    HttpBoard::new(&url).comment("T-1", "review: card has no PR");
    let req = rx.recv().unwrap();
    assert!(req.contains(r#"{"text":"review: card has no PR"}"#));
    // A dead board and a bad URL are ignored.
    HttpBoard::new("http://127.0.0.1:1").comment("T-1", "x");
    HttpBoard::new("nope").comment("T-1", "x");
    let raw = b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n5\r\n{\"a\":\r\n2\r\n1}\r\n0\r\n\r\n";
    assert_eq!(parse_response(raw).unwrap(), (200, json!({"a": 1})));
    assert_eq!(
        parse_response(b"HTTP/1.1 204 No Content\r\n\r\n").unwrap(),
        (204, Value::Null)
    );
}

#[test]
fn review_usage_posts_the_call_and_never_fails() {
    use crate::domain::review_usage::{ReviewCall, Tokens};
    let call = ReviewCall::new(
        "fix",
        2,
        Tokens {
            input: 5,
            output: 6,
            ..Tokens::default()
        },
        Some("opus"),
    );
    let (url, rx) = serve(vec![json_answer("201 Created", r#"{"ok":true}"#)]);
    HttpBoard::new(&url).review_usage("T-1", &call);
    let req = rx.recv().unwrap();
    assert!(
        req.starts_with("POST /api/tasks/T-1/review-usage HTTP/1.1"),
        "{req}"
    );
    assert!(
        req.contains(r#""kind":"fix""#) && req.contains(r#""model":"opus""#),
        "{req}"
    );
    let (url, _rx) = serve(vec![json_answer("404 Not Found", r#"{"detail":"x"}"#)]);
    HttpBoard::new(&url).review_usage("T-1", &call);
    HttpBoard::new("http://127.0.0.1:1").review_usage("T-1", &call);
}

#[test]
fn followup_posts_the_findings_and_reads_the_card_id() {
    use crate::domain::followup::{FollowUp, OpenFinding};
    let req = FollowUp {
        pr_url: "https://github.com/o/r/pull/7".into(),
        findings: vec![OpenFinding {
            severity: "nit".into(),
            file: "a.rs".into(),
            line: Some(3),
            summary: "style".into(),
        }],
    };
    let (url, rx) = serve(vec![
        json_answer("201 Created", r#"{"id":"T-9","created":true}"#),
        json_answer("200 OK", r#"{"id":"T-9","created":false}"#),
        json_answer(
            "400 Bad Request",
            r#"{"detail":"findings must not be empty"}"#,
        ),
    ]);
    let board = HttpBoard::new(&url);
    assert_eq!(board.followup("T-1", &req), Ok(("T-9".into(), true)));
    let sent = rx.recv().unwrap();
    assert!(
        sent.starts_with("POST /api/tasks/T-1/review-followup HTTP/1.1"),
        "{sent}"
    );
    assert!(sent.contains("X-Kanban-Actor: agent:review"), "{sent}");
    assert!(sent.contains(r#""summary":"style""#), "{sent}");
    assert_eq!(board.followup("T-1", &req), Ok(("T-9".into(), false)));
    assert_eq!(
        board.followup("T-1", &req),
        Err("board: follow-up of T-1 gave 400: findings must not be empty".into())
    );
}
