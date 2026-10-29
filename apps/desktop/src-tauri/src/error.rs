use serde::Serialize;

/// Error type returned by every command. Serialized as `{ code, message }`
/// so the frontend can branch on `code` and show `message`.
#[derive(Debug, Serialize, thiserror::Error)]
#[error("{code}: {message}")]
pub struct CommandError {
    pub code: &'static str,
    pub message: String,
}

impl CommandError {
    pub fn new(code: &'static str, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
        }
    }

    pub fn invalid(message: impl Into<String>) -> Self {
        Self::new("invalid_input", message)
    }

    pub fn internal(message: impl Into<String>) -> Self {
        Self::new("internal", message)
    }
}

pub type CmdResult<T> = Result<T, CommandError>;

impl From<buro_conversations::StoreError> for CommandError {
    fn from(e: buro_conversations::StoreError) -> Self {
        match e {
            buro_conversations::StoreError::NotFound(m) => Self::new("not_found", m),
            buro_conversations::StoreError::Invalid(m) => Self::new("invalid", m),
            other => {
                tracing::error!(error = %other, "store error");
                Self::new("storage", other.to_string())
            }
        }
    }
}

impl From<buro_runtime::RuntimeError> for CommandError {
    fn from(e: buro_runtime::RuntimeError) -> Self {
        use buro_runtime::RuntimeError as R;
        let code = match &e {
            R::NotInstalled => "runtime_not_installed",
            R::NotRunning => "runtime_not_running",
            R::StartFailed(_) => "runtime_start_failed",
            R::ModelNotFound(_) => "model_not_found",
            R::Unsupported(_) => "unsupported",
            R::Cancelled => "cancelled",
            _ => "runtime",
        };
        Self::new(code, e.to_string())
    }
}

impl From<buro_model_manager::DownloadError> for CommandError {
    fn from(e: buro_model_manager::DownloadError) -> Self {
        use buro_model_manager::DownloadError as D;
        let code = match &e {
            D::InsufficientDisk { .. } => "insufficient_disk",
            D::NotFound(_) => "not_found",
            D::Unsupported => "unsupported",
        };
        Self::new(code, e.to_string())
    }
}

impl From<buro_model_registry::RegistryError> for CommandError {
    fn from(e: buro_model_registry::RegistryError) -> Self {
        use buro_model_registry::RegistryError as E;
        match e {
            E::RemoteDisabled => Self::new(
                "registry_disabled",
                "A atualização remota do catálogo está desativada nesta versão.",
            ),
            E::BadSignature(_) => Self::new(
                "registry_signature",
                "O catálogo baixado não tem uma assinatura válida e foi ignorado.",
            ),
            e => Self::new("registry", e.to_string()),
        }
    }
}

impl From<tauri::Error> for CommandError {
    fn from(e: tauri::Error) -> Self {
        Self::internal(e.to_string())
    }
}

impl From<std::io::Error> for CommandError {
    fn from(e: std::io::Error) -> Self {
        Self::new("io", e.to_string())
    }
}

impl From<serde_json::Error> for CommandError {
    fn from(e: serde_json::Error) -> Self {
        Self::internal(e.to_string())
    }
}
