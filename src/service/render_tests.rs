use std::path::Path;

use super::ServiceError;
use super::render::*;

fn env() -> Vec<(String, String)> {
    vec![
        ("KANBAN_DB".into(), "/srv/example/tasks.db".into()),
        ("KANBAN_GIT_NAME".into(), "A & B <x>".into()),
    ]
}

#[test]
fn parse_env_splits_on_the_first_equals() {
    assert_eq!(
        parse_env("KANBAN_DB=/a=b").unwrap(),
        ("KANBAN_DB".into(), "/a=b".into())
    );
    assert_eq!(
        parse_env("EMPTY=").unwrap(),
        ("EMPTY".into(), String::new())
    );
}

#[test]
fn parse_env_rejects_malformed_pairs() {
    for bad in ["NOEQUALS", "=v", "1A=v", "A-B=v", "A B=v"] {
        assert_eq!(
            parse_env(bad),
            Err(ServiceError::BadEnv(bad.to_string())),
            "{bad}"
        );
    }
}

#[test]
fn plist_runs_serve_with_the_environment_and_logs() {
    let p = plist(
        Path::new("/opt/bin/kanbot"),
        &env(),
        Path::new("/srv/example/logs/kanbot.log"),
    );
    assert!(p.contains("<key>Label</key>\n\t<string>dev.kanbot.serve</string>"));
    assert!(p.contains("<string>/opt/bin/kanbot</string>\n\t\t<string>serve</string>"));
    assert!(p.contains("<key>KANBAN_DB</key>\n\t\t<string>/srv/example/tasks.db</string>"));
    assert!(p.contains("<string>A &amp; B &lt;x&gt;</string>"));
    assert!(
        p.contains("<key>StandardOutPath</key>\n\t<string>/srv/example/logs/kanbot.log</string>")
    );
    assert!(p.contains("<key>KeepAlive</key>\n\t<true/>"));
}

#[test]
fn unit_runs_serve_with_the_environment_and_logs() {
    let u = unit(
        Path::new("/opt/bin/kanbot"),
        &[("K".into(), "a\"b%c$d".into())],
        Path::new("/srv/example/logs/kanbot.log"),
    );
    assert!(u.contains("ExecStart=\"/opt/bin/kanbot\" serve\n"));
    assert!(u.contains("Environment=\"K=a\\\"b%%c$$d\"\n"));
    assert!(u.contains("Restart=on-failure"));
    assert!(u.contains("StandardOutput=append:/srv/example/logs/kanbot.log"));
    assert!(u.contains("WantedBy=default.target"));
}
