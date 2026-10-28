//! Chat orchestration: route → pick model → stream → persist.

use crate::commands::conversations::DEFAULT_TITLE;
use crate::error::{CmdResult, CommandError};
use crate::settings::AppSettings;
use crate::state::{AppState, RuntimeModel};
use buro_capability_router::{plan, ExecutionPlan, Intent, RouterInput};
use buro_conversations::{Execution, Message, MessageStatus, Role};
use buro_core::{Capability, RuntimeKind};
use buro_model_registry::normalize_ollama_ref;
use buro_recommendation::{recommend, Preferences, RecommendationInput};
use buro_runtime::{ChatMessage, ChatRequest, ChatRole, RuntimeError};
use serde::Serialize;
use std::collections::HashMap;
use std::sync::Mutex;
use std::time::{Duration, Instant};
use tauri::ipc::Channel;
use tauri::State;
use tokio_util::sync::CancellationToken;

const MAX_INPUT_CHARS: usize = 100_000;
/// Rough history budget; ~4 chars per token keeps us inside small contexts.
const HISTORY_CHAR_BUDGET: usize = 24_000;
const PERSIST_INTERVAL: Duration = Duration::from_millis(1500);

#[derive(Clone, Serialize)]
#[serde(
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    tag = "event",
    content = "data"
)]
pub enum ChatEvent {
    /// The user message was stored and generation started.
    Started {
        user_message: Message,
        assistant_message_id: String,
        model: String,
        runtime: RuntimeKind,
        plan: ExecutionPlan,
    },
    Delta {
        text: String,
    },
    /// BURO-generated informational message (missing capability, etc.).
    Notice {
        message: Message,
    },
    Finished {
        message: Message,
    },
    Failed {
        code: String,
        error: String,
        message: Option<Message>,
    },
}

pub fn capability_label(c: Capability) -> &'static str {
    match c {
        Capability::Chat => "conversa",
        Capability::Reasoning => "raciocínio",
        Capability::Coding => "programação",
        Capability::Tools => "uso de ferramentas",
        Capability::Vision => "visão (entender imagens)",
        Capability::ImageGeneration => "geração de imagens",
        Capability::ImageEditing => "edição de imagens",
        Capability::SpeechToText => "transcrição de áudio",
        Capability::TextToSpeech => "leitura em voz alta",
        Capability::VideoGeneration => "geração de vídeo",
        Capability::Embeddings => "busca semântica",
        Capability::Reranking => "reordenação de resultados",
        Capability::BrowserAgent => "navegação automática na web",
        Capability::ComputerUse => "controle do computador",
        Capability::WebSearch => "pesquisa na web",
    }
}

/// Short single-line title from the first message.
pub fn derive_title(text: &str) -> String {
    let line = text
        .lines()
        .map(str::trim)
        .find(|l| !l.is_empty())
        .unwrap_or(DEFAULT_TITLE);
    let mut t: String = line.chars().take(60).collect();
    if line.chars().count() > 60 {
        t.push('…');
    }
    t
}

pub fn strip_thinking(s: &str) -> String {
    let mut out = String::new();
    let mut rest = s;
    while let Some(start) = rest.find("<think>") {
        out.push_str(&rest[..start]);
        match rest[start..].find("</think>") {
            Some(end) => rest = &rest[start + end + "</think>".len()..],
            None => return out.trim().to_string(),
        }
    }
    out.push_str(rest);
    out.trim().to_string()
}

fn system_prompt() -> String {
    format!(
        "Você é o BURO, um assistente de IA que roda localmente no computador do usuário. \
         Responda no mesmo idioma do usuário, de forma clara e útil, usando Markdown quando ajudar. \
         Você não tem acesso à internet nem a arquivos do usuário nesta versão; se perguntarem sobre \
         fatos recentes, avise que seu conhecimento pode estar desatualizado. Data de hoje: {}.",
        chrono::Local::now().format("%Y-%m-%d")
    )
}

/// Builds the prompt history: newest messages that fit the budget, with
/// reasoning blocks removed, in chronological order.
pub fn build_history(messages: &[Message]) -> Vec<ChatMessage> {
    let mut picked = Vec::new();
    let mut used = 0;
    for m in messages.iter().rev() {
        let role = match m.role {
            Role::User => ChatRole::User,
            Role::Assistant => ChatRole::Assistant,
            _ => continue,
        };
        if m.role == Role::Assistant && m.status == MessageStatus::Error {
            continue;
        }
        let content = if role == ChatRole::Assistant {
            strip_thinking(&m.content)
        } else {
            m.content.clone()
        };
        if content.is_empty() {
            continue;
        }
        used += content.len();
        if used > HISTORY_CHAR_BUDGET && !picked.is_empty() {
            break;
        }
        picked.push(ChatMessage { role, content });
    }
    picked.reverse();
    picked
}

/// Picks the model for a text capability.
///
/// Manual mode uses the user's model when it is installed. Automatic mode
/// prefers models whose catalog entry has the primary capability, then the
/// best hardware fit.
pub fn select_model(
    installed: &[RuntimeModel],
    primary: Capability,
    settings: &AppSettings,
    explicit: Option<&str>,
    caps_of: &dyn Fn(&str) -> Vec<Capability>,
    fit_score: &HashMap<String, f64>,
) -> Option<RuntimeModel> {
    let text_models: Vec<&RuntimeModel> = installed
        .iter()
        .filter(|m| {
            caps_of(&m.model.name)
                .iter()
                .any(|c| c.is_text_generation())
        })
        .collect();
    let find = |name: &str| {
        let n = normalize_ollama_ref(name);
        text_models
            .iter()
            .find(|m| normalize_ollama_ref(&m.model.name) == n)
            .map(|m| (*m).clone())
    };
    if let Some(found) = explicit.and_then(find) {
        return Some(found);
    }
    if !settings.auto_mode {
        if let Some(found) = settings.chat_model.as_deref().and_then(find) {
            return Some(found);
        }
    }
    text_models
        .into_iter()
        .max_by(|a, b| {
            let score = |m: &RuntimeModel| {
                let caps = caps_of(&m.model.name);
                let mut s = fit_score
                    .get(&normalize_ollama_ref(&m.model.name))
                    .copied()
                    .unwrap_or(40.0);
                if primary != Capability::Chat && caps.contains(&primary) {
                    s += 60.0;
                }
                s
            };
            score(a).total_cmp(&score(b))
        })
        .cloned()
}

fn friendly_error(e: &RuntimeError) -> (String, String) {
    let (code, msg) = match e {
        RuntimeError::NotInstalled => ("runtime_not_installed", "O Ollama não está instalado. Instale-o em Configurações → Avançado.".to_string()),
        RuntimeError::NotRunning | RuntimeError::StartFailed(_) => ("runtime_not_running", "Não foi possível falar com o Ollama. Verifique se ele está em execução.".to_string()),
        RuntimeError::ModelNotFound(_) => ("model_not_found", "O modelo selecionado não está instalado.".to_string()),
        RuntimeError::Remote(m) if m.to_ascii_lowercase().contains("memory") => (
            "out_of_memory",
            "O modelo não coube na memória disponível. Feche outros programas ou escolha um modelo menor.".to_string(),
        ),
        other => ("runtime", format!("O modelo falhou ao responder: {other}")),
    };
    (code.to_string(), msg)
}

fn notice_for(plan: &ExecutionPlan) -> String {
    let caps: Vec<&str> = plan.missing.iter().map(|c| capability_label(*c)).collect();
    format!(
        "Este pedido precisa de **{}**. Essa capacidade ainda **não está implementada** nesta versão do BURO \
         (planejada para as próximas fases), então nada foi executado.",
        caps.join(", ")
    )
}

#[tauri::command]
pub async fn send_message(
    state: State<'_, AppState>,
    conversation_id: String,
    text: String,
    model: Option<String>,
    on_event: Channel<ChatEvent>,
) -> CmdResult<()> {
    let text = text.trim().to_string();
    if text.is_empty() {
        return Err(CommandError::invalid("Mensagem vazia."));
    }
    if text.chars().count() > MAX_INPUT_CHARS {
        return Err(CommandError::invalid("Mensagem muito longa."));
    }
    let send = |ev: ChatEvent| {
        if let Err(e) = on_event.send(ev) {
            tracing::debug!(error = %e, "chat channel closed");
        }
    };

    // 1. Persist the user message; name the conversation after it.
    let (user_message, history) = {
        let store = state.store()?;
        let conv = store.get_conversation(&conversation_id)?;
        if conv.title == DEFAULT_TITLE {
            store.rename_conversation(&conversation_id, &derive_title(&text))?;
        }
        let user_message =
            store.add_message(&conversation_id, Role::User, &text, MessageStatus::Complete)?;
        (user_message, store.list_messages(&conversation_id)?)
    };

    // 2. Route.
    let settings = state.settings()?;
    let mut installed = state.installed_models().await;
    if installed.is_empty()
        && !buro_runtime::RuntimeAdapter::health_check(state.ollama.as_ref()).await
    {
        // Lazy start: the runtime only runs when it is needed.
        if buro_runtime::RuntimeAdapter::start(state.ollama.as_ref())
            .await
            .is_ok()
        {
            installed = state.installed_models().await;
        }
    }
    let available = state.available_capabilities(&installed);
    let exec_plan = plan(&RouterInput {
        message: &text,
        attachments: &[],
        available: &available,
    });
    tracing::info!(intent = ?exec_plan.intent, missing = ?exec_plan.missing, "routed message");

    let web_only_missing = exec_plan.intent == Intent::CurrentInformation
        && exec_plan.missing == vec![Capability::WebSearch];
    if !exec_plan.missing.is_empty() && !web_only_missing {
        let content = if exec_plan.missing.contains(&Capability::Chat) {
            "Nenhum modelo de conversa está instalado ainda. Abra **Configurações → Modelos** para instalar o modelo recomendado para o seu computador.".to_string()
        } else {
            notice_for(&exec_plan)
        };
        let notice = {
            let store = state.store()?;
            let m = store.add_message(
                &conversation_id,
                Role::Notice,
                &content,
                MessageStatus::Complete,
            )?;
            store.record_execution(&Execution {
                id: uuid::Uuid::new_v4().to_string(),
                message_id: m.id.clone(),
                plan: serde_json::to_value(&exec_plan)?,
                model: None,
                runtime: None,
                locality: "LOCAL".into(),
                prompt_tokens: None,
                completion_tokens: None,
                latency_ms: None,
                first_token_ms: None,
                error: Some("capability_unavailable".into()),
                created_at: chrono::Utc::now(),
            })?;
            store
                .list_messages(&conversation_id)?
                .into_iter()
                .find(|x| x.id == m.id)
                .unwrap_or(m)
        };
        send(ChatEvent::Notice { message: notice });
        return Ok(());
    }
    if web_only_missing {
        let store = state.store()?;
        let m = store.add_message(
            &conversation_id,
            Role::Notice,
            "A pesquisa na web ainda não está disponível no BURO. A resposta abaixo usa apenas o conhecimento do modelo local e **pode estar desatualizada**.",
            MessageStatus::Complete,
        )?;
        send(ChatEvent::Notice { message: m });
    }

    // 3. Pick the model.
    let fit_score: HashMap<String, f64> = match (state.cached_hardware(), state.registry.read()) {
        (Some(hw), Ok(reg)) => {
            let names: Vec<String> = installed.iter().map(|m| m.model.name.clone()).collect();
            recommend(&RecommendationInput {
                hardware: &hw,
                capability: Capability::Chat,
                models: reg.models(),
                installed: &names,
                free_disk: None,
                available_runtimes: None,
                preferences: Preferences::default(),
            })
            .into_iter()
            .filter_map(|r| r.ollama_ref.map(|o| (normalize_ollama_ref(&o), r.score)))
            .collect()
        }
        _ => HashMap::new(),
    };
    let caps_of = |n: &str| state.capabilities_of(n);
    let chosen = select_model(
        &installed,
        exec_plan.primary,
        &settings,
        model.as_deref(),
        &caps_of,
        &fit_score,
    )
    .ok_or_else(|| CommandError::new("no_model", "Nenhum modelo de conversa disponível."))?;
    let adapter = state.adapter(chosen.runtime);

    // 4. Assistant placeholder + generation token.
    let assistant = state.store()?.add_message(
        &conversation_id,
        Role::Assistant,
        "",
        MessageStatus::Streaming,
    )?;
    let token = CancellationToken::new();
    if let Ok(mut g) = state.generations.lock() {
        if let Some(prev) = g.insert(conversation_id.clone(), token.clone()) {
            prev.cancel();
        }
    }
    send(ChatEvent::Started {
        user_message,
        assistant_message_id: assistant.id.clone(),
        model: chosen.model.name.clone(),
        runtime: chosen.runtime,
        plan: exec_plan.clone(),
    });

    let mut messages = vec![ChatMessage {
        role: ChatRole::System,
        content: system_prompt(),
    }];
    messages.extend(build_history(&history));
    let request = ChatRequest {
        model: chosen.model.name.clone(),
        messages,
        temperature: None,
        num_ctx: None,
    };

    // 5. Stream, persisting partial output periodically so a crash loses
    // at most a second or two of text.
    let started = Instant::now();
    let first_token: Mutex<Option<Duration>> = Mutex::new(None);
    let buffer = Mutex::new((String::new(), Instant::now()));
    let on_delta = |t: &str| {
        if let Ok(mut ft) = first_token.lock() {
            ft.get_or_insert_with(|| started.elapsed());
        }
        send(ChatEvent::Delta {
            text: t.to_string(),
        });
        if let Ok(mut b) = buffer.lock() {
            b.0.push_str(t);
            if b.1.elapsed() >= PERSIST_INTERVAL {
                b.1 = Instant::now();
                if let Ok(store) = state.store() {
                    let _ = store.update_message(&assistant.id, &b.0, MessageStatus::Streaming);
                }
            }
        }
    };
    let mut result = adapter
        .chat_stream(request.clone(), &on_delta, token.clone())
        .await;
    // Runtime failure recovery: if the server went away, restart once and retry.
    if matches!(result, Err(RuntimeError::NotRunning)) && chosen.runtime == RuntimeKind::Ollama {
        tracing::warn!("ollama not reachable mid-chat; restarting and retrying once");
        if adapter.start().await.is_ok() {
            result = adapter.chat_stream(request, &on_delta, token.clone()).await;
        }
    }
    if let Ok(mut g) = state.generations.lock() {
        g.remove(&conversation_id);
    }
    let latency_ms = started.elapsed().as_millis() as i64;
    let first_token_ms = first_token
        .lock()
        .ok()
        .and_then(|f| *f)
        .map(|d| d.as_millis() as i64);
    let partial = buffer.lock().map(|b| b.0.clone()).unwrap_or_default();

    let (content, status, error, prompt_tokens, completion_tokens) = match &result {
        Ok(out) => (
            out.content.clone(),
            if out.cancelled {
                MessageStatus::Cancelled
            } else {
                MessageStatus::Complete
            },
            None,
            out.prompt_tokens.map(|v| v as i64),
            out.completion_tokens.map(|v| v as i64),
        ),
        Err(e) => (
            partial,
            MessageStatus::Error,
            Some(e.to_string()),
            None,
            None,
        ),
    };

    let final_message = {
        let store = state.store()?;
        store.update_message(&assistant.id, &content, status)?;
        store.record_execution(&Execution {
            id: uuid::Uuid::new_v4().to_string(),
            message_id: assistant.id.clone(),
            plan: serde_json::to_value(&exec_plan)?,
            model: Some(chosen.model.name.clone()),
            runtime: Some(chosen.runtime.to_string()),
            locality: "LOCAL".into(),
            prompt_tokens,
            completion_tokens,
            latency_ms: Some(latency_ms),
            first_token_ms,
            error: error.clone(),
            created_at: chrono::Utc::now(),
        })?;
        store
            .list_messages(&conversation_id)?
            .into_iter()
            .find(|m| m.id == assistant.id)
            .ok_or_else(|| CommandError::internal("assistant message vanished"))?
    };

    match result {
        Ok(_) => send(ChatEvent::Finished {
            message: final_message,
        }),
        Err(e) => {
            tracing::error!(error = %e, model = %chosen.model.name, "generation failed");
            let (code, msg) = friendly_error(&e);
            send(ChatEvent::Failed {
                code,
                error: msg,
                message: Some(final_message),
            });
        }
    }
    Ok(())
}

#[tauri::command]
pub fn stop_generation(state: State<'_, AppState>, conversation_id: String) -> CmdResult<bool> {
    let token = state
        .generations
        .lock()
        .ok()
        .and_then(|g| g.get(&conversation_id).cloned());
    Ok(match token {
        Some(t) => {
            t.cancel();
            true
        }
        None => false,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use buro_runtime::InstalledModel;

    fn rm(name: &str) -> RuntimeModel {
        RuntimeModel {
            runtime: RuntimeKind::Ollama,
            model: InstalledModel {
                name: name.into(),
                size: 1,
                digest: None,
                family: None,
                parameter_size: None,
                quantization: None,
                modified_at: None,
            },
        }
    }

    fn caps(n: &str) -> Vec<Capability> {
        match n {
            "coder:7b" => vec![Capability::Chat, Capability::Coding],
            "nomic-embed-text:latest" => vec![Capability::Embeddings],
            _ => vec![Capability::Chat],
        }
    }

    #[test]
    fn auto_mode_prefers_specialist_for_coding() {
        let installed = vec![rm("general:8b"), rm("coder:7b")];
        let scores = HashMap::from([
            ("general:8b".to_string(), 150.0),
            ("coder:7b".to_string(), 120.0),
        ]);
        let s = AppSettings::default();
        let chat = select_model(&installed, Capability::Chat, &s, None, &caps, &scores).unwrap();
        assert_eq!(chat.model.name, "general:8b");
        let code = select_model(&installed, Capability::Coding, &s, None, &caps, &scores).unwrap();
        assert_eq!(code.model.name, "coder:7b");
    }

    #[test]
    fn manual_mode_uses_selected_model() {
        let installed = vec![rm("general:8b"), rm("coder:7b")];
        let s = AppSettings {
            auto_mode: false,
            chat_model: Some("coder:7b".into()),
            ..Default::default()
        };
        let m = select_model(
            &installed,
            Capability::Chat,
            &s,
            None,
            &caps,
            &HashMap::new(),
        )
        .unwrap();
        assert_eq!(m.model.name, "coder:7b");
    }

    #[test]
    fn embeddings_never_chat() {
        let installed = vec![rm("nomic-embed-text:latest")];
        assert!(select_model(
            &installed,
            Capability::Chat,
            &AppSettings::default(),
            None,
            &caps,
            &HashMap::new()
        )
        .is_none());
    }

    #[test]
    fn title_and_thinking() {
        assert_eq!(derive_title("\n  Olá mundo\nsegunda linha"), "Olá mundo");
        assert_eq!(derive_title(&"a".repeat(80)).chars().count(), 61);
        assert_eq!(strip_thinking("<think>x</think> Oi"), "Oi");
    }

    #[test]
    fn history_respects_roles_and_strips_thinking() {
        let mk = |role, content: &str, status| Message {
            id: content.into(),
            conversation_id: "c".into(),
            role,
            content: content.into(),
            status,
            created_at: chrono::Utc::now(),
            execution: None,
        };
        let msgs = vec![
            mk(Role::User, "oi", MessageStatus::Complete),
            mk(Role::Notice, "aviso", MessageStatus::Complete),
            mk(
                Role::Assistant,
                "<think>hm</think>olá",
                MessageStatus::Complete,
            ),
            mk(Role::Assistant, "falhou", MessageStatus::Error),
            mk(Role::User, "tudo bem?", MessageStatus::Complete),
        ];
        let h = build_history(&msgs);
        let contents: Vec<&str> = h.iter().map(|m| m.content.as_str()).collect();
        assert_eq!(contents, vec!["oi", "olá", "tudo bem?"]);
    }
}
