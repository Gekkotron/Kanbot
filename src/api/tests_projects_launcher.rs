//! The project launcher and GitHub account settings (docs/BEHAVIOR.md, B.1.9 and B.2.3).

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

/// The project's GitHub account (docs/BEHAVIOR.md, B.1.9 and B.2.3): null until set; a
/// GitHub login is kept trimmed, `""` or null clears it, anything else is refused.
#[tokio::test]
async fn patch_gh_user_takes_a_login_and_clears_on_blank() {
    let h = Harness::new();
    let (_, list) = h.get("/api/projects").await;
    assert!(list["projects"][0]["gh_user"].is_null(), "{list}");
    let patch = |v: serde_json::Value| {
        h.req(
            "PATCH",
            "/api/projects/default",
            Some(json!({"gh_user": v})),
        )
    };
    let (code, p) = patch(json!(" alt-bot ")).await;
    assert_eq!(
        (code, p["gh_user"].as_str()),
        (StatusCode::OK, Some("alt-bot"))
    );
    let (_, p) = h
        .req("PATCH", "/api/projects/default", Some(json!({"name": "x"})))
        .await;
    assert_eq!(p["gh_user"], "alt-bot", "an absent field leaves it alone");
    for bad in [json!("$(id)"), json!("a b"), json!("-x")] {
        let (code, body) = patch(bad.clone()).await;
        assert_eq!(code, StatusCode::UNPROCESSABLE_ENTITY, "{bad}");
        assert_eq!(
            body["detail"][0]["loc"],
            json!(["body", "gh_user"]),
            "{body}"
        );
    }
    let (code, _) = patch(json!(3)).await;
    assert_eq!(code, StatusCode::UNPROCESSABLE_ENTITY);
    let (_, list) = h.get("/api/projects").await;
    assert_eq!(
        list["projects"][0]["gh_user"], "alt-bot",
        "refused values change nothing"
    );
    for clear in [json!(""), json!(null)] {
        patch(json!("alt-bot")).await;
        let (code, p) = patch(clear.clone()).await;
        assert_eq!(code, StatusCode::OK, "{clear}");
        assert!(p["gh_user"].is_null(), "{clear}: {p}");
    }
}
