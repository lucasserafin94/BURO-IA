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

/// A refusal or a failure, before it takes the shape of one API.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ApiError {
    pub status: StatusCode,
    pub message: String,
    /// OpenAI's `code`: SDKs branch on these words, not on the message.
    pub code: Option<&'static str>,
    /// OpenAI's `param`: the field that was refused.
    pub param: Option<&'static str>,
}

impl ApiError {
    pub fn new(status: StatusCode, message: impl Into<String>) -> Self {
        Self {
            status,
            message: message.into(),
            code: match status {
                StatusCode::UNAUTHORIZED => Some("invalid_api_key"),
                StatusCode::NOT_FOUND => Some("model_not_found"),
                _ => None,
            },
            param: None,
        }
    }

    pub fn bad_request(message: impl Into<String>) -> Self {
        Self::new(StatusCode::BAD_REQUEST, message)
    }

    /// The engine failed, or its answer cannot be used.
    pub fn engine(message: impl Into<String>) -> Self {
        Self::new(StatusCode::BAD_GATEWAY, message)
    }

    /// A field BURO does not support and must not ignore in silence.
    pub fn unsupported(param: &'static str, message: impl Into<String>) -> Self {
        Self {
            code: Some("unsupported_parameter"),
            param: Some(param),
            ..Self::bad_request(message)
        }
    }

    /// llama-server's error object (`{"message": …}`).
    pub fn from_engine(status: StatusCode, error: &Value) -> Self {
        let message = error
            .get("message")
            .and_then(Value::as_str)
            .unwrap_or("erro no motor");
        Self {
            code: None,
            ..Self::new(status, message)
        }
    }

    pub fn body(&self, style: Style) -> Value {
        match style {
            Style::Ollama => json!({ "error": self.message }),
            Style::Anthropic => json!({ "type": "error", "error": {
                "type": anthropic_error_type(self.status),
                "message": self.message,
            }}),
            Style::OpenAi => json!({ "error": {
                "message": self.message,
                "type": if self.status.is_client_error() { "invalid_request_error" } else { "server_error" },
                "param": self.param,
                "code": self.code,
            }}),
        }
    }

    pub fn response(&self, style: Style) -> Response {
        (self.status, axum::Json(self.body(style))).into_response()
    }
}

impl From<(StatusCode, String)> for ApiError {
    fn from((status, message): (StatusCode, String)) -> Self {
        Self::new(status, message)
    }
}

pub(crate) fn parse(body: &Bytes) -> Result<Value, ApiError> {
    serde_json::from_slice(body).map_err(|e| ApiError::bad_request(format!("JSON inválido: {e}")))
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

    #[test]
    fn openai_errors_carry_the_codes_sdks_look_for() {
        let code = |e: ApiError| e.body(Style::OpenAi)["error"]["code"].clone();
        assert_eq!(
            code(ApiError::new(StatusCode::UNAUTHORIZED, "x")),
            "invalid_api_key"
        );
        assert_eq!(
            code(ApiError::new(StatusCode::NOT_FOUND, "x")),
            "model_not_found"
        );
        assert_eq!(code(ApiError::bad_request("x")), Value::Null);
        let e = ApiError::unsupported("conversation", "x").body(Style::OpenAi);
        assert_eq!(e["error"]["code"], "unsupported_parameter");
        assert_eq!(e["error"]["param"], "conversation");
        assert_eq!(e["error"]["type"], "invalid_request_error");
    }
}
