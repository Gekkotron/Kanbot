//! One error type for every handler, mapped to a status and a `{"detail": ...}` body in one
//! place (docs/BEHAVIOR.md, B.2.1), plus the extractors that report bad input the same way.

use axum::Json;
use axum::body::Bytes;
use axum::extract::{FromRequest, FromRequestParts, Query, Request};
use axum::http::StatusCode;
use axum::http::request::Parts;
use axum::response::{IntoResponse, Response};
use serde::de::DeserializeOwned;
use serde_json::{Value, json};

use crate::store::StoreError;

/// A failed request.
#[derive(Debug)]
pub enum ApiError {
    /// A status with a text: the body is `{"detail": text}`.
    Status(StatusCode, String),
    /// A body or query the server cannot accept: 422 with `{"detail": [..]}`.
    Validation(Vec<Value>),
}

impl ApiError {
    pub fn status(code: StatusCode, msg: impl Into<String>) -> Self {
        ApiError::Status(code, msg.into())
    }

    pub fn bad_request(msg: impl Into<String>) -> Self {
        Self::status(StatusCode::BAD_REQUEST, msg)
    }

    pub fn not_found(msg: impl Into<String>) -> Self {
        Self::status(StatusCode::NOT_FOUND, msg)
    }

    pub fn not_implemented() -> Self {
        Self::status(StatusCode::NOT_IMPLEMENTED, "not implemented yet")
    }

    /// One 422 entry for a field of the body or query.
    pub fn invalid_field(place: &str, field: &str, msg: impl Into<String>) -> Self {
        ApiError::Validation(vec![json!({
            "type": "value_error",
            "loc": [place, field],
            "msg": msg.into(),
        })])
    }
}

impl From<StoreError> for ApiError {
    fn from(e: StoreError) -> Self {
        let code = match &e {
            StoreError::NotFound(_) => StatusCode::NOT_FOUND,
            StoreError::Invalid(_) => StatusCode::BAD_REQUEST,
            StoreError::Forbidden(_) => StatusCode::FORBIDDEN,
            StoreError::Conflict(_) => StatusCode::CONFLICT,
            StoreError::TooLarge(_) => StatusCode::PAYLOAD_TOO_LARGE,
            _ => {
                tracing::error!("store error: {e}");
                return ApiError::Status(StatusCode::INTERNAL_SERVER_ERROR, e.to_string());
            }
        };
        ApiError::Status(code, e.to_string())
    }
}

impl From<crate::domain::Invalid> for ApiError {
    fn from(e: crate::domain::Invalid) -> Self {
        ApiError::bad_request(e.0)
    }
}

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        match self {
            ApiError::Status(code, msg) => (code, Json(json!({"detail": msg}))).into_response(),
            ApiError::Validation(items) => (
                StatusCode::UNPROCESSABLE_ENTITY,
                Json(json!({"detail": items})),
            )
                .into_response(),
        }
    }
}

pub type ApiResult<T> = Result<T, ApiError>;

/// A JSON body. An empty body counts as `{}` (every field then takes its default); a body
/// that does not parse, has a wrong type or, for strict models, an unknown field is a 422.
pub struct ApiJson<T>(pub T);

impl<S: Send + Sync, T: DeserializeOwned> FromRequest<S> for ApiJson<T> {
    type Rejection = ApiError;

    async fn from_request(req: Request, state: &S) -> Result<Self, Self::Rejection> {
        let bytes = Bytes::from_request(req, state)
            .await
            .map_err(|e| ApiError::status(e.status(), e.body_text()))?;
        let body = if bytes.iter().all(u8::is_ascii_whitespace) {
            &b"{}"[..]
        } else {
            &bytes[..]
        };
        serde_json::from_slice(body).map(ApiJson).map_err(|e| {
            ApiError::Validation(vec![json!({
                "type": "value_error",
                "loc": ["body"],
                "msg": e.to_string(),
            })])
        })
    }
}

/// A query string; a bad value is a 422.
pub struct ApiQuery<T>(pub T);

impl<S: Send + Sync, T: DeserializeOwned> FromRequestParts<S> for ApiQuery<T> {
    type Rejection = ApiError;

    async fn from_request_parts(parts: &mut Parts, state: &S) -> Result<Self, Self::Rejection> {
        Query::<T>::from_request_parts(parts, state)
            .await
            .map(|Query(q)| ApiQuery(q))
            .map_err(|e| {
                ApiError::Validation(vec![json!({
                    "type": "value_error",
                    "loc": ["query"],
                    "msg": e.body_text(),
                })])
            })
    }
}

/// Check an integer query/body value is in `lo..=hi`, else a 422 naming the field.
pub fn check_range(place: &str, field: &str, v: i64, lo: i64, hi: i64) -> ApiResult<()> {
    if (lo..=hi).contains(&v) {
        Ok(())
    } else {
        Err(ApiError::invalid_field(
            place,
            field,
            format!("Input should be greater than or equal to {lo} and less than or equal to {hi}"),
        ))
    }
}

/// Deserialize a boolean the way pydantic reads a query value: `true/false`, `1/0`,
/// `yes/no`, `on/off`, `t/f`, `y/n`.
pub fn lenient_bool<'de, D: serde::Deserializer<'de>>(d: D) -> Result<bool, D::Error> {
    let s = <String as serde::Deserialize>::deserialize(d)?;
    match s.to_lowercase().as_str() {
        "true" | "1" | "yes" | "on" | "t" | "y" => Ok(true),
        "false" | "0" | "no" | "off" | "f" | "n" => Ok(false),
        _ => Err(serde::de::Error::custom("Input should be a valid boolean")),
    }
}

/// Deserialize a field that may be absent, null or a value, keeping "null" distinct from
/// "absent": absent stays `None` (with `#[serde(default)]`), null is `Some(None)`.
pub fn double_option<'de, T, D>(d: D) -> Result<Option<Option<T>>, D::Error>
where
    T: serde::Deserialize<'de>,
    D: serde::Deserializer<'de>,
{
    <Option<T> as serde::Deserialize>::deserialize(d).map(Some)
}
