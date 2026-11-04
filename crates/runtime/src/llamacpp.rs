use crate::adapter::*;
use crate::ndjson::NdjsonDecoder;
use crate::process::find_executable;
use async_trait::async_trait;
use buro_core::RuntimeKind;
use futures_util::StreamExt;
use serde::Deserialize;
use serde_json::json;
use std::time::Duration;
use tokio_util::sync::CancellationToken;

pub const DEFAULT_ENDPOINT: &str = "http://127.0.0.1:8080";

/// Adapter for an already running `llama-server` (llama.cpp) through its
/// OpenAI-compatible API. Model download/management for llama.cpp is not
/// implemented yet; this adapter exists so chat can fall back to llama.cpp
/// and so the abstraction is exercised by a second runtime.
pub struct LlamaCppAdapter {
    endpoint: String,
    client: reqwest::Client,
    probe: reqwest::Client,
}

impl LlamaCppAdapter {
    pub fn from_env() -> Self {
        Self::new(
            std::env::var("BURO_LLAMACPP_URL")
                .ok()
                .filter(|s| !s.trim().is_empty())
                .unwrap_or_else(|| DEFAULT_ENDPOINT.to_string()),
        )
    }

    pub fn new(endpoint: impl Into<String>) -> Self {
        Self {
            endpoint: endpoint.into().trim_end_matches('/').to_string(),
            client: reqwest::Client::builder()
                .connect_timeout(Duration::from_secs(5))
                .build()
                .unwrap_or_default(),
            probe: reqwest::Client::builder()
                .connect_timeout(Duration::from_millis(800))
                .timeout(Duration::from_secs(3))
                .build()
                .unwrap_or_default(),
        }
    }

    fn url(&self, path: &str) -> String {
        format!("{}{}", self.endpoint, path)
    }
}

#[derive(Deserialize)]
struct ModelsResponse {
    #[serde(default)]
    data: Vec<ModelEntry>,
}

#[derive(Deserialize)]
struct ModelEntry {
    id: String,
}

#[derive(Deserialize)]
struct SseChunk {
    #[serde(default)]
    choices: Vec<SseChoice>,
    usage: Option<Usage>,
}

#[derive(Deserialize)]
struct SseChoice {
    delta: Option<SseDelta>,
    finish_reason: Option<String>,
}

#[derive(Deserialize)]
struct SseDelta {
    content: Option<String>,
    reasoning_content: Option<String>,
}

#[derive(Deserialize)]
struct Usage {
    prompt_tokens: Option<u64>,
    completion_tokens: Option<u64>,
}

#[async_trait]
impl RuntimeAdapter for LlamaCppAdapter {
    fn kind(&self) -> RuntimeKind {
        RuntimeKind::LlamaCpp
    }

    fn capabilities(&self) -> RuntimeCapabilities {
        RuntimeCapabilities {
            can_pull: false,
            can_delete: false,
            can_stream_chat: true,
            can_report_memory: false,
            can_unload: false,
        }
    }

    async fn detect(&self) -> RuntimeStatus {
        let exe = find_executable("llama-server", &[]);
        let running = self.health_check().await;
        RuntimeStatus {
            kind: RuntimeKind::LlamaCpp,
            installed: exe.is_some() || running,
            running,
            version: None,
            executable: exe.map(|p| p.display().to_string()),
            endpoint: self.endpoint.clone(),
            managed: false,
        }
    }

    fn install_url(&self) -> &'static str {
        "https://github.com/ggml-org/llama.cpp/releases"
    }

    async fn start(&self) -> RuntimeResult<()> {
        if self.health_check().await {
            Ok(())
        } else {
            Err(RuntimeError::Unsupported(
                "starting llama-server requires a model file (planned)",
            ))
        }
    }

    async fn stop(&self) -> RuntimeResult<()> {
        Ok(())
    }

    async fn health_check(&self) -> bool {
        match self.probe.get(self.url("/health")).send().await {
            Ok(r) => r.status().is_success(),
            Err(_) => false,
        }
    }

    async fn list_models(&self) -> RuntimeResult<Vec<InstalledModel>> {
        let resp = self
            .client
            .get(self.url("/v1/models"))
            .send()
            .await
            .map_err(|e| {
                if e.is_connect() {
                    RuntimeError::NotRunning
                } else {
                    RuntimeError::Network(e)
                }
            })?;
        let models: ModelsResponse = resp.error_for_status()?.json().await?;
        Ok(models
            .data
            .into_iter()
            .map(|m| InstalledModel {
                name: m.id,
                size: 0,
                digest: None,
                family: None,
                parameter_size: None,
                quantization: None,
                modified_at: None,
            })
            .collect())
    }

    async fn loaded_models(&self) -> RuntimeResult<Vec<LoadedModel>> {
        Err(RuntimeError::Unsupported("llama.cpp memory reporting"))
    }

    async fn pull_model(
        &self,
        _model: &str,
        _on_progress: &(dyn Fn(PullProgress) + Send + Sync),
        _cancel: CancellationToken,
    ) -> RuntimeResult<()> {
        Err(RuntimeError::Unsupported("llama.cpp model download"))
    }

    async fn delete_model(&self, _model: &str) -> RuntimeResult<()> {
        Err(RuntimeError::Unsupported("llama.cpp model removal"))
    }

    async fn load_model(&self, _model: &str) -> RuntimeResult<()> {
        Err(RuntimeError::Unsupported("llama.cpp model loading"))
    }

    async fn unload_model(&self, _model: &str) -> RuntimeResult<()> {
        Err(RuntimeError::Unsupported("llama.cpp model unloading"))
    }

    async fn chat_stream(
        &self,
        request: ChatRequest,
        on_delta: &(dyn for<'a> Fn(&'a str) + Send + Sync),
        cancel: CancellationToken,
    ) -> RuntimeResult<ChatOutcome> {
        let body = json!({
            "model": request.model,
            "messages": request.messages,
            "stream": true,
            "temperature": request.temperature,
            "stream_options": { "include_usage": true },
        });
        let mut out = ChatOutcome::default();
        if cancel.is_cancelled() {
            out.cancelled = true;
            return Ok(out);
        }
        let sent = tokio::select! {
            biased;
            _ = cancel.cancelled() => {
                out.cancelled = true;
                return Ok(out);
            }
            r = self.client.post(self.url("/v1/chat/completions")).json(&body).send() => r,
        };
        let resp = sent.map_err(|e| {
            if e.is_connect() {
                RuntimeError::NotRunning
            } else {
                RuntimeError::Network(e)
            }
        })?;
        if !resp.status().is_success() {
            let s = resp.status();
            return Err(RuntimeError::Remote(format!(
                "{s}: {}",
                resp.text().await.unwrap_or_default()
            )));
        }
        let mut stream = resp.bytes_stream();
        let mut decoder = NdjsonDecoder::new();
        let mut in_thinking = false;
        loop {
            let next = tokio::select! {
                biased;
                _ = cancel.cancelled() => { out.cancelled = true; return Ok(out); }
                n = stream.next() => n,
            };
            let lines = match next {
                Some(Ok(b)) => decoder.push(&b),
                Some(Err(e)) => return Err(RuntimeError::Network(e)),
                None => return Ok(out),
            };
            for line in lines {
                let Some(data) = line.strip_prefix("data:").map(str::trim) else {
                    continue;
                };
                if data == "[DONE]" {
                    if in_thinking {
                        out.content.push_str("</think>");
                        on_delta("</think>");
                    }
                    return Ok(out);
                }
                let chunk: SseChunk = serde_json::from_str(data)
                    .map_err(|e| RuntimeError::Protocol(format!("{e}: {data}")))?;
                if let Some(u) = chunk.usage {
                    out.prompt_tokens = u.prompt_tokens;
                    out.completion_tokens = u.completion_tokens;
                }
                for c in chunk.choices {
                    if let Some(d) = c.delta {
                        if let Some(r) = d.reasoning_content.filter(|r| !r.is_empty()) {
                            if !in_thinking {
                                out.content.push_str("<think>");
                                on_delta("<think>");
                                in_thinking = true;
                            }
                            out.content.push_str(&r);
                            on_delta(&r);
                        }
                        if let Some(t) = d.content.filter(|t| !t.is_empty()) {
                            if in_thinking {
                                out.content.push_str("</think>");
                                on_delta("</think>");
                                in_thinking = false;
                            }
                            out.content.push_str(&t);
                            on_delta(&t);
                        }
                    }
                    if c.finish_reason.is_some() {
                        out.done_reason = c.finish_reason;
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{Duration, Instant};

    fn chat_req() -> ChatRequest {
        ChatRequest {
            model: "m".into(),
            messages: vec![],
            temperature: None,
            num_ctx: None,
            think: None,
            images: vec![],
            num_gpu: None,
        }
    }

    #[tokio::test]
    async fn already_cancelled_chat_does_not_connect() {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let adapter = LlamaCppAdapter::new(format!("http://{addr}"));
        let cancel = CancellationToken::new();
        cancel.cancel();
        let started = Instant::now();
        let out = tokio::time::timeout(
            Duration::from_secs(1),
            adapter.chat_stream(chat_req(), &|_| {}, cancel),
        )
        .await
        .expect("cancel must return without waiting for the server")
        .unwrap();
        assert!(out.cancelled);
        assert!(started.elapsed() < Duration::from_millis(500));
    }
}
