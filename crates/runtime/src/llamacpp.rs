use crate::adapter::*;
use crate::ndjson::NdjsonDecoder;
use crate::process::find_executable;
use crate::tool_args;
use async_trait::async_trait;
use buro_core::RuntimeKind;
use futures_util::StreamExt;
use serde::Deserialize;
use serde_json::json;
use std::time::Duration;
use tokio_util::sync::CancellationToken;

pub const DEFAULT_ENDPOINT: &str = "http://127.0.0.1:8080";

/// HTTP client for a `llama-server` (llama.cpp) through its OpenAI-compatible
/// API: streaming chat, function calling and images.
///
/// On its own it talks to a server that is already running (e.g. one the
/// user started, via `BURO_LLAMACPP_URL`). BURO's own engine (`buro-llama`)
/// starts and supervises `llama-server` and uses this client to talk to it.
#[derive(Clone)]
pub struct LlamaCppAdapter {
    endpoint: String,
    api_key: Option<String>,
    /// See [`Self::with_slot`].
    slot: Option<u32>,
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
            api_key: None,
            slot: None,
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

    /// Bearer key the server was started with (`--api-key`).
    pub fn with_api_key(mut self, key: impl Into<String>) -> Self {
        self.api_key = Some(key.into());
        self
    }

    /// Always the server's slot `slot`, when it has more than one: the
    /// others are for other programs.
    pub fn with_slot(mut self, slot: u32) -> Self {
        self.slot = Some(slot);
        self
    }

    pub fn endpoint(&self) -> &str {
        &self.endpoint
    }

    /// Key for requests made outside this client (BURO's local API).
    pub fn api_key(&self) -> Option<&str> {
        self.api_key.as_deref()
    }

    fn url(&self, path: &str) -> String {
        format!("{}{}", self.endpoint, path)
    }

    fn post(&self, path: &str) -> reqwest::RequestBuilder {
        let req = self.client.post(self.url(path));
        match &self.api_key {
            Some(k) => req.bearer_auth(k),
            None => req,
        }
    }

    /// `/health` answers 200 once the model is loaded (503 while loading).
    pub async fn is_ready(&self) -> bool {
        match self.probe.get(self.url("/health")).send().await {
            Ok(r) => r.status().is_success(),
            Err(_) => false,
        }
    }

    /// Saves (`save`) or loads (`restore`) the KV cache of the slot BURO's
    /// own conversations use to a file inside the server's `--slot-save-path`. Returns the
    /// tokens saved or restored.
    pub async fn slot_file(&self, action: &str, filename: &str) -> RuntimeResult<u64> {
        let resp = self
            .post(&format!("/slots/0?action={action}"))
            .json(&serde_json::json!({ "filename": filename }))
            .send()
            .await
            .map_err(connect_error)?;
        let status = resp.status();
        let text = resp.text().await.unwrap_or_default();
        if !status.is_success() {
            let msg = error_message(&text).unwrap_or(text);
            return Err(RuntimeError::Remote(format!("{status}: {msg}")));
        }
        let v: serde_json::Value =
            serde_json::from_str(&text).map_err(|e| RuntimeError::Protocol(e.to_string()))?;
        Ok(v.get("n_saved")
            .or_else(|| v.get("n_restored"))
            .and_then(serde_json::Value::as_u64)
            .unwrap_or(0))
    }

    async fn post_stream(&self, mut body: serde_json::Value) -> RuntimeResult<reqwest::Response> {
        if let Some(slot) = self.slot {
            body["id_slot"] = slot.into();
        }
        let resp = self
            .post("/v1/chat/completions")
            .json(&body)
            .send()
            .await
            .map_err(connect_error)?;
        let status = resp.status();
        if status.is_success() {
            return Ok(resp);
        }
        let text = resp.text().await.unwrap_or_default();
        let msg = error_message(&text).unwrap_or(text);
        Err(RuntimeError::Remote(format!("{status}: {msg}")))
    }
}

/// End-of-turn markers of the common chat formats. A GGUF whose template
/// and end token disagree (WizardLM-2 printed "<|im_end|>") stops at them
/// instead of writing them into the answer.
const STOP_MARKERS: [&str; 6] = [
    "<|im_end|>",
    "<|eot_id|>",
    "<|end|>",
    "<end_of_turn>",
    "<|endoftext|>",
    "<|im_start|>",
];

/// Temperature of an agent step when the person set none. The engine's own
/// default (0.8) is for prose; a call has one right form.
const TOOLS_TEMPERATURE: f32 = 0.2;

pub(crate) fn connect_error(e: reqwest::Error) -> RuntimeError {
    if e.is_connect() {
        RuntimeError::NotRunning
    } else {
        RuntimeError::Network(e)
    }
}

/// `{"error": {"message": …}}` (OpenAI style) or `{"error": "…"}`.
pub(crate) fn error_message(text: &str) -> Option<String> {
    let v: serde_json::Value = serde_json::from_str(text).ok()?;
    let e = v.get("error")?;
    e.get("message")
        .and_then(|m| m.as_str())
        .or_else(|| e.as_str())
        .map(String::from)
}

/// MIME type of a base64 image from its first bytes (PNG, JPEG, GIF, WebP).
/// The person's generation settings as llama-server fields.
pub fn apply_sampling(body: &mut serde_json::Value, s: &Sampling) {
    if let Some(v) = s.top_p {
        body["top_p"] = json!(v);
    }
    if let Some(v) = s.top_k {
        body["top_k"] = json!(v);
    }
    if let Some(v) = s.min_p {
        body["min_p"] = json!(v);
    }
    if let Some(v) = s.repeat_penalty {
        body["repeat_penalty"] = json!(v);
    }
    if let Some(v) = s.max_tokens {
        body["max_tokens"] = json!(v);
    }
    if let Some(v) = s.seed {
        body["seed"] = json!(v);
    }
}

pub fn image_mime(b64: &str) -> &'static str {
    if b64.starts_with("/9j/") {
        "image/jpeg"
    } else if b64.starts_with("R0lG") {
        "image/gif"
    } else if b64.starts_with("UklG") {
        "image/webp"
    } else {
        "image/png"
    }
}

/// OpenAI content: plain text, or text plus `image_url` parts.
pub(crate) fn content_with_images(text: &str, images: &[String]) -> serde_json::Value {
    if images.is_empty() {
        return json!(text);
    }
    let mut parts = vec![json!({ "type": "text", "text": text })];
    parts.extend(images.iter().map(|b| {
        json!({ "type": "image_url",
                "image_url": { "url": format!("data:{};base64,{b}", image_mime(b)) } })
    }));
    json!(parts)
}

/// Converts BURO's tool-using conversation to OpenAI messages. Tool calls
/// get synthetic ids and each `tool` message answers the oldest call that
/// is still unanswered, which is the order the agent executes them in.
pub fn openai_messages(messages: &[AgentMessage]) -> Vec<serde_json::Value> {
    let mut pending: std::collections::VecDeque<String> = Default::default();
    let mut out = Vec::with_capacity(messages.len());
    for (i, m) in messages.iter().enumerate() {
        let mut o =
            json!({ "role": m.role, "content": content_with_images(&m.content, &m.images) });
        if !m.tool_calls.is_empty() {
            let calls: Vec<serde_json::Value> = m
                .tool_calls
                .iter()
                .enumerate()
                .map(|(k, c)| {
                    let id = format!("call_{i}_{k}");
                    pending.push_back(id.clone());
                    json!({ "id": id, "type": "function",
                            "function": { "name": c.name,
                                          "arguments": tool_args::for_history(&c.arguments).to_string() } })
                })
                .collect();
            o["tool_calls"] = json!(calls);
        }
        if m.role == "tool" {
            o["tool_call_id"] = json!(pending.pop_front().unwrap_or_else(|| format!("call_{i}")));
            if let Some(t) = &m.tool_name {
                o["name"] = json!(t);
            }
        }
        out.push(o);
    }
    out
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
pub(crate) struct SseChunk {
    #[serde(default)]
    pub(crate) choices: Vec<SseChoice>,
    pub(crate) usage: Option<Usage>,
    /// llama-server's own measurements, in the last chunk. Kept as raw JSON:
    /// another server's field of the same name must not break the answer.
    #[serde(default)]
    timings: serde_json::Value,
    /// llama-server, while it reads the prompt (`return_progress`).
    #[serde(default)]
    prompt_progress: serde_json::Value,
}

impl SseChunk {
    /// The engine's timings, when this chunk carries them.
    fn engine_timings(&self) -> Option<EngineTimings> {
        let t = self.timings.as_object()?;
        let n = |k: &str| t.get(k).and_then(serde_json::Value::as_u64);
        let us = |k: &str| {
            t.get(k)
                .and_then(serde_json::Value::as_f64)
                .filter(|ms| ms.is_finite() && *ms > 0.0)
                .map_or(0, |ms| (ms * 1000.0).round() as u64)
        };
        Some(EngineTimings {
            prompt_tokens: n("prompt_n").unwrap_or(0),
            prompt_us: us("prompt_ms"),
            generated_tokens: n("predicted_n")?,
            generation_us: us("predicted_ms"),
            cached_tokens: n("cache_n").unwrap_or(0),
        })
    }

    /// How much of the prompt was read, without what came from the cache
    /// (`processed` and `total` count it).
    fn prompt_read(&self) -> Option<PromptProgress> {
        let n = |k: &str| {
            self.prompt_progress
                .get(k)
                .and_then(serde_json::Value::as_u64)
        };
        let cached = n("cache").unwrap_or(0);
        let total = n("total")?.saturating_sub(cached);
        let read = n("processed")?.saturating_sub(cached).min(total);
        (total > 0).then_some(PromptProgress { read, total })
    }
}

#[derive(Deserialize)]
pub(crate) struct SseChoice {
    pub(crate) delta: Option<SseDelta>,
    pub(crate) finish_reason: Option<String>,
}

#[derive(Deserialize)]
pub(crate) struct SseDelta {
    pub(crate) content: Option<String>,
    /// llama.cpp, DeepSeek and most OpenAI-compatible servers.
    pub(crate) reasoning_content: Option<String>,
    /// OpenRouter and Ollama.
    pub(crate) reasoning: Option<String>,
    #[serde(default)]
    pub(crate) tool_calls: Vec<SseToolCall>,
}

#[derive(Deserialize)]
pub(crate) struct SseToolCall {
    #[serde(default)]
    pub(crate) index: usize,
    pub(crate) function: Option<SseFunction>,
    /// Provider extras to echo back (Gemini's thought signature).
    pub(crate) extra_content: Option<serde_json::Value>,
}

#[derive(Deserialize)]
pub(crate) struct SseFunction {
    pub(crate) name: Option<String>,
    pub(crate) arguments: Option<String>,
}

#[derive(Deserialize)]
pub(crate) struct Usage {
    pub(crate) prompt_tokens: Option<u64>,
    pub(crate) completion_tokens: Option<u64>,
    /// Exact charge in US dollars (OpenRouter, with `usage.include`).
    pub(crate) cost: Option<f64>,
}

/// Reads `data:` lines of an OpenAI SSE stream and hands each parsed chunk
/// to `on_chunk`. Returns `Ok(true)` at `[DONE]` / end of stream and
/// `Ok(false)` when cancelled.
pub(crate) async fn read_sse(
    resp: reqwest::Response,
    cancel: &CancellationToken,
    mut on_chunk: impl FnMut(SseChunk),
) -> RuntimeResult<bool> {
    let mut stream = resp.bytes_stream();
    let mut decoder = NdjsonDecoder::new();
    loop {
        let next = tokio::select! {
            _ = cancel.cancelled() => return Ok(false),
            n = stream.next() => n,
        };
        let (lines, eof) = match next {
            Some(Ok(b)) => (decoder.push(&b), false),
            Some(Err(e)) => return Err(RuntimeError::Network(e)),
            None => (decoder.finish().into_iter().collect(), true),
        };
        for line in lines {
            // `on_chunk` may cancel (spending limit) mid-buffer.
            if cancel.is_cancelled() {
                return Ok(false);
            }
            let Some(data) = line.strip_prefix("data:").map(str::trim) else {
                continue;
            };
            if data == "[DONE]" {
                return Ok(true);
            }
            if let Some(err) = error_message(data) {
                return Err(RuntimeError::Remote(err));
            }
            let chunk: SseChunk = serde_json::from_str(data)
                .map_err(|e| RuntimeError::Protocol(format!("{e}: {data}")))?;
            on_chunk(chunk);
        }
        if eof {
            return Ok(true);
        }
    }
}

/// Chat templates such as Gemma's accept system text only first and need
/// user/assistant turns to alternate; anything else makes llama-server
/// answer 400 ("Unable to generate parser for this template"). Later
/// system messages (web results, notes) are folded into the next user
/// turn, and consecutive turns of the same role are joined.
pub fn normalize_turns(messages: &[ChatMessage]) -> Vec<ChatMessage> {
    let mut out: Vec<ChatMessage> = Vec::with_capacity(messages.len());
    let mut pending_context: Vec<&str> = Vec::new();
    for m in messages {
        match m.role {
            ChatRole::System if out.is_empty() => out.push(m.clone()),
            ChatRole::System => pending_context.push(&m.content),
            role => {
                let mut content = m.content.clone();
                if role == ChatRole::User && !pending_context.is_empty() {
                    content = format!("{}\n\n{content}", pending_context.join("\n\n"));
                    pending_context.clear();
                }
                match out.last_mut() {
                    Some(last) if last.role == role => {
                        last.content.push_str("\n\n");
                        last.content.push_str(&content);
                    }
                    _ => out.push(ChatMessage { role, content }),
                }
            }
        }
    }
    if !pending_context.is_empty() {
        out.push(ChatMessage {
            role: ChatRole::User,
            content: pending_context.join("\n\n"),
        });
    }
    out
}

impl LlamaCppAdapter {
    /// Streams a chat completion (see [`RuntimeAdapter::chat_stream`]).
    /// `num_ctx` / `num_gpu` are process settings in llama.cpp and are
    /// applied by whoever starts the server.
    pub async fn stream_chat(
        &self,
        request: ChatRequest,
        on_delta: &(dyn for<'a> Fn(&'a str) + Send + Sync),
        on_prompt: &(dyn Fn(PromptProgress) + Send + Sync),
        cancel: CancellationToken,
    ) -> RuntimeResult<ChatOutcome> {
        let turns = normalize_turns(&request.messages);
        let last_user = turns.iter().rposition(|m| m.role == ChatRole::User);
        let messages: Vec<serde_json::Value> = turns
            .iter()
            .enumerate()
            .map(|(i, m)| {
                let images: &[String] = if Some(i) == last_user {
                    &request.images
                } else {
                    &[]
                };
                json!({ "role": m.role, "content": content_with_images(&m.content, images) })
            })
            .collect();
        let mut body = json!({
            "model": request.model,
            "messages": messages,
            "stream": true,
            "stream_options": { "include_usage": true },
            // Ignored by builds that do not know it.
            "return_progress": true,
            "stop": STOP_MARKERS,
        });
        if let Some(t) = request.temperature {
            body["temperature"] = json!(t);
        }
        apply_sampling(&mut body, &request.sampling);
        // Template switches: `enable_thinking` (Qwen3 style) or
        // `reasoning_effort` (gpt-oss).
        let mut kwargs = serde_json::Map::new();
        let think = match request.effort {
            Some(crate::Effort::Off) => Some(false),
            Some(crate::Effort::On) => Some(true),
            _ => request.think,
        };
        if let Some(think) = think {
            kwargs.insert("enable_thinking".into(), json!(think));
        }
        if let Some(level) = request.effort.and_then(crate::Effort::level_name) {
            kwargs.insert("reasoning_effort".into(), json!(level));
        }
        if !kwargs.is_empty() {
            body["chat_template_kwargs"] = serde_json::Value::Object(kwargs);
        }
        let mut out = ChatOutcome::default();
        let resp = tokio::select! {
            _ = cancel.cancelled() => { out.cancelled = true; return Ok(out); }
            r = self.post_stream(body) => r?,
        };
        let mut in_thinking = false;
        let emit = |text: &str, out: &mut ChatOutcome| {
            out.content.push_str(text);
            on_delta(text);
        };
        let finished = read_sse(resp, &cancel, |chunk| {
            if let Some(p) = chunk.prompt_read() {
                on_prompt(p);
            }
            if let Some(t) = chunk.engine_timings() {
                out.timings = Some(t);
            }
            if let Some(u) = chunk.usage {
                out.prompt_tokens = u.prompt_tokens;
                out.completion_tokens = u.completion_tokens;
            }
            for c in chunk.choices {
                if let Some(d) = c.delta {
                    if let Some(r) = d
                        .reasoning_content
                        .or(d.reasoning)
                        .filter(|r| !r.is_empty())
                    {
                        if !in_thinking {
                            emit("<think>", &mut out);
                            in_thinking = true;
                        }
                        emit(&r, &mut out);
                    }
                    if let Some(t) = d.content.filter(|t| !t.is_empty()) {
                        if in_thinking {
                            emit("</think>", &mut out);
                            in_thinking = false;
                        }
                        emit(&t, &mut out);
                    }
                }
                if c.finish_reason.is_some() {
                    out.done_reason = c.finish_reason;
                }
            }
        })
        .await?;
        if in_thinking {
            emit("</think>", &mut out);
        }
        out.cancelled = !finished;
        Ok(out)
    }

    /// One function-calling step (see [`RuntimeAdapter::chat_tools`]), with
    /// the person's temperature, sampling and effort. Their answer length is
    /// left out: it would cut the JSON of a call in half. Reasoning stays off
    /// unless they turned it on, and off in a step that must be a call.
    pub async fn stream_tools(
        &self,
        request: ToolChatRequest,
        on_delta: &(dyn for<'a> Fn(&'a str) + Send + Sync),
        cancel: CancellationToken,
    ) -> RuntimeResult<ToolChatOutcome> {
        let tools: Vec<serde_json::Value> = request
            .tools
            .iter()
            .map(|t| {
                json!({ "type": "function", "function": {
                    "name": t.name, "description": t.description, "parameters": t.parameters } })
            })
            .collect();
        let require_tool = request.require_tool && !tools.is_empty();
        let effort = request
            .effort
            .filter(|e| *e != crate::Effort::Off && !require_tool);
        let mut kwargs = json!({ "enable_thinking": effort.is_some() });
        if let Some(level) = effort.and_then(crate::Effort::level_name) {
            kwargs["reasoning_effort"] = json!(level);
        }
        let mut body = json!({
            "model": request.model,
            "messages": openai_messages(&request.messages),
            "tools": tools,
            "stream": true,
            "stream_options": { "include_usage": true },
            "stop": STOP_MARKERS,
            "temperature": request.temperature.unwrap_or(TOOLS_TEMPERATURE),
            "chat_template_kwargs": kwargs,
        });
        apply_sampling(
            &mut body,
            &Sampling {
                max_tokens: None,
                ..request.sampling.clone()
            },
        );
        if require_tool {
            body["tool_choice"] = json!("required");
        }
        let mut out = ToolChatOutcome::default();
        let resp = tokio::select! {
            _ = cancel.cancelled() => { out.cancelled = true; return Ok(out); }
            r = self.post_stream(body) => r?,
        };
        // Tool calls arrive in fragments keyed by index.
        let mut calls: Vec<(String, String)> = Vec::new();
        let mut in_thinking = false;
        let finished = read_sse(resp, &cancel, |chunk| {
            if let Some(t) = chunk.engine_timings() {
                out.timings = Some(t);
            }
            if let Some(u) = chunk.usage {
                out.prompt_tokens = u.prompt_tokens;
                out.completion_tokens = u.completion_tokens;
            }
            for c in chunk.choices {
                if c.finish_reason.is_some() {
                    out.finish_reason = c.finish_reason;
                }
                let Some(d) = c.delta else { continue };
                // Hidden in agent steps, never mixed with the text or a call.
                if let Some(r) = d
                    .reasoning_content
                    .or(d.reasoning)
                    .filter(|r| request.show_reasoning && !r.is_empty())
                {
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
                for tc in d.tool_calls {
                    if calls.len() <= tc.index {
                        calls.resize(tc.index + 1, Default::default());
                    }
                    if let Some(f) = tc.function {
                        if let Some(n) = f.name {
                            calls[tc.index].0.push_str(&n);
                        }
                        if let Some(a) = f.arguments {
                            calls[tc.index].1.push_str(&a);
                        }
                    }
                }
            }
        })
        .await?;
        if in_thinking {
            out.content.push_str("</think>");
            on_delta("</think>");
        }
        out.cancelled = !finished;
        (out.tool_calls, out.call_errors) = tool_args::read_calls(calls);
        Ok(out)
    }

    /// Model ids the server reports (`--alias`, or the file name).
    pub async fn served_models(&self) -> RuntimeResult<Vec<String>> {
        let mut req = self.client.get(self.url("/v1/models"));
        if let Some(k) = &self.api_key {
            req = req.bearer_auth(k);
        }
        let resp = req.send().await.map_err(connect_error)?;
        let models: ModelsResponse = resp.error_for_status()?.json().await?;
        Ok(models.data.into_iter().map(|m| m.id).collect())
    }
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
            Err(RuntimeError::NotRunning)
        }
    }

    async fn stop(&self) -> RuntimeResult<()> {
        Ok(())
    }

    async fn health_check(&self) -> bool {
        self.is_ready().await
    }

    async fn list_models(&self) -> RuntimeResult<Vec<InstalledModel>> {
        Ok(self
            .served_models()
            .await?
            .into_iter()
            .map(|name| InstalledModel {
                name,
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
        self.stream_chat(request, on_delta, &|_| {}, cancel).await
    }

    async fn chat_stream_with_progress(
        &self,
        request: ChatRequest,
        on_delta: &(dyn for<'a> Fn(&'a str) + Send + Sync),
        on_prompt: &(dyn Fn(PromptProgress) + Send + Sync),
        cancel: CancellationToken,
    ) -> RuntimeResult<ChatOutcome> {
        self.stream_chat(request, on_delta, on_prompt, cancel).await
    }

    async fn chat_tools(
        &self,
        request: ToolChatRequest,
        on_delta: &(dyn for<'a> Fn(&'a str) + Send + Sync),
        cancel: CancellationToken,
    ) -> RuntimeResult<ToolChatOutcome> {
        self.stream_tools(request, on_delta, cancel).await
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_settings_given_reach_the_engine() {
        let mut body = json!({ "temperature": 0.7 });
        apply_sampling(
            &mut body,
            &Sampling {
                top_p: Some(0.9),
                max_tokens: Some(256),
                seed: Some(42),
                ..Sampling::default()
            },
        );
        assert_eq!(body["top_p"], json!(0.9f32));
        assert_eq!(body["max_tokens"], 256);
        assert_eq!(body["seed"], 42);
        assert!(body.get("top_k").is_none() && body.get("repeat_penalty").is_none());
        let mut empty = json!({});
        apply_sampling(&mut empty, &Sampling::default());
        assert_eq!(empty, json!({}));
    }

    #[test]
    fn tool_results_answer_calls_in_order() {
        let mut a = AgentMessage::new("assistant", "");
        a.tool_calls = vec![
            ToolCall {
                name: "ls".into(),
                arguments: json!({"path": "."}),
            },
            ToolCall {
                name: "read".into(),
                arguments: json!({}),
            },
        ];
        let msgs = openai_messages(&[
            AgentMessage::new("user", "oi"),
            a,
            AgentMessage::tool_result("ls", "a.txt"),
            AgentMessage::tool_result("read", "x"),
        ]);
        assert_eq!(msgs[1]["tool_calls"][0]["id"], "call_1_0");
        assert_eq!(
            msgs[1]["tool_calls"][0]["function"]["arguments"],
            "{\"path\":\".\"}"
        );
        assert_eq!(msgs[2]["tool_call_id"], "call_1_0");
        assert_eq!(msgs[3]["tool_call_id"], "call_1_1");
    }

    #[test]
    fn turns_fit_strict_templates() {
        let m = |role, c: &str| ChatMessage {
            role,
            content: c.into(),
        };
        let out = normalize_turns(&[
            m(ChatRole::System, "regras"),
            m(ChatRole::User, "oi"),
            m(ChatRole::Assistant, "olá"),
            m(ChatRole::System, "resultados da web"),
            m(ChatRole::User, "e hoje?"),
            m(ChatRole::User, "responda curto"),
        ]);
        let roles: Vec<ChatRole> = out.iter().map(|x| x.role).collect();
        assert_eq!(
            roles,
            vec![
                ChatRole::System,
                ChatRole::User,
                ChatRole::Assistant,
                ChatRole::User
            ]
        );
        assert_eq!(
            out[3].content,
            "resultados da web\n\ne hoje?\n\nresponda curto"
        );
    }

    #[test]
    fn images_become_data_urls() {
        let c = content_with_images("veja", &["/9j/AAA".into()]);
        assert_eq!(c[0]["text"], "veja");
        assert_eq!(c[1]["image_url"]["url"], "data:image/jpeg;base64,/9j/AAA");
        assert_eq!(content_with_images("só texto", &[]), json!("só texto"));
        assert_eq!(image_mime("iVBORw0KGgo"), "image/png");
    }

    #[test]
    fn error_bodies() {
        assert_eq!(
            error_message(r#"{"error":{"code":400,"message":"bad"}}"#).as_deref(),
            Some("bad")
        );
        assert_eq!(error_message(r#"{"error":"x"}"#).as_deref(), Some("x"));
    }
}
