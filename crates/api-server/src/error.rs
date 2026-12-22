//! Errors in the shape each API's clients read.

use axum::body::Bytes;
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use serde_json::{json, Value};

#[derive(Clone, Copy)]
pub(crate) enum Style {
    OpenAi,
    Ollama,
    Anthropic,
}

/// Anthropic's error `type` for a status.
pub(crate) fn anthropic_error_type(status: StatusCode) -> &'static str {
    match status.as_u16() {
        400 | 422 => "invalid_request_error",
        401 => "authentication_error",
        403 => "permission_error",
        404 => "not_found_error",
        413 => "request_too_large",
        429 => "rate_limit_error",
        529 => "overloaded_error",
        _ if status.is_client_error() => "invalid_request_error",
        _ => "api_error",
    }
}

pub(crate) fn error(style: Style, status: StatusCode, message: &str) -> Response {
    let body = match style {
        Style::Ollama => json!({ "error": message }),
        Style::Anthropic => json!({ "type": "error", "error": {
            "type": anthropic_error_type(status),
            "message": message,
        }}),
        Style::OpenAi => json!({ "error": {
            "message": message,
            "type": if status.is_client_error() { "invalid_request_error" } else { "server_error" },
            "code": status.as_u16(),
        }}),
    };
    (status, axum::Json(body)).into_response()
}

pub(crate) fn parse(body: &Bytes) -> Result<Value, (StatusCode, String)> {
    serde_json::from_slice(body)
        .map_err(|e| (StatusCode::BAD_REQUEST, format!("JSON inválido: {e}")))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn anthropic_error_types() {
        assert_eq!(
            anthropic_error_type(StatusCode::BAD_REQUEST),
            "invalid_request_error"
        );
        assert_eq!(
            anthropic_error_type(StatusCode::UNAUTHORIZED),
            "authentication_error"
        );
        assert_eq!(
            anthropic_error_type(StatusCode::NOT_FOUND),
            "not_found_error"
        );
        assert_eq!(
            anthropic_error_type(StatusCode::SERVICE_UNAVAILABLE),
            "api_error"
        );
    }
}
