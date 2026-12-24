use crate::adapter::*;
use crate::ndjson::NdjsonDecoder;
use crate::process::{background_command, find_executable};
use async_trait::async_trait;
use buro_core::RuntimeKind;
use futures_util::StreamExt;
use serde::Deserialize;
use serde_json::json;
use std::path::PathBuf;
use std::time::Duration;
use tokio::sync::Mutex;
use tokio_util::sync::CancellationToken;

/// How long a chat model stays loaded after a reply. Ollama's default (5
/// min) made the first answer after a short break reload a 20 GB model.
/// Media generation unloads models explicitly when it needs the GPU.
const CHAT_KEEP_ALIVE: &str = "30m";

pub const DEFAULT_ENDPOINT: &str = "http://127.0.0.1:11434";
pub const OFFICIAL_REGISTRY: &str = "https://registry.ollama.ai";

/// Adapter for the Ollama HTTP API (<https://docs.ollama.com/api>).
pub struct OllamaAdapter {
    endpoint: String,
    registry: String,
    client: reqwest::Client,
    probe: reqwest::Client,
    child: Mutex<Option<tokio::process::Child>>,
    /// Cached offloadable layer counts per model.
    layers: Mutex<std::collections::HashMap<String, u32>>,
    /// Cached runtime-reported capabilities per model.
    caps: Mutex<std::collections::HashMap<String, Vec<String>>>,
}

impl OllamaAdapter {
    /// Uses `OLLAMA_HOST` when set, as the Ollama CLI does.
    pub fn from_env() -> Self {
        let endpoint = std::env::var("OLLAMA_HOST")
            .ok()
            .filter(|h| !h.trim().is_empty())
            .map(|h| normalize_host(&h))
            .unwrap_or_else(|| DEFAULT_ENDPOINT.to_string());
        Self::new(endpoint)
    }

    pub fn new(endpoint: impl Into<String>) -> Self {
        let client = reqwest::Client::builder()
            .connect_timeout(Duration::from_secs(5))
            .build()
            .unwrap_or_default();
        let probe = reqwest::Client::builder()
            .connect_timeout(Duration::from_millis(800))
            .timeout(Duration::from_secs(3))
            .build()
            .unwrap_or_default();
        Self {
            endpoint: endpoint.into().trim_end_matches('/').to_string(),
            registry: OFFICIAL_REGISTRY.to_string(),
            client,
            probe,
            child: Mutex::new(None),
            layers: Mutex::new(std::collections::HashMap::new()),
            caps: Mutex::new(std::collections::HashMap::new()),
        }
    }

    /// Overrides the model registry base URL (tests / mirrors).
    pub fn with_registry(mut self, registry: impl Into<String>) -> Self {
        self.registry = registry.into().trim_end_matches('/').to_string();
        self
    }

    pub fn endpoint(&self) -> &str {
        &self.endpoint
    }

    fn url(&self, path: &str) -> String {
        format!("{}{}", self.endpoint, path)
    }

    fn known_locations() -> Vec<PathBuf> {
        let mut v = Vec::new();
        if cfg!(windows) {
            if let Some(local) = std::env::var_os("LOCALAPPDATA") {
                v.push(
                    PathBuf::from(local)
                        .join("Programs")
                        .join("Ollama")
                        .join("ollama.exe"),
                );
            }
            v.push(PathBuf::from(r"C:\Program Files\Ollama\ollama.exe"));
        } else if cfg!(target_os = "macos") {
            v.push(PathBuf::from(
                "/Applications/Ollama.app/Contents/Resources/ollama",
            ));
            v.push(PathBuf::from("/usr/local/bin/ollama"));
            v.push(PathBuf::from("/opt/homebrew/bin/ollama"));
        } else {
            v.push(PathBuf::from("/usr/local/bin/ollama"));
            v.push(PathBuf::from("/usr/bin/ollama"));
        }
        v
    }

    async fn version(&self) -> Option<String> {
        #[derive(Deserialize)]
        struct V {
            version: String,
        }
        let resp = self.probe.get(self.url("/api/version")).send().await.ok()?;
        if !resp.status().is_success() {
            return None;
        }
        resp.json::<V>().await.ok().map(|v| v.version)
    }

    /// Download size of a model from the Ollama registry manifest, used to
    /// verify disk space before a pull. Returns `None` for references the
    /// registry cannot describe (e.g. `hf.co/...`).
    pub async fn remote_model_size(&self, reference: &str) -> RuntimeResult<Option<u64>> {
        let Some((repo, tag)) = split_reference(reference) else {
            return Ok(None);
        };
        #[derive(Deserialize)]
        struct Layer {
            size: u64,
        }
        #[derive(Deserialize)]
        struct Manifest {
            config: Option<Layer>,
            #[serde(default)]
            layers: Vec<Layer>,
        }
        let url = format!("{}/v2/{repo}/manifests/{tag}", self.registry);
        let resp = self
            .client
            .get(url)
            .header(
                "Accept",
                "application/vnd.docker.distribution.manifest.v2+json",
            )
            .timeout(Duration::from_secs(10))
            .send()
            .await?;
        if resp.status() == reqwest::StatusCode::NOT_FOUND {
            return Err(RuntimeError::ModelNotFound(reference.to_string()));
        }
        let manifest: Manifest = resp.error_for_status()?.json().await?;
        let total = manifest.layers.iter().map(|l| l.size).sum::<u64>()
            + manifest.config.map(|c| c.size).unwrap_or(0);
        Ok(Some(total))
    }

    async fn post_ndjson(
        &self,
        path: &str,
        body: serde_json::Value,
    ) -> RuntimeResult<reqwest::Response> {
        let resp = self
            .client
            .post(self.url(path))
            .json(&body)
            .send()
            .await
            .map_err(|e| {
                if e.is_connect() {
                    RuntimeError::NotRunning
                } else {
                    RuntimeError::Network(e)
                }
            })?;
        let status = resp.status();
        if status.is_success() {
            return Ok(resp);
        }
        let text = resp.text().await.unwrap_or_default();
        let msg = error_message(&text).unwrap_or(text);
        if status == reqwest::StatusCode::NOT_FOUND {
            Err(RuntimeError::ModelNotFound(msg))
        } else {
            Err(RuntimeError::Remote(format!("{status}: {msg}")))
        }
    }
}

/// `OLLAMA_HOST` accepts `host`, `host:port` or a full URL.
pub fn normalize_host(h: &str) -> String {
    let h = h.trim().trim_end_matches('/');
    let with_scheme = if h.starts_with("http://") || h.starts_with("https://") {
        h.to_string()
    } else {
        format!("http://{h}")
    };
    let after_scheme = with_scheme.split("://").nth(1).unwrap_or_default();
    let host = after_scheme.replace("0.0.0.0", "127.0.0.1");
    let scheme = with_scheme.split("://").next().unwrap_or("http");
    if host.contains(':') {
        format!("{scheme}://{host}")
    } else {
        format!("{scheme}://{host}:11434")
    }
}

/// `qwen3:8b` → (`library/qwen3`, `8b`); `user/model` → (`user/model`, `latest`).
pub fn split_reference(reference: &str) -> Option<(String, String)> {
    let r = reference.trim();
    if r.is_empty() || r.contains("://") || r.starts_with("hf.co/") || r.contains("huggingface.co")
    {
        return None;
    }
    let (name, tag) = match r.rsplit_once(':') {
        Some((n, t)) if !t.contains('/') => (n, t),
        _ => (r, "latest"),
    };
    let repo = if name.contains('/') {
        name.to_string()
    } else {
        format!("library/{name}")
    };
    Some((repo, tag.to_string()))
}

/// `<arch>.block_count` from `/api/show`, plus one for the output layer
/// (Ollama counts it when offloading).
pub fn parse_block_count(show: &serde_json::Value) -> Option<u32> {
    let info = show.get("model_info")?.as_object()?;
    info.iter()
        .find(|(k, _)| k.ends_with(".block_count"))
        .and_then(|(_, v)| v.as_u64())
        .map(|n| n as u32 + 1)
}

/// KV-cache bytes per token from GGUF-style metadata (`<arch>.block_count`,
/// `<arch>.attention.head_count_kv`, key/value lengths), assuming an f16
/// cache. Works on Ollama's `model_info` and on BURO's GGUF reader output.
pub fn kv_bytes_from_info(info: &serde_json::Map<String, serde_json::Value>) -> Option<u64> {
    // Exact `<arch>.<key>` first: multimodal models also carry
    // `<arch>.vision.block_count` and the like.
    let arch = info.get("general.architecture").and_then(|a| a.as_str());
    let get = |suffix: &str| {
        arch.and_then(|a| info.get(&format!("{a}{suffix}")))
            .or_else(|| {
                info.iter()
                    .find(|(k, _)| {
                        k.ends_with(suffix) && !k.starts_with("general.") && !k.contains(".vision.")
                    })
                    .map(|(_, v)| v)
            })
    };
    let num = |v: &serde_json::Value| {
        v.as_u64().or_else(|| {
            // Per-layer arrays (e.g. sliding-window models): take the max.
            v.as_array()
                .and_then(|a| a.iter().filter_map(|x| x.as_u64()).max())
        })
    };
    let mut blocks = get(".block_count").and_then(num)?;
    // Hybrid models (Qwen 3.5+): only every N-th layer has attention and a
    // KV cache; the others keep a small fixed recurrent state.
    if let Some(n) = get(".full_attention_interval")
        .and_then(num)
        .filter(|n| *n > 1)
    {
        blocks /= n;
    }
    let heads = get(".attention.head_count").and_then(num)?;
    let kv_heads = get(".attention.head_count_kv")
        .and_then(num)
        .unwrap_or(heads);
    let embd = get(".embedding_length").and_then(num)?;
    let head_dim = embd.checked_div(heads)?;
    let k = get(".attention.key_length")
        .and_then(num)
        .unwrap_or(head_dim);
    let v = get(".attention.value_length")
        .and_then(num)
        .unwrap_or(head_dim);
    Some(KvCacheType::F16.bytes(blocks * kv_heads * (k + v)))
}

/// Data type of the KV cache (`--cache-type-k/-v` of llama.cpp).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum KvCacheType {
    #[default]
    F16,
    Q8_0,
    Q4_0,
}

impl KvCacheType {
    /// The value llama.cpp takes.
    pub fn arg(self) -> &'static str {
        match self {
            KvCacheType::F16 => "f16",
            KvCacheType::Q8_0 => "q8_0",
            KvCacheType::Q4_0 => "q4_0",
        }
    }

    /// Bytes for `elements` cached values. Quantized types store blocks of
    /// 32 values plus an f16 scale: q8_0 34 bytes, q4_0 18 bytes per block.
    pub fn bytes(self, elements: u64) -> u64 {
        match self {
            KvCacheType::F16 => elements * 2,
            KvCacheType::Q8_0 => elements.div_ceil(32) * 34,
            KvCacheType::Q4_0 => elements.div_ceil(32) * 18,
        }
    }

    /// The same cache in this type, from its f16 size (what
    /// [`kv_bytes_from_info`] reports).
    pub fn from_f16(self, f16_bytes: u64) -> u64 {
        self.bytes(f16_bytes / 2)
    }
}

fn error_message(text: &str) -> Option<String> {
    serde_json::from_str::<serde_json::Value>(text)
        .ok()?
        .get("error")?
        .as_str()
        .map(String::from)
}

#[derive(Deserialize)]
struct TagsResponse {
    #[serde(default)]
    models: Vec<TagModel>,
}

#[derive(Deserialize)]
struct TagModel {
    name: String,
    #[serde(default)]
    size: u64,
    digest: Option<String>,
    modified_at: Option<String>,
    details: Option<TagDetails>,
}

#[derive(Deserialize)]
struct TagDetails {
    family: Option<String>,
    parameter_size: Option<String>,
    quantization_level: Option<String>,
}

#[derive(Deserialize)]
struct PsResponse {
    #[serde(default)]
    models: Vec<PsModel>,
}

#[derive(Deserialize)]
struct PsModel {
    name: String,
    #[serde(default)]
    size: u64,
    #[serde(default)]
    size_vram: u64,
    expires_at: Option<String>,
}

#[derive(Deserialize)]
struct ChatChunk {
    message: Option<ChunkMessage>,
    #[serde(default)]
    done: bool,
    done_reason: Option<String>,
    prompt_eval_count: Option<u64>,
    eval_count: Option<u64>,
    eval_duration: Option<u64>,
    load_duration: Option<u64>,
    total_duration: Option<u64>,
    error: Option<String>,
}

#[derive(Deserialize)]
struct ChunkMessage {
    #[serde(default)]
    content: String,
    #[serde(default)]
    thinking: Option<String>,
}

#[derive(Deserialize)]
struct PullLine {
    status: Option<String>,
    digest: Option<String>,
    total: Option<u64>,
    completed: Option<u64>,
    error: Option<String>,
}

fn ns_to_ms(ns: Option<u64>) -> Option<u64> {
    ns.map(|n| n / 1_000_000)
}

#[async_trait]
impl RuntimeAdapter for OllamaAdapter {
    fn kind(&self) -> RuntimeKind {
        RuntimeKind::Ollama
    }

    fn capabilities(&self) -> RuntimeCapabilities {
        RuntimeCapabilities {
            can_pull: true,
            can_delete: true,
            can_stream_chat: true,
            can_report_memory: true,
            can_unload: true,
        }
    }

    async fn detect(&self) -> RuntimeStatus {
        let exe = find_executable("ollama", &Self::known_locations());
        let version = self.version().await;
        let managed = self.child.lock().await.is_some();
        RuntimeStatus {
            kind: RuntimeKind::Ollama,
            // A reachable server counts as installed even if the binary is
            // elsewhere (remote OLLAMA_HOST, container, …).
            installed: exe.is_some() || version.is_some(),
            running: version.is_some(),
            version,
            executable: exe.map(|p| p.display().to_string()),
            endpoint: self.endpoint.clone(),
            managed,
        }
    }

    fn install_url(&self) -> &'static str {
        "https://ollama.com/download"
    }

    async fn start(&self) -> RuntimeResult<()> {
        if self.health_check().await {
            return Ok(());
        }
        let exe = find_executable("ollama", &Self::known_locations())
            .ok_or(RuntimeError::NotInstalled)?;
        let mut guard = self.child.lock().await;
        if guard.is_none() {
            let child = background_command(&exe)
                .arg("serve")
                .spawn()
                .map_err(|e| RuntimeError::StartFailed(e.to_string()))?;
            tracing::info!(exe = %exe.display(), "started ollama serve");
            *guard = Some(child);
        }
        drop(guard);
        for _ in 0..40 {
            if self.health_check().await {
                return Ok(());
            }
            tokio::time::sleep(Duration::from_millis(250)).await;
        }
        Err(RuntimeError::StartFailed(
            "server did not become healthy within 10s".into(),
        ))
    }

    async fn stop(&self) -> RuntimeResult<()> {
        // Only stop a server BURO started; never kill the user's own.
        if let Some(mut child) = self.child.lock().await.take() {
            child
                .kill()
                .await
                .map_err(|e| RuntimeError::StartFailed(e.to_string()))?;
            tracing::info!("stopped managed ollama server");
        }
        Ok(())
    }

    async fn health_check(&self) -> bool {
        self.version().await.is_some()
    }

    async fn list_models(&self) -> RuntimeResult<Vec<InstalledModel>> {
        let resp = self
            .client
            .get(self.url("/api/tags"))
            .send()
            .await
            .map_err(|e| {
                if e.is_connect() {
                    RuntimeError::NotRunning
                } else {
                    RuntimeError::Network(e)
                }
            })?;
        let tags: TagsResponse = resp.error_for_status()?.json().await?;
        Ok(tags
            .models
            .into_iter()
            .map(|m| InstalledModel {
                name: m.name,
                size: m.size,
                digest: m.digest,
                family: m.details.as_ref().and_then(|d| d.family.clone()),
                parameter_size: m.details.as_ref().and_then(|d| d.parameter_size.clone()),
                quantization: m
                    .details
                    .as_ref()
                    .and_then(|d| d.quantization_level.clone()),
                modified_at: m.modified_at,
            })
            .collect())
    }

    async fn loaded_models(&self) -> RuntimeResult<Vec<LoadedModel>> {
        let resp = self
            .client
            .get(self.url("/api/ps"))
            .send()
            .await
            .map_err(|e| {
                if e.is_connect() {
                    RuntimeError::NotRunning
                } else {
                    RuntimeError::Network(e)
                }
            })?;
        let ps: PsResponse = resp.error_for_status()?.json().await?;
        Ok(ps
            .models
            .into_iter()
            .map(|m| LoadedModel {
                name: m.name,
                size: m.size,
                size_vram: m.size_vram,
                expires_at: m.expires_at,
            })
            .collect())
    }

    async fn pull_model(
        &self,
        model: &str,
        on_progress: &(dyn Fn(PullProgress) + Send + Sync),
        cancel: CancellationToken,
    ) -> RuntimeResult<()> {
        let resp = tokio::select! {
            _ = cancel.cancelled() => return Err(RuntimeError::Cancelled),
            r = self.post_ndjson("/api/pull", json!({ "model": model, "stream": true })) => r?,
        };
        let mut stream = resp.bytes_stream();
        let mut decoder = NdjsonDecoder::new();
        let mut success = false;
        loop {
            let chunk = tokio::select! {
                _ = cancel.cancelled() => return Err(RuntimeError::Cancelled),
                next = stream.next() => next,
            };
            match chunk {
                Some(Ok(bytes)) => {
                    if process_pull_lines(&decoder.push(&bytes), &mut success, on_progress)? {
                        break;
                    }
                }
                Some(Err(e)) => return Err(RuntimeError::Network(e)),
                None => {
                    let rest: Vec<String> = decoder.finish().into_iter().collect();
                    process_pull_lines(&rest, &mut success, on_progress)?;
                    break;
                }
            }
        }
        if success {
            Ok(())
        } else {
            Err(RuntimeError::Protocol(
                "pull stream ended without success".into(),
            ))
        }
    }

    async fn delete_model(&self, model: &str) -> RuntimeResult<()> {
        let resp = self
            .client
            .delete(self.url("/api/delete"))
            .json(&json!({ "model": model }))
            .send()
            .await?;
        match resp.status() {
            s if s.is_success() => Ok(()),
            reqwest::StatusCode::NOT_FOUND => Err(RuntimeError::ModelNotFound(model.to_string())),
            s => Err(RuntimeError::Remote(format!(
                "{s}: {}",
                resp.text().await.unwrap_or_default()
            ))),
        }
    }

    async fn load_model(&self, model: &str) -> RuntimeResult<()> {
        let resp = self
            .post_ndjson(
                "/api/generate",
                json!({ "model": model, "keep_alive": CHAT_KEEP_ALIVE, "stream": false }),
            )
            .await?;
        let _ = resp.bytes().await?;
        Ok(())
    }

    async fn load_model_with(
        &self,
        model: &str,
        num_gpu: Option<u32>,
        num_ctx: Option<u32>,
    ) -> RuntimeResult<()> {
        let mut options = serde_json::Map::new();
        if let Some(g) = num_gpu {
            options.insert("num_gpu".into(), json!(g));
        }
        if let Some(n) = num_ctx {
            options.insert("num_ctx".into(), json!(n));
        }
        let body = json!({ "model": model, "keep_alive": CHAT_KEEP_ALIVE, "stream": false, "options": options });
        let resp = self.post_ndjson("/api/generate", body).await?;
        let _ = resp.bytes().await?;
        Ok(())
    }

    async fn layer_count(&self, model: &str) -> RuntimeResult<Option<u32>> {
        if let Some(n) = self.layers.lock().await.get(model).copied() {
            return Ok(Some(n));
        }
        let resp = self
            .post_ndjson("/api/show", json!({ "model": model }))
            .await?;
        let v: serde_json::Value = resp.json().await?;
        let blocks = parse_block_count(&v);
        if let Some(n) = blocks {
            self.layers.lock().await.insert(model.to_string(), n);
        }
        Ok(blocks)
    }

    async fn kv_bytes_per_token(&self, model: &str) -> RuntimeResult<Option<u64>> {
        let resp = self
            .post_ndjson("/api/show", json!({ "model": model }))
            .await?;
        let v: serde_json::Value = resp.json().await?;
        Ok(v.get("model_info")
            .and_then(|i| i.as_object())
            .and_then(kv_bytes_from_info))
    }

    async fn model_capabilities(&self, model: &str) -> RuntimeResult<Vec<String>> {
        if let Some(c) = self.caps.lock().await.get(model).cloned() {
            return Ok(c);
        }
        let resp = self
            .post_ndjson("/api/show", json!({ "model": model }))
            .await?;
        let v: serde_json::Value = resp.json().await?;
        let caps: Vec<String> = v
            .get("capabilities")
            .and_then(|c| c.as_array())
            .map(|a| {
                a.iter()
                    .filter_map(|x| x.as_str().map(String::from))
                    .collect()
            })
            .unwrap_or_default();
        self.caps
            .lock()
            .await
            .insert(model.to_string(), caps.clone());
        if let Some(n) = parse_block_count(&v) {
            self.layers.lock().await.insert(model.to_string(), n);
        }
        Ok(caps)
    }

    async fn chat_tools(
        &self,
        request: ToolChatRequest,
        on_delta: &(dyn for<'a> Fn(&'a str) + Send + Sync),
        cancel: CancellationToken,
    ) -> RuntimeResult<ToolChatOutcome> {
        let messages: Vec<serde_json::Value> = request
            .messages
            .iter()
            .map(|m| {
                let mut o = json!({ "role": m.role, "content": m.content });
                if !m.tool_calls.is_empty() {
                    o["tool_calls"] = json!(m
                        .tool_calls
                        .iter()
                        .map(|c| json!({ "function": { "name": c.name,
                                "arguments": crate::tool_args::for_history(&c.arguments) } }))
                        .collect::<Vec<_>>());
                }
                if let Some(t) = &m.tool_name {
                    o["tool_name"] = json!(t);
                }
                if !m.images.is_empty() {
                    o["images"] = json!(m.images);
                }
                o
            })
            .collect();
        let tools: Vec<serde_json::Value> = request
            .tools
            .iter()
            .map(|t| {
                json!({ "type": "function", "function": {
                    "name": t.name, "description": t.description, "parameters": t.parameters } })
            })
            .collect();
        let mut options = serde_json::Map::new();
        if let Some(n) = request.num_ctx {
            options.insert("num_ctx".into(), json!(n));
        }
        if let Some(g) = request.num_gpu {
            options.insert("num_gpu".into(), json!(g));
        }
        let body = json!({
            "model": request.model,
            "messages": messages,
            "tools": tools,
            "stream": true,
            "think": false,
            "keep_alive": CHAT_KEEP_ALIVE,
            "options": options,
        });
        let mut out = ToolChatOutcome::default();
        let resp = tokio::select! {
            _ = cancel.cancelled() => { out.cancelled = true; return Ok(out); }
            r = self.post_ndjson("/api/chat", body) => r,
        };
        // Models without a thinking mode reject `think`; retry without it.
        let resp = match resp {
            Err(RuntimeError::Remote(m)) if m.contains("think") => {
                let mut b2 = json!({
                    "model": request.model, "messages": messages, "tools": tools,
                    "stream": true, "options": options, "keep_alive": CHAT_KEEP_ALIVE,
                });
                if let Some(o) = b2.as_object_mut() {
                    o.remove("think");
                }
                self.post_ndjson("/api/chat", b2).await?
            }
            other => other?,
        };
        let mut stream = resp.bytes_stream();
        let mut decoder = NdjsonDecoder::new();
        loop {
            let next = tokio::select! {
                _ = cancel.cancelled() => { out.cancelled = true; return Ok(out); }
                n = stream.next() => n,
            };
            let (lines, eof) = match next {
                Some(Ok(b)) => (decoder.push(&b), false),
                Some(Err(e)) => return Err(RuntimeError::Network(e)),
                None => (decoder.finish().into_iter().collect(), true),
            };
            for line in lines {
                let v: serde_json::Value = serde_json::from_str(&line)
                    .map_err(|e| RuntimeError::Protocol(format!("{e}: {line}")))?;
                if let Some(err) = v.get("error").and_then(|e| e.as_str()) {
                    return Err(RuntimeError::Remote(err.to_string()));
                }
                if let Some(msg) = v.get("message") {
                    if let Some(t) = msg.get("content").and_then(|c| c.as_str()) {
                        if !t.is_empty() {
                            out.content.push_str(t);
                            on_delta(t);
                        }
                    }
                    if let Some(calls) = msg.get("tool_calls").and_then(|c| c.as_array()) {
                        for c in calls {
                            let f = c.get("function").unwrap_or(c);
                            let name = f.get("name").and_then(|n| n.as_str()).unwrap_or_default();
                            if name.is_empty() {
                                continue;
                            }
                            // Some models send arguments as a JSON string.
                            let raw = match f.get("arguments") {
                                Some(serde_json::Value::String(s)) => s.clone(),
                                Some(v) => v.to_string(),
                                None => String::new(),
                            };
                            let (read, errors) =
                                crate::tool_args::read_calls([(name.to_string(), raw)]);
                            let at = out.tool_calls.len();
                            out.call_errors
                                .extend(errors.into_iter().map(|(_, raw)| (at, raw)));
                            out.tool_calls.extend(read);
                        }
                    }
                }
                if v.get("done").and_then(|d| d.as_bool()) == Some(true) {
                    out.prompt_tokens = v.get("prompt_eval_count").and_then(|x| x.as_u64());
                    out.completion_tokens = v.get("eval_count").and_then(|x| x.as_u64());
                    out.finish_reason = v
                        .get("done_reason")
                        .and_then(|x| x.as_str())
                        .map(String::from);
                    let n = |k: &str| v.get(k).and_then(|x| x.as_u64());
                    out.timings =
                        engine_timings(n("prompt_eval_count"), n("eval_count"), n("eval_duration"));
                    return Ok(out);
                }
            }
            if eof {
                return Err(RuntimeError::Protocol("tool chat ended before done".into()));
            }
        }
    }

    async fn unload_model(&self, model: &str) -> RuntimeResult<()> {
        let resp = self
            .post_ndjson(
                "/api/generate",
                json!({ "model": model, "keep_alive": 0, "stream": false }),
            )
            .await?;
        let _ = resp.bytes().await?;
        Ok(())
    }

    async fn chat_stream(
        &self,
        request: ChatRequest,
        on_delta: &(dyn for<'a> Fn(&'a str) + Send + Sync),
        cancel: CancellationToken,
    ) -> RuntimeResult<ChatOutcome> {
        let mut options = serde_json::Map::new();
        if let Some(t) = request.temperature {
            options.insert("temperature".into(), json!(t));
        }
        if let Some(n) = request.num_ctx {
            options.insert("num_ctx".into(), json!(n));
        }
        if let Some(g) = request.num_gpu {
            options.insert("num_gpu".into(), json!(g));
        }
        let mut messages = serde_json::to_value(&request.messages)
            .map_err(|e| RuntimeError::Protocol(e.to_string()))?;
        if !request.images.is_empty() {
            // Ollama takes images on the message they belong to.
            if let Some(last_user) = messages.as_array_mut().and_then(|a| {
                a.iter_mut()
                    .rev()
                    .find(|m| m.get("role").and_then(|r| r.as_str()) == Some("user"))
            }) {
                last_user["images"] = json!(request.images);
            }
        }
        let mut body = json!({
            "model": request.model,
            "messages": messages,
            "stream": true,
            "options": options,
            "keep_alive": CHAT_KEEP_ALIVE,
        });
        if let (Some(think), Some(obj)) = (request.think, body.as_object_mut()) {
            obj.insert("think".into(), json!(think));
        }
        let mut out = ChatOutcome::default();
        let resp = tokio::select! {
            _ = cancel.cancelled() => {
                out.cancelled = true;
                return Ok(out);
            }
            r = self.post_ndjson("/api/chat", body) => r?,
        };
        let mut stream = resp.bytes_stream();
        let mut decoder = NdjsonDecoder::new();
        let mut in_thinking = false;
        let emit = |text: &str, out: &mut ChatOutcome| {
            out.content.push_str(text);
            on_delta(text);
        };

        loop {
            let next = tokio::select! {
                _ = cancel.cancelled() => {
                    if in_thinking { emit("</think>", &mut out); }
                    out.cancelled = true;
                    return Ok(out);
                }
                next = stream.next() => next,
            };
            let (lines, eof) = match next {
                Some(Ok(bytes)) => (decoder.push(&bytes), false),
                Some(Err(e)) => return Err(RuntimeError::Network(e)),
                None => (decoder.finish().into_iter().collect(), true),
            };
            for line in lines {
                let chunk: ChatChunk = serde_json::from_str(&line)
                    .map_err(|e| RuntimeError::Protocol(format!("{e}: {line}")))?;
                if let Some(err) = chunk.error {
                    return Err(RuntimeError::Remote(err));
                }
                if let Some(msg) = chunk.message {
                    // Thinking models stream reasoning separately; it is
                    // folded into <think> tags so the UI can collapse it.
                    if let Some(th) = msg.thinking.filter(|t| !t.is_empty()) {
                        if !in_thinking {
                            emit("<think>", &mut out);
                            in_thinking = true;
                        }
                        emit(&th, &mut out);
                    }
                    if !msg.content.is_empty() {
                        if in_thinking {
                            emit("</think>", &mut out);
                            in_thinking = false;
                        }
                        emit(&msg.content, &mut out);
                    }
                }
                if chunk.done {
                    if in_thinking {
                        emit("</think>", &mut out);
                    }
                    out.done_reason = chunk.done_reason;
                    out.prompt_tokens = chunk.prompt_eval_count;
                    out.completion_tokens = chunk.eval_count;
                    out.timings = engine_timings(
                        chunk.prompt_eval_count,
                        chunk.eval_count,
                        chunk.eval_duration,
                    );
                    out.load_duration_ms = ns_to_ms(chunk.load_duration);
                    out.total_duration_ms = ns_to_ms(chunk.total_duration);
                    return Ok(out);
                }
            }
            if eof {
                return Err(RuntimeError::Protocol(
                    "chat stream ended before done".into(),
                ));
            }
        }
    }
}

/// Ollama's counters, and the duration (nanoseconds) of the answer. The time
/// it took to read the prompt is left out: its counter is the whole prompt,
/// also the part its cache already had, so the two make no real speed.
fn engine_timings(
    prompt_tokens: Option<u64>,
    generated_tokens: Option<u64>,
    generation_ns: Option<u64>,
) -> Option<EngineTimings> {
    Some(EngineTimings {
        prompt_tokens: prompt_tokens.unwrap_or(0),
        prompt_us: 0,
        generated_tokens: generated_tokens?,
        generation_us: generation_ns? / 1000,
        cached_tokens: 0,
    })
}

/// Processes pull status lines. Returns true when the stream is finished.
fn process_pull_lines(
    lines: &[String],
    success: &mut bool,
    on_progress: &(dyn Fn(PullProgress) + Send + Sync),
) -> RuntimeResult<bool> {
    for line in lines {
        let p: PullLine = serde_json::from_str(line)
            .map_err(|e| RuntimeError::Protocol(format!("{e}: {line}")))?;
        if let Some(err) = p.error {
            return Err(
                if err.contains("file does not exist") || err.contains("not found") {
                    RuntimeError::ModelNotFound(err)
                } else {
                    RuntimeError::Remote(err)
                },
            );
        }
        let status = p.status.unwrap_or_default();
        if status == "success" {
            *success = true;
        }
        on_progress(PullProgress {
            status,
            digest: p.digest,
            total: p.total,
            completed: p.completed,
        });
        if *success {
            return Ok(true);
        }
    }
    Ok(false)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn host_normalization() {
        assert_eq!(normalize_host("0.0.0.0"), "http://127.0.0.1:11434");
        assert_eq!(normalize_host("localhost:8080"), "http://localhost:8080");
        assert_eq!(
            normalize_host("https://gpu-box:11434/"),
            "https://gpu-box:11434"
        );
    }

    #[test]
    fn block_count_from_show() {
        let v = serde_json::json!({"model_info": {"general.architecture": "qwen3", "qwen3.block_count": 36}});
        assert_eq!(parse_block_count(&v), Some(37));
        assert_eq!(parse_block_count(&serde_json::json!({})), None);
    }

    #[test]
    fn kv_bytes_for_qwen3_8b() {
        let info = serde_json::json!({
            "general.architecture": "qwen3",
            "qwen3.block_count": 36,
            "qwen3.embedding_length": 4096,
            "qwen3.attention.head_count": 32,
            "qwen3.attention.head_count_kv": 8,
            "qwen3.attention.key_length": 128,
            "qwen3.attention.value_length": 128
        });
        // 2 bytes × 36 layers × 8 KV heads × (128 + 128) = 144 KiB/token.
        assert_eq!(kv_bytes_from_info(info.as_object().unwrap()), Some(147_456));
        assert_eq!(kv_bytes_from_info(&serde_json::Map::new()), None);
    }

    #[test]
    fn kv_bytes_for_a_hybrid_model() {
        // Qwen 3.6 35B-A3B: 40 layers, attention in one of every 4.
        let info = serde_json::json!({
            "general.architecture": "qwen35moe",
            "qwen35moe.block_count": 40,
            "qwen35moe.full_attention_interval": 4,
            "qwen35moe.embedding_length": 2048,
            "qwen35moe.attention.head_count": 16,
            "qwen35moe.attention.head_count_kv": 2,
            "qwen35moe.attention.key_length": 256,
            "qwen35moe.attention.value_length": 256
        });
        // 2 bytes × 10 layers × 2 KV heads × (256 + 256) = 20 KiB/token.
        assert_eq!(kv_bytes_from_info(info.as_object().unwrap()), Some(20_480));
    }

    #[test]
    fn cache_types_size_the_kv_cache() {
        let f16 = 147_456; // Qwen3 8B, per token
        assert_eq!(KvCacheType::F16.from_f16(f16), f16);
        // q8_0: 34 bytes per 32 values (≈ 1.06 byte), q4_0: 18 (≈ 0.56).
        assert_eq!(KvCacheType::Q8_0.from_f16(f16), 78_336);
        assert_eq!(KvCacheType::Q4_0.from_f16(f16), 41_472);
        assert_eq!(KvCacheType::Q8_0.arg(), "q8_0");
        assert_eq!(KvCacheType::default(), KvCacheType::F16);
    }

    #[test]
    fn reference_splitting() {
        assert_eq!(
            split_reference("qwen3:8b"),
            Some(("library/qwen3".into(), "8b".into()))
        );
        assert_eq!(
            split_reference("llama3"),
            Some(("library/llama3".into(), "latest".into()))
        );
        assert_eq!(
            split_reference("user/model:q4"),
            Some(("user/model".into(), "q4".into()))
        );
        assert_eq!(split_reference("hf.co/org/repo:Q4_K_M"), None);
    }
}
