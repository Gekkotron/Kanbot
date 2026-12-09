//! The browser: `index.html` for every page path, the embedded static files served
//! unchanged, and `/favicon.ico` (docs/BEHAVIOR.md, B.2.2).

use axum::Router;
use axum::extract::Path as UrlPath;
use axum::http::{HeaderValue, StatusCode, header};
use axum::response::{Html, IntoResponse, Response};
use axum::routing::get;
use rust_embed::RustEmbed;

use super::AppState;

#[derive(RustEmbed)]
#[folder = "static/"]
struct Assets;

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/", get(index))
        .route("/p/{project_id}", get(index))
        .route("/p/{project_id}/t/{task_id}", get(index))
        .route("/t/{task_id}", get(index))
        .route("/static/{*path}", get(asset))
        .route("/favicon.ico", get(favicon))
}

async fn index() -> Response {
    match Assets::get("index.html") {
        Some(file) => Html(file.data.into_owned()).into_response(),
        None => StatusCode::NOT_FOUND.into_response(),
    }
}

/// The Content-Type of a static file; modules and scripts are `text/javascript`.
fn content_type(path: &str) -> String {
    let ext = path.rsplit('.').next().unwrap_or("");
    if matches!(ext, "js" | "mjs") {
        return "text/javascript; charset=utf-8".into();
    }
    let mime = mime_guess::from_path(path).first_or_octet_stream();
    if mime.type_() == mime_guess::mime::TEXT {
        format!("{mime}; charset=utf-8")
    } else {
        mime.to_string()
    }
}

/// Browsers and tools that ask for the root icon get the embedded logo icon.
async fn favicon() -> Response {
    serve("img/favicon.ico")
}

async fn asset(UrlPath(path): UrlPath<String>) -> Response {
    serve(&path)
}

fn serve(path: &str) -> Response {
    match Assets::get(path) {
        Some(file) => {
            let mut res = file.data.into_owned().into_response();
            if let Ok(v) = HeaderValue::from_str(&content_type(path)) {
                res.headers_mut().insert(header::CONTENT_TYPE, v);
            }
            res
        }
        None => super::errors::ApiError::not_found("Not Found").into_response(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn content_types() {
        assert_eq!(content_type("js/main.js"), "text/javascript; charset=utf-8");
        assert_eq!(content_type("css/base.css"), "text/css; charset=utf-8");
        assert_eq!(content_type("logo.png"), "image/png");
        assert_eq!(content_type("img/logo.svg"), "image/svg+xml");
        assert_eq!(content_type("img/favicon.ico"), "image/x-icon");
        assert_eq!(content_type("blob.zzz"), "application/octet-stream");
    }
}
