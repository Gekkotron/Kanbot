//! The embedded pages and static files (docs/BEHAVIOR.md, A.3).

use axum::http::StatusCode;
use serde_json::json;

use super::testutil::Harness;

#[tokio::test]
async fn pages_serve_the_embedded_index() {
    let h = Harness::new();
    for path in ["/", "/p/demo", "/p/demo/t/T-001", "/t/T-001"] {
        let res = h.send("GET", path, &[], Vec::new()).await;
        assert_eq!(res.status(), StatusCode::OK, "{path}");
        let ct = res.headers()["content-type"].to_str().unwrap().to_string();
        assert!(ct.starts_with("text/html"), "{ct}");
        let body = super::testutil::parse(res).await;
        let html = body.as_str().unwrap();
        assert!(html.contains("<html"), "{path}");
        // The Kanbot logo is the tab icon, with a PNG fallback and a home-screen icon.
        for link in [
            r#"<link rel="icon" type="image/svg+xml" href="/static/img/logo.svg" />"#,
            r#"<link rel="icon" type="image/png" sizes="32x32" href="/static/img/favicon-32.png" />"#,
            r#"<link rel="apple-touch-icon" href="/static/img/apple-touch-icon.png" />"#,
        ] {
            assert!(html.contains(link), "{path} lacks {link}");
        }
    }
}

#[tokio::test]
async fn the_page_inlines_every_partial() {
    let h = Harness::new();
    let res = h.send("GET", "/", &[], Vec::new()).await;
    let body = super::testutil::parse(res).await;
    let html = body.as_str().unwrap();
    assert!(!html.contains("<!-- include "), "an include line was left");
    // The modal ids of docs/BEHAVIOR.md, B.5.1.
    for id in [
        "modal",
        "new-modal",
        "stats-modal",
        "agents-modal",
        "settings-modal",
        "proj-modal",
    ] {
        assert!(html.contains(&format!(r#" id="{id}""#)), "no #{id}");
    }
    let dir = std::path::PathBuf::from(format!("{}/static/partials", env!("CARGO_MANIFEST_DIR")));
    let mut partials = Vec::new();
    static_files(&dir, "", &mut partials);
    assert!(!partials.is_empty());
    for file in partials {
        let text = std::fs::read_to_string(dir.join(&file)).unwrap();
        assert!(html.contains(text.trim_end()), "{file} is not in the page");
    }
}

#[tokio::test]
async fn favicon_ico_is_the_embedded_icon() {
    let h = Harness::new();
    let res = h.send("GET", "/favicon.ico", &[], Vec::new()).await;
    assert_eq!(res.status(), StatusCode::OK);
    assert_eq!(res.headers()["content-type"], "image/x-icon");
    let want = std::fs::read(format!(
        "{}/static/img/favicon.ico",
        env!("CARGO_MANIFEST_DIR")
    ))
    .unwrap();
    let got = axum::body::to_bytes(res.into_body(), usize::MAX)
        .await
        .unwrap();
    assert_eq!(got.as_ref(), want.as_slice());
}

/// Every file under `dir`, as paths relative to it, with `/` separators.
fn static_files(dir: &std::path::Path, prefix: &str, out: &mut Vec<String>) {
    for entry in std::fs::read_dir(dir).unwrap() {
        let entry = entry.unwrap();
        let name = format!("{prefix}{}", entry.file_name().to_string_lossy());
        if entry.file_type().unwrap().is_dir() {
            static_files(&entry.path(), &format!("{name}/"), out);
        } else {
            out.push(name);
        }
    }
}

#[tokio::test]
async fn static_files_are_served_unchanged() {
    let h = Harness::new();
    let root = std::path::PathBuf::from(format!("{}/static", env!("CARGO_MANIFEST_DIR")));
    let mut files = Vec::new();
    static_files(&root, "", &mut files);
    // The module entry, a nested module, an area stylesheet, the vendored script and the logo.
    for must in [
        "js/main.js",
        "js/core.js",
        "css/base.css",
        "css/stats.css",
        "vendor/Sortable.min.js",
        "img/logo.svg",
        "img/favicon-32.png",
        "img/apple-touch-icon.png",
        "img/favicon.ico",
    ] {
        assert!(files.iter().any(|f| f == must), "{must} is not in static/");
    }
    for file in files.iter().filter(|f| f.as_str() != "index.html") {
        let path = format!("/static/{file}");
        let want_ct = match file.rsplit('.').next().unwrap() {
            "js" => "text/javascript",
            "css" => "text/css",
            "html" => "text/html",
            "svg" => "image/svg+xml",
            "png" => "image/png",
            "ico" => "image/x-icon",
            other => panic!("unexpected static file type .{other}: {file}"),
        };
        let res = h.send("GET", &path, &[], Vec::new()).await;
        assert_eq!(res.status(), StatusCode::OK, "{path}");
        assert!(
            res.headers()["content-type"]
                .to_str()
                .unwrap()
                .starts_with(want_ct),
            "{path}"
        );
        let want = std::fs::read(root.join(file)).unwrap();
        let got = axum::body::to_bytes(res.into_body(), usize::MAX)
            .await
            .unwrap();
        assert_eq!(got.as_ref(), want.as_slice(), "{path}");
    }
    let (code, body) = h.get("/static/nope.js").await;
    assert_eq!(
        (code, body),
        (StatusCode::NOT_FOUND, json!({"detail": "Not Found"}))
    );
}
