//! The browser: `index.html` for every page path, with the dialogs of `static/partials/`
//! inlined, the embedded static files served unchanged, and `/favicon.ico`
//! (docs/BEHAVIOR.md, B.2.2).

use std::sync::OnceLock;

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

/// The assembled page, or the status and message of why it can't be built.
type Page = Result<String, (StatusCode, String)>;

async fn index() -> Response {
    match index_page() {
        Ok(html) => Html(html.as_str()).into_response(),
        Err((code, e)) => (*code, e.clone()).into_response(),
    }
}

/// The embedded files can't change while the server runs, so the page is assembled on the
/// first request and every later one is served from memory.
fn index_page() -> &'static Page {
    static PAGE: OnceLock<Page> = OnceLock::new();
    PAGE.get_or_init(|| {
        build_index(|path| Assets::get(path).map(|f| String::from_utf8_lossy(&f.data).into_owned()))
    })
}

/// `index.html` with its includes inlined: a 404 without the page, a 500 naming a missing
/// partial.
fn build_index(read: impl Fn(&str) -> Option<String>) -> Page {
    let page = read("index.html").ok_or((StatusCode::NOT_FOUND, String::new()))?;
    assemble(&page, read).map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e))
}

/// The page with each line `<!-- include PATH -->` (spaces around it allowed) replaced by the
/// static file at PATH, so the markup of a dialog can live in its own file while the browser
/// still gets one document, in the same order. Other text is kept byte for byte.
fn assemble(page: &str, read: impl Fn(&str) -> Option<String>) -> Result<String, String> {
    let mut out = String::with_capacity(page.len() * 4);
    for line in page.split_inclusive('\n') {
        let include = line
            .trim()
            .strip_prefix("<!-- include ")
            .and_then(|rest| rest.strip_suffix(" -->"));
        match include {
            Some(path) => {
                let text = read(path)
                    .ok_or_else(|| format!("index.html includes {path}, which is missing"))?;
                out.push_str(&text);
                if !text.ends_with('\n') {
                    out.push('\n');
                }
            }
            None => out.push_str(line),
        }
    }
    Ok(out)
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

    fn files(name: &str) -> Option<String> {
        match name {
            "partials/a.html" => Some("  <div id=\"a\">\n    A\n  </div>\n".into()),
            "partials/b.html" => Some("  <div id=\"b\"></div>\n".into()),
            "partials/no-newline.html" => Some("  <p>end</p>".into()),
            _ => None,
        }
    }

    #[test]
    fn assemble_inlines_each_include_line() {
        let index = "<body>\n  <!-- include partials/a.html -->\n  <hr />\n  <!-- include partials/b.html -->\n</body>\n";
        assert_eq!(
            assemble(index, files).unwrap(),
            "<body>\n  <div id=\"a\">\n    A\n  </div>\n  <hr />\n  <div id=\"b\"></div>\n</body>\n"
        );
    }

    #[test]
    fn assemble_keeps_a_page_without_includes_unchanged() {
        let index = "<html>\r\n<!-- a comment -->\n  <p>x</p>";
        assert_eq!(assemble(index, files).unwrap(), index);
    }

    #[test]
    fn assemble_ends_a_partial_without_a_newline() {
        let index = "<!-- include partials/no-newline.html -->\n</body>\n";
        assert_eq!(assemble(index, files).unwrap(), "  <p>end</p>\n</body>\n");
    }

    #[test]
    fn assemble_names_a_missing_partial() {
        let err = assemble("x\n  <!-- include partials/gone.html -->\n", files).unwrap_err();
        assert!(err.contains("partials/gone.html"), "{err}");
    }

    #[test]
    fn the_index_page_is_built_once() {
        let first = index_page().as_ref().unwrap();
        let second = index_page().as_ref().unwrap();
        assert!(std::ptr::eq(first, second), "the page was built twice");
        assert!(!first.contains("<!-- include "), "an include line was left");
    }

    #[test]
    fn build_index_reports_a_missing_page_as_not_found() {
        let (code, _) = build_index(|_| None).unwrap_err();
        assert_eq!(code, StatusCode::NOT_FOUND);
    }

    #[test]
    fn build_index_reports_a_missing_partial_as_a_server_error() {
        let read = |path: &str| {
            (path == "index.html").then(|| "<!-- include partials/gone.html -->\n".to_string())
        };
        let (code, msg) = build_index(read).unwrap_err();
        assert_eq!(code, StatusCode::INTERNAL_SERVER_ERROR);
        assert!(msg.contains("partials/gone.html"), "{msg}");
    }

    #[test]
    fn assemble_inlines_only_whole_include_lines() {
        // Mid-line text is left alone, so a comment that mentions the syntax stays as written.
        let index = "<p>use <!-- include partials/a.html --> here</p>\n";
        assert_eq!(assemble(index, files).unwrap(), index);
    }
}
