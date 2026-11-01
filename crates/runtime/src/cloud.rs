//! Cloud models reached with the user's own API key: OpenRouter, Ollama
//! Cloud or any OpenAI-compatible provider. The user pays the provider
//! directly; BURO never sees the money.
//!
//! Same chat format as `llama-server` (OpenAI chat completions): streaming,
//! tools, images and reasoning. On top of that, a spending guard: each
//! adapter carries how many dollars it may still spend, caps the answer
//! (`max_tokens`) to fit, and stops a stream that would go over.
//!
//! Never logs message content, request bodies or the key.

use crate::adapter::*;
use crate::cloud_catalog::{
    apply_ollama_details, parse_ollama_show, parse_ollama_tags, parse_openai_models, CloudModelCard,
};
use crate::controls::Effort;
use crate::llamacpp::{
    content_with_images, error_message, normalize_turns, openai_messages, read_sse,
};
use async_trait::async_trait;
use buro_core::RuntimeKind;
use futures_util::StreamExt;
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio_util::sync::CancellationToken;

/// Prefix of cloud model references: `cloud:<provider>/<model id>`.
pub const CLOUD_REF_PREFIX: &str = "cloud:";

/// Characters per token used to estimate prompts and answers before the
/// provider reports the real count (same rule as the chat's context bar).
const CHARS_PER_TOKEN: f64 = 3.5;
/// Rough token cost of one attached image.
const IMAGE_TOKENS: u64 = 1000;
/// Below this many affordable answer tokens a request is not worth sending.
const MIN_ANSWER_TOKENS: u64 = 64;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum CloudProvider {
    /// One key, hundreds of models, paid per token.
    OpenRouter,
    /// Ollama's hosted models, paid by plan.
    Ollama,
    /// "Outro provedor compatível": address + key.
    Custom,
}

impl CloudProvider {
    pub const ALL: [CloudProvider; 3] = [
        CloudProvider::OpenRouter,
        CloudProvider::Ollama,
        CloudProvider::Custom,
    ];

    /// Id used in model references and key names.
    pub fn id(self) -> &'static str {
        match self {
            CloudProvider::OpenRouter => "openrouter",
            CloudProvider::Ollama => "ollama",
            CloudProvider::Custom => "custom",
        }
    }

    pub fn from_id(s: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|p| p.id() == s)
    }

    pub fn label(self) -> &'static str {
        match self {
            CloudProvider::OpenRouter => "OpenRouter",
            CloudProvider::Ollama => "Ollama Cloud",
            CloudProvider::Custom => "Outro provedor compatível",
        }
    }

    /// API root of the OpenAI-compatible endpoints.
    pub fn default_base_url(self) -> Option<&'static str> {
        match self {
            CloudProvider::OpenRouter => Some("https://openrouter.ai/api/v1"),
            CloudProvider::Ollama => Some("https://ollama.com/v1"),
            CloudProvider::Custom => None,
        }
    }

    /// Where the user creates a key.
    pub fn keys_url(self) -> Option<&'static str> {
        match self {
            CloudProvider::OpenRouter => Some("https://openrouter.ai/settings/keys"),
            CloudProvider::Ollama => Some("https://ollama.com/settings/keys"),
            CloudProvider::Custom => None,
        }
    }

    /// Whether requests need a key. A compatible server on the user's own
    /// network may not.
    pub fn requires_key(self) -> bool {
        self != CloudProvider::Custom
    }
}

pub fn cloud_ref(provider: CloudProvider, id: &str) -> String {
    format!("{CLOUD_REF_PREFIX}{}/{id}", provider.id())
}

/// `cloud:openrouter/deepseek/deepseek-v4-pro` → (OpenRouter, `deepseek/deepseek-v4-pro`).
pub fn parse_cloud_ref(r: &str) -> Option<(CloudProvider, &str)> {
    let rest = r.strip_prefix(CLOUD_REF_PREFIX)?;
    let (p, id) = rest.split_once('/')?;
    let provider = CloudProvider::from_id(p)?;
    (!id.is_empty()).then_some((provider, id))
}

pub fn is_cloud_ref(r: &str) -> bool {
    parse_cloud_ref(r).is_some()
}

/// US dollars per million tokens.
#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Pricing {
    pub input_per_million: f64,
    pub output_per_million: f64,
}

impl Pricing {
    pub fn cost(&self, prompt_tokens: u64, completion_tokens: u64) -> f64 {
        (prompt_tokens as f64 * self.input_per_million
            + completion_tokens as f64 * self.output_per_million)
            / 1_000_000.0
    }

    pub fn is_free(&self) -> bool {
        self.input_per_million == 0.0 && self.output_per_million == 0.0
    }
}

/// What an adapter has used so far (all requests, e.g. every agent step).
#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Meter {
    pub requests: u32,
    pub prompt_tokens: u64,
    pub completion_tokens: u64,
    pub cost_usd: f64,
    /// Some numbers were estimated (the provider sent no usage).
    pub estimated: bool,
    /// The cost is known (a per-token price or the provider's own charge).
    pub cost_known: bool,
    /// A request was refused or cut by the spending limit.
    pub limited: bool,
}

/// Answer token cap for one request.
struct Cap {
    max_tokens: Option<u64>,
    by_budget: bool,
}

fn estimate_tokens_of(chars: usize) -> u64 {
    (chars as f64 / CHARS_PER_TOKEN).ceil() as u64
}

/// Text characters of an OpenAI message (images are counted apart: their
/// base64 data is not text).
fn text_chars(m: &serde_json::Value) -> usize {
    let content = match &m["content"] {
        serde_json::Value::String(s) => s.chars().count(),
        serde_json::Value::Array(parts) => parts
            .iter()
            .filter_map(|p| p["text"].as_str())
            .map(|t| t.chars().count())
            .sum(),
        _ => 0,
    };
    content
        + m.get("tool_calls")
            .map_or(0, |c| c.to_string().chars().count())
}

fn estimate_prompt(messages: &[serde_json::Value], images: usize) -> u64 {
    let chars: usize = messages.iter().map(text_chars).sum();
    estimate_tokens_of(chars) + 4 * messages.len() as u64 + IMAGE_TOKENS * images as u64
}

/// OpenAI-compatible chat client for a cloud provider.
#[derive(Clone)]
pub struct CloudAdapter {
    provider: CloudProvider,
    base: String,
    key: Option<String>,
    client: reqwest::Client,
    pricing: Option<Pricing>,
    budget_usd: Option<f64>,
    max_output: Option<u32>,
    effort: Option<Effort>,
    fast: bool,
    meter: Arc<Mutex<Meter>>,
}

impl std::fmt::Debug for CloudAdapter {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        // Never print the key.
        f.debug_struct("CloudAdapter")
            .field("provider", &self.provider)
            .field("base", &self.base)
            .field("has_key", &self.key.is_some())
            .finish()
    }
}

impl CloudAdapter {
    pub fn new(provider: CloudProvider, base_url: impl Into<String>, key: Option<String>) -> Self {
        Self {
            provider,
            base: base_url.into().trim().trim_end_matches('/').to_string(),
            key: key.map(|k| k.trim().to_string()).filter(|k| !k.is_empty()),
            client: reqwest::Client::builder()
                .connect_timeout(Duration::from_secs(10))
                // A stream that stops sending for this long is dead.
                .read_timeout(Duration::from_secs(180))
                .user_agent(concat!("BURO-AI/", env!("CARGO_PKG_VERSION")))
                .build()
                .unwrap_or_default(),
            pricing: None,
            budget_usd: None,
            max_output: None,
            effort: None,
            fast: false,
            meter: Default::default(),
        }
    }

    /// Price used to estimate the cost and enforce the budget.
    pub fn with_pricing(mut self, pricing: Option<Pricing>) -> Self {
        self.pricing = pricing;
        self
    }

    /// Dollars this adapter may still spend, across all its requests.
    pub fn with_budget(mut self, budget_usd: Option<f64>) -> Self {
        self.budget_usd = budget_usd.map(|b| b.max(0.0));
        self
    }

    /// Longest answer the model allows (from its card).
    /// Reasoning effort chosen under the message box (all requests,
    /// agent steps included).
    pub fn with_effort(mut self, effort: Option<Effort>) -> Self {
        self.effort = effort;
        self
    }

    /// Fast mode: OpenRouter routes to the provider with the highest
    /// throughput (which may cost more). No effect elsewhere.
    pub fn with_fast(mut self, fast: bool) -> Self {
        self.fast = fast;
        self
    }

    pub fn with_max_output(mut self, tokens: Option<u32>) -> Self {
        self.max_output = tokens;
        self
    }

    pub fn provider(&self) -> CloudProvider {
        self.provider
    }

    pub fn base_url(&self) -> &str {
        &self.base
    }

    pub fn meter(&self) -> Meter {
        self.meter.lock().map(|m| *m).unwrap_or_default()
    }

    fn check_key(&self) -> RuntimeResult<()> {
        if self.provider.requires_key() && self.key.is_none() {
            return Err(RuntimeError::MissingKey);
        }
        if self.base.is_empty() {
            return Err(RuntimeError::NotInstalled);
        }
        Ok(())
    }

    fn request(&self, method: reqwest::Method, url: &str) -> reqwest::RequestBuilder {
        let mut req = self.client.request(method, url);
        if let Some(k) = &self.key {
            req = req.bearer_auth(k);
        }
        if self.provider == CloudProvider::OpenRouter {
            req = req.header("X-Title", "BURO AI");
        }
        req
    }

    fn spent(&self) -> f64 {
        self.meter().cost_usd
    }

    /// How long the answer may be. Refuses the request when the budget does
    /// not even cover the prompt plus a short answer.
    fn answer_cap(&self, prompt_tokens: u64) -> RuntimeResult<Cap> {
        let model_cap = self.max_output.map(u64::from);
        let (Some(budget), Some(p)) = (self.budget_usd, self.pricing) else {
            return Ok(Cap {
                max_tokens: model_cap,
                by_budget: false,
            });
        };
        let left = budget - self.spent() - p.cost(prompt_tokens, 0);
        if p.output_per_million <= 0.0 {
            if left < 0.0 {
                self.mark_limited();
                return Err(RuntimeError::SpendLimit);
            }
            return Ok(Cap {
                max_tokens: model_cap,
                by_budget: false,
            });
        }
        let affordable = (left.max(0.0) / (p.output_per_million / 1_000_000.0)).floor() as u64;
        if affordable < MIN_ANSWER_TOKENS {
            self.mark_limited();
            return Err(RuntimeError::SpendLimit);
        }
        Ok(match model_cap {
            Some(m) if m <= affordable => Cap {
                max_tokens: Some(m),
                by_budget: false,
            },
            _ => Cap {
                max_tokens: Some(affordable),
                by_budget: true,
            },
        })
    }

    fn mark_limited(&self) {
        if let Ok(mut m) = self.meter.lock() {
            m.limited = true;
        }
    }

    /// Whether `streamed_chars` more answer would go over the budget.
    fn over_budget(&self, prompt_tokens: u64, streamed_chars: usize) -> bool {
        match (self.budget_usd, self.pricing) {
            (Some(b), Some(p)) => {
                self.spent() + p.cost(prompt_tokens, estimate_tokens_of(streamed_chars)) > b
            }
            _ => false,
        }
    }

    /// Adds one request to the meter: the provider's usage when it sent
    /// one, an estimate otherwise.
    fn record(&self, usage: Option<(Option<u64>, Option<u64>, Option<f64>)>, est: (u64, u64)) {
        let (prompt, completion, charge) = usage.unwrap_or((None, None, None));
        let estimated = prompt.is_none() || completion.is_none();
        let prompt = prompt.unwrap_or(est.0);
        let completion = completion.unwrap_or(est.1);
        let cost = charge.or_else(|| self.pricing.map(|p| p.cost(prompt, completion)));
        if let Ok(mut m) = self.meter.lock() {
            m.requests += 1;
            m.prompt_tokens += prompt;
            m.completion_tokens += completion;
            m.estimated |= estimated && cost.is_some() && charge.is_none();
            if let Some(c) = cost {
                m.cost_usd += c;
                m.cost_known = true;
            }
        }
    }

    fn base_body(
        &self,
        model: &str,
        messages: Vec<serde_json::Value>,
        cap: &Cap,
        effort: Option<Effort>,
    ) -> serde_json::Value {
        let mut body = json!({
            "model": api_model(model),
            "messages": messages,
            "stream": true,
            "stream_options": { "include_usage": true },
        });
        if let Some(t) = cap.max_tokens {
            body["max_tokens"] = json!(t);
        }
        if self.provider == CloudProvider::OpenRouter {
            // The exact charge comes back in the last chunk.
            body["usage"] = json!({ "include": true });
            if self.fast {
                body["provider"] = json!({ "sort": "throughput" });
            }
        }
        if let Some(e) = effort {
            apply_effort(&mut body, self.provider, e);
        }
        body
    }

    async fn post_stream(
        &self,
        model: &str,
        body: serde_json::Value,
    ) -> RuntimeResult<reqwest::Response> {
        let resp = self
            .request(
                reqwest::Method::POST,
                &format!("{}/chat/completions", self.base),
            )
            .json(&body)
            .send()
            .await?;
        let status = resp.status();
        if status.is_success() {
            return Ok(resp);
        }
        let text = resp.text().await.unwrap_or_default();
        Err(status_error(status, &text, model))
    }

    /// Streams a chat answer (see [`RuntimeAdapter::chat_stream`]). When the
    /// spending limit cuts it, the partial answer comes back with
    /// `done_reason = "spend_limit"`.
    pub async fn stream_chat(
        &self,
        request: ChatRequest,
        on_delta: &(dyn for<'a> Fn(&'a str) + Send + Sync),
        cancel: CancellationToken,
    ) -> RuntimeResult<ChatOutcome> {
        self.check_key()?;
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
        let prompt_est = estimate_prompt(&messages, request.images.len());
        let cap = self.answer_cap(prompt_est)?;
        let effort = request.effort.or(self.effort).or(match request.think {
            Some(true) => Some(Effort::On),
            Some(false) => Some(Effort::Off),
            None => None,
        });
        let mut body = self.base_body(&request.model, messages, &cap, effort);
        if let Some(t) = request.temperature {
            body["temperature"] = json!(t);
        }
        let mut out = ChatOutcome::default();
        let resp = tokio::select! {
            _ = cancel.cancelled() => { out.cancelled = true; return Ok(out); }
            r = self.post_stream(&request.model, body) => r?,
        };
        let stop = cancel.child_token();
        let mut limited = false;
        let mut in_thinking = false;
        let mut streamed = 0usize;
        let mut usage = None;
        let finished = read_sse(resp, &stop, |chunk| {
            if let Some(u) = chunk.usage {
                usage = Some((u.prompt_tokens, u.completion_tokens, u.cost));
            }
            for c in chunk.choices {
                if let Some(d) = c.delta {
                    if let Some(r) = d
                        .reasoning_content
                        .or(d.reasoning)
                        .filter(|r| !r.is_empty())
                    {
                        streamed += r.chars().count();
                        if !in_thinking {
                            out.content.push_str("<think>");
                            on_delta("<think>");
                            in_thinking = true;
                        }
                        out.content.push_str(&r);
                        on_delta(&r);
                    }
                    if let Some(t) = d.content.filter(|t| !t.is_empty()) {
                        streamed += t.chars().count();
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
            if !limited && self.over_budget(prompt_est, streamed) {
                limited = true;
                stop.cancel();
            }
        })
        .await;
        self.record(usage, (prompt_est, estimate_tokens_of(streamed)));
        let finished = finished?;
        if in_thinking {
            out.content.push_str("</think>");
            on_delta("</think>");
        }
        if let Some((p, c, _)) = usage {
            out.prompt_tokens = p;
            out.completion_tokens = c;
        }
        if limited || (cap.by_budget && out.done_reason.as_deref() == Some("length")) {
            self.mark_limited();
            out.done_reason = Some("spend_limit".into());
            out.cancelled = false;
        } else {
            out.cancelled = !finished;
        }
        Ok(out)
    }

    /// One function-calling step (see [`RuntimeAdapter::chat_tools`]). The
    /// spending limit ends the step with [`RuntimeError::SpendLimit`].
    pub async fn stream_tools(
        &self,
        request: ToolChatRequest,
        on_delta: &(dyn for<'a> Fn(&'a str) + Send + Sync),
        cancel: CancellationToken,
    ) -> RuntimeResult<ToolChatOutcome> {
        self.check_key()?;
        let messages = openai_messages(&request.messages);
        let images: usize = request.messages.iter().map(|m| m.images.len()).sum();
        let tools: Vec<serde_json::Value> = request
            .tools
            .iter()
            .map(|t| {
                json!({ "type": "function", "function": {
                    "name": t.name, "description": t.description, "parameters": t.parameters } })
            })
            .collect();
        let prompt_est =
            estimate_prompt(&messages, images) + estimate_tokens_of(json!(tools).to_string().len());
        let cap = self.answer_cap(prompt_est)?;
        let mut body = self.base_body(&request.model, messages, &cap, self.effort);
        body["tools"] = json!(tools);
        let mut out = ToolChatOutcome::default();
        let resp = tokio::select! {
            _ = cancel.cancelled() => { out.cancelled = true; return Ok(out); }
            r = self.post_stream(&request.model, body) => r?,
        };
        let stop = cancel.child_token();
        let mut limited = false;
        let mut streamed = 0usize;
        let mut usage = None;
        let mut finish = None;
        // Tool calls arrive in fragments keyed by index.
        let mut calls: Vec<(String, String)> = Vec::new();
        let finished = read_sse(resp, &stop, |chunk| {
            if let Some(u) = chunk.usage {
                usage = Some((u.prompt_tokens, u.completion_tokens, u.cost));
            }
            for c in chunk.choices {
                if c.finish_reason.is_some() {
                    finish = c.finish_reason;
                }
                let Some(d) = c.delta else { continue };
                // Reasoning is not shown in agent steps, but it is paid for.
                if let Some(r) = d.reasoning_content.or(d.reasoning) {
                    streamed += r.chars().count();
                }
                if let Some(t) = d.content.filter(|t| !t.is_empty()) {
                    streamed += t.chars().count();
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
                            streamed += a.chars().count();
                            calls[tc.index].1.push_str(&a);
                        }
                    }
                }
            }
            if !limited && self.over_budget(prompt_est, streamed) {
                limited = true;
                stop.cancel();
            }
        })
        .await;
        self.record(usage, (prompt_est, estimate_tokens_of(streamed)));
        let finished = finished?;
        if limited || (cap.by_budget && finish.as_deref() == Some("length")) {
            self.mark_limited();
            return Err(RuntimeError::SpendLimit);
        }
        if let Some((p, c, _)) = usage {
            out.prompt_tokens = p;
            out.completion_tokens = c;
        }
        out.cancelled = !finished;
        out.tool_calls = calls
            .into_iter()
            .filter(|(name, _)| !name.is_empty())
            .map(|(name, args)| ToolCall {
                name,
                arguments: serde_json::from_str(&args).unwrap_or(json!({})),
            })
            .collect();
        Ok(out)
    }

    /// The provider's model list, as cards with BURO's notes applied.
    pub async fn fetch_catalog(&self) -> RuntimeResult<Vec<CloudModelCard>> {
        self.check_key()?;
        if self.provider == CloudProvider::Ollama {
            return self.fetch_ollama_catalog().await;
        }
        let body = self.get_text(&format!("{}/models", self.base)).await?;
        parse_openai_models(self.provider, &body)
            .map_err(|e| RuntimeError::Protocol(format!("lista de modelos: {e}")))
    }

    /// What the provider reports about the key's spending (see
    /// `cloud_usage`). Providers without such an API answer `Unsupported`.
    pub async fn fetch_usage(&self) -> RuntimeResult<crate::ProviderUsage> {
        self.check_key()?;
        let protocol = |e: serde_json::Error| RuntimeError::Protocol(format!("uso: {e}"));
        match self.provider {
            CloudProvider::OpenRouter => {
                let body = self.get_text(&format!("{}/key", self.base)).await?;
                crate::cloud_usage::parse_openrouter_key(&body, chrono::Utc::now())
                    .map_err(protocol)
            }
            CloudProvider::Ollama => {
                let root = self.base.trim_end_matches("/v1").to_string();
                let (balance_url, day_url) = (
                    format!("{root}/api/balance"),
                    format!("{root}/api/usage?range=24h"),
                );
                let (balance, day) =
                    tokio::join!(self.get_text(&balance_url), self.get_text(&day_url));
                let mut u =
                    crate::cloud_usage::parse_ollama_balance(&balance?).map_err(protocol)?;
                if let Some(v) = day
                    .ok()
                    .as_deref()
                    .and_then(crate::cloud_usage::parse_ollama_usage)
                {
                    u.bars.push(crate::UsageBar {
                        label: "Gasto nas últimas 24 h no Ollama".into(),
                        used: v,
                        limit: None,
                        unit: crate::UsageUnit::Usd,
                        resets_at: None,
                    });
                }
                Ok(u)
            }
            CloudProvider::Custom => {
                Err(RuntimeError::Unsupported("usage of a compatible provider"))
            }
        }
    }

    async fn get_text(&self, url: &str) -> RuntimeResult<String> {
        let resp = self.request(reqwest::Method::GET, url).send().await?;
        let status = resp.status();
        let text = resp.text().await?;
        if status.is_success() {
            Ok(text)
        } else {
            Err(status_error(status, &text, ""))
        }
    }

    /// Ollama lists capabilities in `/api/tags`; size and context come from
    /// `/api/show`, a few models at a time.
    async fn fetch_ollama_catalog(&self) -> RuntimeResult<Vec<CloudModelCard>> {
        let root = self.base.trim_end_matches("/v1").to_string();
        let body = self.get_text(&format!("{root}/api/tags")).await?;
        let mut cards = parse_ollama_tags(&body)
            .map_err(|e| RuntimeError::Protocol(format!("lista de modelos: {e}")))?;
        let url = format!("{root}/api/show");
        let ids: Vec<String> = cards.iter().map(|c| c.id.clone()).collect();
        let details: Vec<Option<_>> = futures_util::stream::iter(ids)
            .map(|id: String| {
                let req = self
                    .request(reqwest::Method::POST, &url)
                    .json(&json!({ "model": id }));
                async move {
                    match req.send().await {
                        Ok(r) if r.status().is_success() => {
                            r.text().await.ok().map(|t| parse_ollama_show(&t))
                        }
                        _ => None,
                    }
                }
            })
            .buffered(4)
            .collect()
            .await;
        for (card, d) in cards.iter_mut().zip(details) {
            if let Some(d) = d {
                apply_ollama_details(card, d);
            }
        }
        Ok(cards)
    }
}

/// Puts the chosen effort in the request, in each provider's dialect:
/// OpenRouter's `reasoning` object, `reasoning_effort` elsewhere (Ollama
/// maps "none" to thinking off and any level to on for on/off models).
fn apply_effort(body: &mut serde_json::Value, provider: CloudProvider, e: Effort) {
    match provider {
        CloudProvider::OpenRouter => {
            body["reasoning"] = match e {
                Effort::Off => json!({ "enabled": false }),
                Effort::On => json!({ "enabled": true }),
                level => json!({ "effort": level.level_name() }),
            };
        }
        CloudProvider::Ollama | CloudProvider::Custom => {
            body["reasoning_effort"] = json!(match e {
                Effort::Off => "none",
                Effort::On => "high",
                level => level.level_name().unwrap_or("medium"),
            });
        }
    }
}

/// The provider's model id inside a BURO reference.
pub fn api_model(model: &str) -> &str {
    parse_cloud_ref(model).map_or(model, |(_, id)| id)
}

fn status_error(status: reqwest::StatusCode, text: &str, model: &str) -> RuntimeError {
    let msg = error_message(text).unwrap_or_else(|| text.chars().take(300).collect());
    match status.as_u16() {
        401 => RuntimeError::KeyRejected,
        402 => RuntimeError::NoCredit(msg),
        404 if !model.is_empty() => RuntimeError::ModelNotFound(api_model(model).to_string()),
        429 => RuntimeError::RateLimited(msg),
        _ => RuntimeError::Remote(format!("{status}: {msg}")),
    }
}

#[async_trait]
impl RuntimeAdapter for CloudAdapter {
    fn kind(&self) -> RuntimeKind {
        RuntimeKind::Cloud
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
        RuntimeStatus {
            kind: RuntimeKind::Cloud,
            installed: self.check_key().is_ok(),
            running: self.check_key().is_ok(),
            version: None,
            executable: None,
            endpoint: self.base.clone(),
            managed: false,
        }
    }

    fn install_url(&self) -> &'static str {
        self.provider.keys_url().unwrap_or("")
    }

    /// Nothing to start; and a failed cloud request is never retried
    /// silently (it may have been charged).
    async fn start(&self) -> RuntimeResult<()> {
        Err(RuntimeError::Unsupported("starting a cloud provider"))
    }

    async fn stop(&self) -> RuntimeResult<()> {
        Ok(())
    }

    async fn health_check(&self) -> bool {
        self.check_key().is_ok()
    }

    async fn list_models(&self) -> RuntimeResult<Vec<InstalledModel>> {
        Ok(self
            .fetch_catalog()
            .await?
            .into_iter()
            .map(|c| InstalledModel {
                name: c.reference,
                size: 0,
                digest: None,
                family: c.curated.map(|n| n.family),
                parameter_size: c.parameters_b.map(crate::cloud_catalog::size_label),
                quantization: None,
                modified_at: None,
            })
            .collect())
    }

    async fn loaded_models(&self) -> RuntimeResult<Vec<LoadedModel>> {
        Ok(Vec::new())
    }

    async fn pull_model(
        &self,
        _model: &str,
        _on_progress: &(dyn Fn(PullProgress) + Send + Sync),
        _cancel: CancellationToken,
    ) -> RuntimeResult<()> {
        Err(RuntimeError::Unsupported("cloud models are not downloaded"))
    }

    async fn delete_model(&self, _model: &str) -> RuntimeResult<()> {
        Err(RuntimeError::Unsupported("cloud models are not downloaded"))
    }

    async fn load_model(&self, _model: &str) -> RuntimeResult<()> {
        Ok(())
    }

    async fn unload_model(&self, _model: &str) -> RuntimeResult<()> {
        Ok(())
    }

    async fn chat_stream(
        &self,
        request: ChatRequest,
        on_delta: &(dyn for<'a> Fn(&'a str) + Send + Sync),
        cancel: CancellationToken,
    ) -> RuntimeResult<ChatOutcome> {
        self.stream_chat(request, on_delta, cancel).await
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
    fn references() {
        let r = cloud_ref(CloudProvider::OpenRouter, "deepseek/deepseek-v4-pro");
        assert_eq!(r, "cloud:openrouter/deepseek/deepseek-v4-pro");
        assert_eq!(
            parse_cloud_ref(&r),
            Some((CloudProvider::OpenRouter, "deepseek/deepseek-v4-pro"))
        );
        assert_eq!(api_model("cloud:ollama/kimi-k2.6"), "kimi-k2.6");
        assert_eq!(api_model("qwen3-8b"), "qwen3-8b");
        assert!(parse_cloud_ref("cloud:nope/x").is_none());
        assert!(parse_cloud_ref("cloud:openrouter/").is_none());
        assert!(!is_cloud_ref("llamacpp:qwen3/q4"));
    }

    #[test]
    fn prices() {
        let p = Pricing {
            input_per_million: 1.6,
            output_per_million: 3.2,
        };
        assert!((p.cost(1_000_000, 500_000) - 3.2).abs() < 1e-9);
        assert!(!p.is_free());
    }

    #[test]
    fn budget_caps_the_answer() {
        let a = CloudAdapter::new(CloudProvider::OpenRouter, "http://x", Some("k".into()))
            .with_pricing(Some(Pricing {
                input_per_million: 1.0,
                output_per_million: 10.0,
            }))
            .with_budget(Some(0.01));
        // 1000 prompt tokens cost $0.001; $0.009 left buys 900 answer tokens.
        let cap = a.answer_cap(1000).unwrap();
        assert_eq!(cap.max_tokens, Some(900));
        assert!(cap.by_budget);
        // A model limit below what the budget buys wins.
        let cap = a
            .clone()
            .with_max_output(Some(100))
            .answer_cap(1000)
            .unwrap();
        assert_eq!(cap.max_tokens, Some(100));
        assert!(!cap.by_budget);
        // A prompt that eats the budget is refused before sending.
        assert!(matches!(a.answer_cap(9_990), Err(RuntimeError::SpendLimit)));
        assert!(a.meter().limited);
        // No price known (plan-based): no cap from BURO.
        let plan = CloudAdapter::new(CloudProvider::Ollama, "http://x", Some("k".into()))
            .with_budget(Some(0.0));
        assert_eq!(plan.answer_cap(1000).unwrap().max_tokens, None);
    }

    #[test]
    fn debug_hides_the_key() {
        let a = CloudAdapter::new(
            CloudProvider::OpenRouter,
            "http://x",
            Some("sk-secret".into()),
        );
        assert!(!format!("{a:?}").contains("sk-secret"));
    }
}
