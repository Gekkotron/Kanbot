//! The usage object with one gate per CLI (T-611, docs/BEHAVIOR.md, A.1.6 and A.3.1): the
//! worker gate's object as before, plus `day`, `provider` and `providers`.

use serde_json::{Value, json};

use super::testutil::Harness;

async fn set(h: &Harness, key: &str, value: &str) {
    h.state
        .store
        .write(|tx| crate::store::settings::set_text_settings(tx, &[(key, Some(value))]))
        .unwrap();
}

fn sorted_keys(v: &Value) -> Vec<&str> {
    let mut k: Vec<&str> = v.as_object().unwrap().keys().map(String::as_str).collect();
    k.sort();
    k
}

#[tokio::test]
async fn usage_object_is_unchanged_for_claude_only() {
    let h = Harness::new();
    for uri in ["/api/agents", "/api/usage"] {
        let (_, v) = h.get(uri).await;
        let u = if uri == "/api/agents" {
            &v["usage"]
        } else {
            &v
        };
        assert_eq!(
            sorted_keys(u),
            [
                "cap",
                "checked_at",
                "day",
                "error",
                "five_hour",
                "forecast",
                "hold",
                "limits",
                "provider",
                "providers",
                "week",
            ],
            "{uri}"
        );
        assert_eq!(u["day"], Value::Null);
        assert_eq!(u["provider"], "claude");
        assert_eq!(u["providers"], json!([]));
    }
}

#[tokio::test]
async fn usage_lists_other_providers_in_use() {
    let h = Harness::new();
    set(&h, "review_provider", "codex").await;
    let (_, u) = h.get("/api/usage").await;
    assert_eq!(u["provider"], "claude");
    let others = u["providers"].as_array().unwrap();
    assert_eq!(others.len(), 1);
    assert_eq!(others[0]["provider"], "codex");
    assert!(others[0].get("five_hour").is_some());
    let (_, a) = h.get("/api/agents").await;
    assert_eq!(a["usage"]["providers"][0]["provider"], "codex");
}

#[tokio::test]
async fn usage_object_is_the_worker_gates() {
    let h = Harness::new();
    set(&h, "worker_provider", "gemini").await;
    let (_, u) = h.get("/api/usage").await;
    assert_eq!(u["provider"], "gemini");
    // The reviewer and the fixer still run on claude by default.
    assert_eq!(u["providers"][0]["provider"], "claude");
}
