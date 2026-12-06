//! Cloud images share the existing asset store and media message UI.
use crate::{
    commands::chat::ChatEvent,
    error::{CmdResult, CommandError},
    state::AppState,
};
use buro_capability_router::ExecutionPlan;
use buro_conversations::{Execution, Message, MessageStatus, Role};
use buro_runtime::{CloudProvider, OpenAiImages, RuntimeError};
use serde_json::json;
use tokio_util::sync::CancellationToken;

/// Generates `prompt` (what the confirmation card showed) for the message
/// `user` with the cloud image model.
pub async fn run(
    state: &AppState,
    cid: &str,
    user: Message,
    prompt: &str,
    plan: &ExecutionPlan,
    send: &(dyn Fn(ChatEvent) + Send + Sync),
) -> CmdResult<()> {
    let settings = state.settings()?;
    if let Some(reason) = crate::cloud::unavailable_reason(&settings) {
        return Err(CommandError::new("cloud_disabled", reason));
    }
    let model = settings
        .cloud
        .image_model
        .as_deref()
        .ok_or_else(|| CommandError::invalid("Escolha um modelo de imagem em Nuvem."))?;
    let key = crate::cloud::key(CloudProvider::OpenAi).ok_or_else(|| {
        CommandError::invalid("Cadastre sua chave OpenAI em Configurações → Nuvem.")
    })?;
    let mut files = crate::attachments::load_for_message(state, &user.id)?;
    let wants_reference =
        needs_reference(&user.content) || plan.primary == buro_core::Capability::ImageEditing;
    if wants_reference
        && !files
            .iter()
            .any(|f| f.kind == crate::attachments::FileKind::Image)
    {
        let history = state.store()?.list_messages(cid)?;
        for message in history
            .iter()
            .rev()
            .filter(|m| m.role == Role::User && m.id != user.id)
            .take(10)
        {
            let previous = crate::attachments::load_for_message(state, &message.id)?;
            if let Some(photo) = previous
                .into_iter()
                .find(|f| f.kind == crate::attachments::FileKind::Image)
            {
                files.push(photo);
                break;
            }
        }
    }
    let photos: Vec<_> = files
        .iter()
        .filter(|f| f.kind == crate::attachments::FileKind::Image)
        .collect();
    if photos.len() > 1 {
        return Err(CommandError::invalid(
            "Envie uma foto de referência por pedido nesta versão.",
        ));
    }
    let reference = if let Some(photo) = photos.first() {
        let meta = tokio::fs::metadata(&photo.path).await?;
        if meta.len() > 20 * 1024 * 1024 {
            return Err(CommandError::invalid("Foto maior que 20 MB."));
        }
        let bytes = tokio::fs::read(&photo.path).await?;
        let mime = reference_mime(&bytes)
            .ok_or_else(|| CommandError::invalid("Use uma foto PNG, JPEG ou WebP."))?;
        Some((bytes, mime))
    } else {
        None
    };
    if wants_reference && reference.is_none() {
        return Err(CommandError::invalid(
            "Anexe a foto original para editar ou usar como referência.",
        ));
    }
    // Same rule as local images, in any mode: no sexual content involving
    // minors. Checked before anything (text or photo) leaves the computer.
    if crate::image::refuses_minors(state, prompt, &CancellationToken::new()).await {
        return Err(CommandError::invalid(
            "O pedido foi recusado: o BURO não cria conteúdo sexual envolvendo menores.",
        ));
    }
    let started = std::time::Instant::now();
    let assistant = state.store()?.add_message_with_meta(cid, Role::Assistant, "", MessageStatus::Streaming,
        Some(json!({"type":"image","status":"generating","model":format!("OpenAI · {model}"),"request":prompt})))?;
    let token = CancellationToken::new();
    if let Ok(mut generations) = state.generations.lock() {
        if let Some(old) = generations.insert(cid.into(), token.clone()) {
            old.cancel();
        }
    }
    send(ChatEvent::Started {
        user_message: user.clone(),
        assistant_message_id: assistant.id.clone(),
        model: model.into(),
        runtime: buro_core::RuntimeKind::Cloud,
        plan: plan.clone(),
    });
    send(ChatEvent::Progress {
        message_id: assistant.id.clone(),
        label: "Gerando imagem na OpenAI".into(),
        current: None,
        total: None,
    });
    let result = async {
        let bytes = OpenAiImages::new()?
            .generate(&key, model, prompt, reference, token.clone())
            .await?;
        if token.is_cancelled() {
            return Err(RuntimeError::Cancelled.into());
        }
        let size = imagesize::blob_size(&bytes)
            .map_err(|_| CommandError::new("image_format", "A imagem retornada está inválida."))?;
        let dir = state.paths.data_dir.join("assets");
        tokio::fs::create_dir_all(&dir).await?;
        let path = dir.join(format!("{}.png", uuid::Uuid::new_v4()));
        tokio::fs::write(&path, &bytes).await?;
        let asset = match state.store()?.add_asset(
            cid,
            Some(&assistant.id),
            "image",
            &path.display().to_string(),
        ) {
            Ok(a) => a,
            Err(e) => {
                let _ = std::fs::remove_file(&path);
                return Err(e.into());
            }
        };
        Ok::<_, CommandError>((asset.id, size.width, size.height))
    }
    .await;
    // "Parar" leaves this turn's token as the conversation's current one; a
    // newer turn replaced it (and owns the entry now).
    let still_current = match state.generations.lock() {
        Ok(mut generations) => {
            let current = generations.get(cid) == Some(&token);
            if current {
                generations.remove(cid);
            }
            current
        }
        Err(_) => false,
    };
    let reason = crate::image::CancelReason::of(still_current);
    let (status, error, meta) = match result {
        Ok((asset, width, height)) => (
            MessageStatus::Complete,
            None,
            json!({"type":"image","status":"done","assetId":asset,"model":format!("OpenAI · {model}"),"width":width,"height":height,"durationMs":started.elapsed().as_millis() as u64,"prompt":prompt}),
        ),
        Err(e) => {
            let cancelled = e.code == "cancelled" || token.is_cancelled();
            (
                if cancelled {
                    MessageStatus::Cancelled
                } else {
                    MessageStatus::Error
                },
                Some(e.message.clone()),
                failed_meta(
                    model,
                    prompt,
                    &user.id,
                    &e.message,
                    cancelled.then_some(reason),
                ),
            )
        }
    };
    let message = {
        let store = state.store()?;
        store.update_message(
            &assistant.id,
            if status == MessageStatus::Complete {
                "Imagem criada pela OpenAI."
            } else {
                "A geração da imagem não foi concluída."
            },
            status,
        )?;
        store.set_message_meta(&assistant.id, &meta)?;
        store.record_execution(&Execution {
            id: uuid::Uuid::new_v4().to_string(),
            message_id: assistant.id.clone(),
            plan: json!(plan),
            model: Some(model.into()),
            runtime: Some("cloud".into()),
            locality: "CLOUD".into(),
            prompt_tokens: None,
            completion_tokens: None,
            latency_ms: Some(started.elapsed().as_millis() as i64),
            first_token_ms: None,
            error: error.clone(),
            created_at: chrono::Utc::now(),
            cost_usd: None,
        })?;
        store.get_message(cid, &assistant.id)?
    };
    if let Some(error) = error {
        send(ChatEvent::Failed {
            code: "cloud_image".into(),
            error,
            message: Some(message),
        });
    } else {
        send(ChatEvent::Finished { message });
    }
    Ok(())
}

/// Meta of a cloud image that did not finish: a cancelled one says why and
/// keeps the user message so the card can offer "Responder à mensagem".
fn failed_meta(
    model: &str,
    prompt: &str,
    user_message_id: &str,
    error: &str,
    cancelled: Option<crate::image::CancelReason>,
) -> serde_json::Value {
    match cancelled {
        Some(reason) => json!({
            "type": "image",
            "status": "cancelled",
            "model": model,
            "request": prompt,
            "cancelReason": reason.name(),
            "userMessageId": user_message_id,
        }),
        None => json!({"type":"image","status":"failed","model":model,"error":error}),
    }
}

fn reference_mime(bytes: &[u8]) -> Option<&'static str> {
    if bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
        Some("image/png")
    } else if bytes.starts_with(&[0xff, 0xd8, 0xff]) {
        Some("image/jpeg")
    } else if bytes.starts_with(b"RIFF") && bytes.get(8..12) == Some(b"WEBP") {
        Some("image/webp")
    } else {
        None
    }
}

fn needs_reference(text: &str) -> bool {
    let text = buro_capability_router::normalize(text);
    [
        "meu rosto",
        "minha foto",
        "foto anterior",
        "imagem anterior",
        "essa foto",
        "esta foto",
    ]
    .iter()
    .any(|s| text.contains(s))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn reference_requires_supported_bytes_not_a_filename() {
        assert_eq!(reference_mime(b"\x89PNG\r\n\x1a\n"), Some("image/png"));
        assert_eq!(reference_mime(b"not an image"), None);
        assert_eq!(reference_mime(b"GIF89a"), None);
        assert!(needs_reference("Crie uma foto com meu rosto"));
        assert!(!needs_reference("Crie uma paisagem"));
    }

    #[test]
    fn a_cancelled_cloud_image_says_why_and_can_be_answered() {
        use crate::image::CancelReason;
        let m = failed_meta(
            "gpt-image-1",
            "um gato",
            "u1",
            "cancelled",
            Some(CancelReason::Stop),
        );
        assert_eq!(m["status"], "cancelled");
        assert_eq!(m["cancelReason"], "stop");
        assert_eq!(m["userMessageId"], "u1");
        assert_eq!(m["request"], "um gato");
        let m = failed_meta(
            "gpt-image-1",
            "um gato",
            "u1",
            "x",
            Some(CancelReason::NewMessage),
        );
        assert_eq!(m["cancelReason"], "newMessage");
        let m = failed_meta("gpt-image-1", "um gato", "u1", "chave inválida", None);
        assert_eq!(m["status"], "failed");
        assert!(m.get("userMessageId").is_none());
    }
}
