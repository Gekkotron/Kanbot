//! The project launcher setting (docs/BEHAVIOR.md, B.1.9 and B.2.3).

use axum::http::StatusCode;
use serde_json::json;

use super::testutil::Harness;

/// The launcher (docs/BEHAVIOR.md, B.2.3): `se` until set; only `se` and `orca` are accepted.
#[tokio::test]
async fn patch_launcher_accepts_se_and_orca_only() {
    let h = Harness::new();
    let (_, list) = h.get("/api/projects").await;
    assert_eq!(list["projects"][0]["launcher"], "se");
    for (value, want) in [("orca", "orca"), ("se", "se")] {
        let (code, p) = h
            .req(
                "PATCH",
                "/api/projects/default",
                Some(json!({"launcher": value})),
            )
            .await;
        assert_eq!((code, p["launcher"].as_str()), (StatusCode::OK, Some(want)));
    }
    h.req(
        "PATCH",
        "/api/projects/default",
        Some(json!({"launcher": "orca"})),
    )
    .await;
    let (_, p) = h
        .req("PATCH", "/api/projects/default", Some(json!({"name": "x"})))
        .await;
    assert_eq!(p["launcher"], "orca", "an absent field leaves it alone");
    for bad in [json!("codex"), json!("Orca"), json!(""), json!(null)] {
        let (code, body) = h
            .req(
                "PATCH",
                "/api/projects/default",
                Some(json!({"launcher": bad})),
            )
            .await;
        assert_eq!(code, StatusCode::UNPROCESSABLE_ENTITY, "{bad}");
        assert!(body.to_string().contains("launcher"), "{body}");
    }
    let (code, _) = h
        .req(
            "PATCH",
            "/api/projects/default",
            Some(json!({"launcher": 3})),
        )
        .await;
    assert_eq!(code, StatusCode::UNPROCESSABLE_ENTITY);
    let (_, list) = h.get("/api/projects").await;
    assert_eq!(
        list["projects"][0]["launcher"], "orca",
        "refused values change nothing"
    );
}
