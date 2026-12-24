//! Errors in the shape each API's clients read.

use crate::BackendError;
use axum::body::Bytes;
use axum::http::header::RETRY_AFTER;
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use serde_json::{json, Value};

/// When to ask again while another model answers.
const BUSY_RETRY_SECS: u32 = 15;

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
    /// The conversation did not fit the context.
    pub overflow: Option<Overflow>,
    /// Seconds after which asking again may work (`Retry-After`).
    pub retry_after: Option<u32>,
}

/// A request longer than the context, in tokens.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Overflow {
    pub prompt: u64,
    pub context: u64,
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
            overflow: None,
            retry_after: None,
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

    /// The conversation did not fit. Coding tools shorten it and go on,
    /// but only when they recognize the error: by the code, or by these
    /// words, which their patterns look for.
    fn too_long(status: StatusCode, overflow: Overflow) -> Self {
        let Overflow { prompt, context } = overflow;
        Self {
            code: Some("context_length_exceeded"),
            overflow: Some(overflow),
            ..Self::new(
                status,
                format!(
                    "a conversa tem {prompt} tokens e não cabe no contexto do modelo \
                 (context length exceeded: maximum context length is {context} tokens)"
                ),
            )
        }
    }

    /// llama-server's error object (`{"message": …}`).
    pub fn from_engine(status: StatusCode, error: &Value) -> Self {
        let count = |k: &str| error.get(k).and_then(Value::as_u64);
        if error.get("type").and_then(Value::as_str) == Some("exceed_context_size_error") {
            if let (Some(prompt), Some(context)) = (count("n_prompt_tokens"), count("n_ctx")) {
                return Self::too_long(status, Overflow { prompt, context });
            }
        }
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
                // Claude Code compacts the conversation when it reads this.
                "message": match self.overflow {
                    Some(o) => format!("prompt is too long: {} tokens > {} maximum", o.prompt, o.context),
                    None => self.message.clone(),
                },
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
        let mut r = (self.status, axum::Json(self.body(style))).into_response();
        if let Some(secs) = self.retry_after {
            r.headers_mut().insert(RETRY_AFTER, secs.into());
        }
        r
    }
}

impl From<BackendError> for ApiError {
    fn from(e: BackendError) -> Self {
        let status = match e {
            BackendError::Unavailable(_) | BackendError::Busy(_) => StatusCode::SERVICE_UNAVAILABLE,
            BackendError::Refused(_) => StatusCode::FORBIDDEN,
            BackendError::Invalid(_) => StatusCode::BAD_REQUEST,
        };
        Self {
            retry_after: matches!(e, BackendError::Busy(_)).then_some(BUSY_RETRY_SECS),
            ..Self::new(status, e.to_string())
        }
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

    #[test]
    fn a_context_overflow_is_recognizable_in_every_api() {
        // llama-server b12007's refusal.
        let engine = json!({ "code": 400, "type": "exceed_context_size_error",
            "message": "request (9000 tokens) exceeds the available context size (8192 tokens), try increasing it",
            "n_prompt_tokens": 9000, "n_ctx": 8192 });
        let e = ApiError::from_engine(StatusCode::BAD_REQUEST, &engine);
        let openai = e.body(Style::OpenAi);
        assert_eq!(openai["error"]["code"], "context_length_exceeded");
        assert_eq!(openai["error"]["type"], "invalid_request_error");
        let text = openai["error"]["message"].as_str().unwrap();
        assert!(text.contains("maximum context length is 8192 tokens"));
        let anthropic = e.body(Style::Anthropic);
        assert_eq!(anthropic["error"]["type"], "invalid_request_error");
        assert_eq!(
            anthropic["error"]["message"],
            "prompt is too long: 9000 tokens > 8192 maximum"
        );
        // Other refusals keep the engine's words.
        let other = json!({ "type": "invalid_request_error", "message": "grammar" });
        let e = ApiError::from_engine(StatusCode::BAD_REQUEST, &other);
        assert_eq!(
            (e.code, e.overflow, e.message.as_str()),
            (None, None, "grammar")
        );
    }
}
