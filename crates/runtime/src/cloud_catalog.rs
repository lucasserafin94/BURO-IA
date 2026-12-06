//! Model cards ("fichas") of cloud models.
//!
//! The automatic part comes from each provider's `/models` API: context,
//! prices, what the model accepts (images, audio), tools, reasoning and its
//! size when the provider says. BURO's curated notes go on top for the main
//! models (strengths, what to use it for, format cautions, roles), so BURO —
//! and later a coordinator model handing out tasks — knows what each one is
//! good at without guessing.

use crate::cloud::{cloud_ref, CloudProvider, Pricing};
use crate::controls::{Effort, EffortControl};
use serde::{Deserialize, Serialize};

/// What a model is good for. Used to describe the team to a coordinator
/// model and to pick a model for a kind of task.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ModelRole {
    /// Plans, splits a request and delegates parts to other models.
    Coordinator,
    Reasoning,
    Coding,
    /// Long tool-using tasks (the BURO agent).
    Agent,
    Vision,
    LongContext,
    Writing,
    Multilingual,
    Fast,
    Cheap,
}

/// Relative level (speed, quality) among cloud models.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Tier {
    Low,
    Medium,
    High,
}

/// Input kinds a model accepts. Output is always text here.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Modalities {
    pub text: bool,
    pub image: bool,
    pub audio: bool,
    pub video: bool,
    pub file: bool,
}

/// BURO's own notes about a model family, written by hand.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CuratedNotes {
    /// Stable family id (`deepseek-v4-pro`), the same on every provider.
    pub family: String,
    pub name: String,
    pub maker: String,
    pub summary: String,
    pub strengths: Vec<String>,
    pub best_for: Vec<String>,
    pub cautions: Vec<String>,
    pub roles: Vec<ModelRole>,
    pub speed: Tier,
    pub quality: Tier,
}

/// Everything BURO knows about one cloud model.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CloudModelCard {
    /// `cloud:<provider>/<id>`, the name used everywhere in BURO.
    pub reference: String,
    pub provider: CloudProvider,
    /// The provider's model id.
    pub id: String,
    pub name: String,
    pub description: Option<String>,
    pub context_length: Option<u32>,
    pub max_output_tokens: Option<u32>,
    /// `None`: the provider does not say (plan-based, like Ollama Cloud).
    pub pricing: Option<Pricing>,
    pub input: Modalities,
    pub tools: bool,
    pub reasoning: bool,
    /// Total parameters, in billions.
    pub parameters_b: Option<f64>,
    /// Parameters active per token (mixture of experts), in billions.
    pub active_parameters_b: Option<f64>,
    pub open_weights: Option<bool>,
    pub curated: Option<CuratedNotes>,
    /// Reasoning effort the provider lets BURO choose (levels and default).
    #[serde(default)]
    pub effort: Option<EffortControl>,
    /// The provider has a paid fast mode for it (Claude Opus).
    #[serde(default)]
    pub fast_mode: bool,
}

impl CloudModelCard {
    pub fn display_name(&self) -> &str {
        self.curated.as_ref().map_or(&self.name, |c| &c.name)
    }

    pub fn has_role(&self, role: ModelRole) -> bool {
        self.curated
            .as_ref()
            .is_some_and(|c| c.roles.contains(&role))
    }

    /// One line describing the model, for a coordinator model choosing who
    /// does what (F13) or for the chat model to know what it runs on.
    pub fn brief(&self) -> String {
        let mut parts = vec![format!(
            "{} (nuvem, {})",
            self.display_name(),
            self.provider.label()
        )];
        if let Some(p) = self.parameters_b {
            parts.push(format!("{} de parâmetros", size_label(p)));
        }
        if let Some(c) = self.context_length {
            parts.push(format!("contexto de {} tokens", tokens_label(c)));
        }
        match self.pricing {
            Some(p) if p.is_free() => parts.push("grátis".into()),
            Some(p) => parts.push(format!(
                "{} entrada / {} saída por 1M tokens",
                usd(p.input_per_million),
                usd(p.output_per_million)
            )),
            None => parts.push("custo pelo plano do provedor".into()),
        }
        let mut can = Vec::new();
        if self.tools {
            can.push("ferramentas");
        }
        if self.input.image {
            can.push("imagens");
        }
        if self.input.audio {
            can.push("áudio");
        }
        if self.reasoning {
            can.push("raciocínio");
        }
        if !can.is_empty() {
            parts.push(format!("aceita {}", can.join(", ")));
        }
        if let Some(c) = &self.curated {
            if !c.best_for.is_empty() {
                parts.push(format!("bom para {}", c.best_for.join("; ")));
            }
            if !c.cautions.is_empty() {
                parts.push(format!("cuidado: {}", c.cautions.join("; ")));
            }
        }
        parts.join(" — ")
    }
}

/// "1,6 tri" / "117 bi".
pub fn size_label(billions: f64) -> String {
    if billions >= 1000.0 {
        format!("{} tri", decimal_comma(billions / 1000.0))
    } else {
        format!("{} bi", decimal_comma(billions))
    }
}

/// "1M" / "262 mil".
pub fn tokens_label(tokens: u32) -> String {
    if tokens >= 1_000_000 {
        format!("{}M", decimal_comma(tokens as f64 / 1_048_576.0))
    } else {
        format!("{} mil", tokens / 1000)
    }
}

/// "US$ 1,60".
pub fn usd(v: f64) -> String {
    format!("US$ {v:.2}").replace('.', ",")
}

fn decimal_comma(v: f64) -> String {
    let s = if (v - v.round()).abs() < 0.05 {
        format!("{v:.0}")
    } else {
        format!("{v:.1}")
    };
    s.replace('.', ",")
}

/// One curated family and the ids it has on each provider.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
struct CuratedEntry {
    ids: Vec<String>,
    parameters_b: Option<f64>,
    active_parameters_b: Option<f64>,
    open_weights: Option<bool>,
    #[serde(flatten)]
    notes: CuratedNotes,
}

const CURATED_JSON: &str = include_str!("cloud_curated.json");

fn curated_entries() -> Vec<CuratedEntry> {
    match serde_json::from_str(CURATED_JSON) {
        Ok(v) => v,
        Err(e) => {
            tracing::error!(error = %e, "curated cloud model notes are malformed");
            Vec::new()
        }
    }
}

/// Whether a provider id is `base` or a dated snapshot of it
/// (`deepseek/deepseek-v4-pro-0813`, `deepseek-v4-pro:0813`).
fn same_family(id: &str, base: &str) -> bool {
    let id = id.to_ascii_lowercase();
    let base = base.to_ascii_lowercase();
    match id.strip_prefix(&base) {
        Some("") => true,
        Some(rest) => {
            let mut c = rest.chars();
            matches!(c.next(), Some('-' | ':')) && rest.len() > 1 && c.all(|ch| ch.is_ascii_digit())
        }
        None => false,
    }
}

/// Families of the curated notes, for the UI and tests.
pub fn curated_families() -> Vec<String> {
    curated_entries()
        .into_iter()
        .map(|e| e.notes.family)
        .collect()
}

/// Puts BURO's notes on the cards they describe, and fills sizes the
/// provider did not report.
pub fn apply_curated(cards: &mut [CloudModelCard]) {
    let entries = curated_entries();
    for card in cards.iter_mut() {
        let Some(e) = entries
            .iter()
            .find(|e| e.ids.iter().any(|base| same_family(&card.id, base)))
        else {
            continue;
        };
        card.curated = Some(e.notes.clone());
        card.parameters_b = card.parameters_b.or(e.parameters_b);
        card.active_parameters_b = card.active_parameters_b.or(e.active_parameters_b);
        card.open_weights = card.open_weights.or(e.open_weights);
    }
}

// ------------------------------------------------------------ OpenAI-style `/models`

#[derive(Deserialize)]
struct ModelList {
    #[serde(default)]
    data: Vec<ApiModel>,
}

/// OpenRouter's `/models` entry. Other OpenAI-compatible providers send a
/// subset (often just `id`), so everything else is optional.
#[derive(Deserialize)]
struct ApiModel {
    id: String,
    name: Option<String>,
    description: Option<String>,
    context_length: Option<u64>,
    architecture: Option<Architecture>,
    pricing: Option<ApiPricing>,
    top_provider: Option<TopProvider>,
    supported_parameters: Option<Vec<String>>,
    hugging_face_id: Option<String>,
    reasoning: Option<ApiReasoning>,
}

/// OpenRouter's per-model `reasoning` object.
#[derive(Deserialize)]
struct ApiReasoning {
    #[serde(default)]
    mandatory: bool,
    /// Omitted: no effort levels; `null`: every gateway level.
    #[serde(default)]
    supported_efforts: Option<serde_json::Value>,
    default_effort: Option<String>,
    default_enabled: Option<bool>,
}

/// The effort control of an OpenRouter-style model.
fn api_effort(reasoning: Option<&ApiReasoning>, params: &[String]) -> Option<EffortControl> {
    let Some(r) = reasoning else {
        // Only `reasoning` among the parameters: on/off, default unknown.
        return params
            .iter()
            .any(|p| p == "reasoning")
            .then(|| EffortControl::on_off(None));
    };
    let mut levels: Vec<Effort> = match &r.supported_efforts {
        Some(serde_json::Value::Array(a)) => a
            .iter()
            .filter_map(|v| v.as_str().and_then(Effort::from_api))
            .filter(|e| *e != Effort::Off)
            .collect(),
        Some(serde_json::Value::Null) => vec![Effort::Low, Effort::Medium, Effort::High],
        _ => vec![Effort::On],
    };
    if !r.mandatory {
        levels.push(Effort::Off);
    }
    let default = match (r.default_enabled, r.default_effort.as_deref()) {
        (Some(false), _) | (_, Some("none")) => Some(Effort::Off),
        (_, Some(e)) => Effort::from_api(e).or(Some(Effort::On)),
        (Some(true), None) => Some(Effort::On),
        (None, None) => None,
    };
    EffortControl::new(levels, default)
}

#[derive(Deserialize)]
struct Architecture {
    #[serde(default)]
    input_modalities: Vec<String>,
    #[serde(default)]
    output_modalities: Vec<String>,
}

#[derive(Deserialize)]
struct ApiPricing {
    prompt: Option<String>,
    completion: Option<String>,
}

#[derive(Deserialize)]
struct TopProvider {
    max_completion_tokens: Option<u64>,
}

/// US dollars per token (as a string) → per million tokens. Negative values
/// mean "variable" (routers such as `openrouter/auto`).
fn per_million(v: Option<&str>) -> Option<f64> {
    let x: f64 = v?.trim().parse().ok()?;
    (x >= 0.0 && x.is_finite()).then_some(x * 1_000_000.0)
}

fn clamp_u32(v: Option<u64>) -> Option<u32> {
    v.filter(|n| *n > 0).map(|n| n.min(u32::MAX as u64) as u32)
}

/// Parses an OpenAI-style `/models` answer (OpenRouter's or any compatible
/// provider's). Models that do not answer with text (image generators,
/// embeddings) are left out.
pub fn parse_openai_models(
    provider: CloudProvider,
    body: &str,
) -> Result<Vec<CloudModelCard>, serde_json::Error> {
    let list: ModelList = serde_json::from_str(body)?;
    let mut out: Vec<CloudModelCard> = list
        .data
        .into_iter()
        .filter(|m| {
            m.architecture.as_ref().is_none_or(|a| {
                a.output_modalities.is_empty() || a.output_modalities.iter().any(|o| o == "text")
            }) && !m.id.to_ascii_lowercase().contains("embed")
        })
        .map(|m| {
            let inputs: Vec<String> = m
                .architecture
                .as_ref()
                .map(|a| a.input_modalities.clone())
                .unwrap_or_default();
            let has = |k: &str| inputs.iter().any(|i| i == k);
            let params = m.supported_parameters.unwrap_or_default();
            let effort = api_effort(m.reasoning.as_ref(), &params);
            let pricing = m.pricing.as_ref().and_then(|p| {
                Some(Pricing {
                    input_per_million: per_million(p.prompt.as_deref())?,
                    output_per_million: per_million(p.completion.as_deref())?,
                })
            });
            CloudModelCard {
                reference: cloud_ref(provider, &m.id),
                provider,
                name: m.name.unwrap_or_else(|| m.id.clone()),
                description: m.description.filter(|d| !d.trim().is_empty()),
                context_length: clamp_u32(m.context_length),
                max_output_tokens: clamp_u32(m.top_provider.and_then(|t| t.max_completion_tokens)),
                pricing,
                input: Modalities {
                    text: inputs.is_empty() || has("text"),
                    image: has("image"),
                    audio: has("audio"),
                    video: has("video"),
                    file: has("file"),
                },
                // A generic OpenAI-compatible /models endpoint often returns
                // only model IDs (the NVIDIA endpoint does this). For that
                // provider, don't disable the agent solely because capability
                // metadata is absent; the chat-completions endpoint is already
                // expected to support the standard tool-calling shape.
                tools: provider == CloudProvider::Custom || params.iter().any(|p| p == "tools"),
                reasoning: params.iter().any(|p| p == "reasoning"),
                parameters_b: None,
                active_parameters_b: None,
                open_weights: m.hugging_face_id.map(|h| !h.trim().is_empty()),
                curated: None,
                effort,
                fast_mode: false,
                id: m.id,
            }
        })
        .collect();
    if matches!(provider, CloudProvider::OpenAi | CloudProvider::Google) {
        for c in out.iter_mut() {
            // Gemini's compatible list names models `models/gemini-…`.
            if let Some(id) = c.id.strip_prefix("models/").map(String::from) {
                c.reference = cloud_ref(provider, &id);
                if c.name == c.id {
                    c.name = id.clone();
                }
                c.id = id;
            }
        }
        out.retain(|c| writes_text(provider, &c.id));
        apply_known(&mut out);
    }
    apply_curated(&mut out);
    Ok(out)
}

/// Chat models of OpenAI's and Google's lists (both also list image,
/// voice, embedding and moderation models).
fn writes_text(provider: CloudProvider, id: &str) -> bool {
    let id = id.to_ascii_lowercase();
    if known_models()
        .iter()
        .any(|k| k.provider == provider && same_family(&id, &k.id))
    {
        return true;
    }
    const NOT_CHAT: [&str; 18] = [
        "audio",
        "realtime",
        "tts",
        "transcribe",
        "image",
        "embed",
        "moderation",
        "whisper",
        "dall-e",
        "davinci",
        "babbage",
        "search",
        "computer-use",
        "live",
        "veo",
        "imagen",
        "lyria",
        "aqa",
    ];
    let chat_prefix = match provider {
        CloudProvider::OpenAi => ["gpt-", "o1", "o3", "o4", "chatgpt-"]
            .iter()
            .any(|p| id.starts_with(p)),
        CloudProvider::Google => id.starts_with("gemini-"),
        _ => true,
    };
    chat_prefix && !NOT_CHAT.iter().any(|w| id.contains(w))
}

// ------------------------------------------------------------ known prices

/// Price, context and effort of models whose providers do not publish
/// them in `/models` (Anthropic, OpenAI, Google): a snapshot of the list
/// prices, refreshed with BURO.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct KnownModel {
    pub provider: CloudProvider,
    pub id: String,
    pub name: String,
    pub input: f64,
    pub output: f64,
    pub context: Option<u32>,
    pub max_output: Option<u32>,
    #[serde(default)]
    pub image: bool,
    #[serde(default)]
    pub audio: bool,
    #[serde(default)]
    pub video: bool,
    #[serde(default)]
    pub file: bool,
    #[serde(default)]
    pub tools: bool,
    pub efforts: Option<Vec<String>>,
    pub default_effort: Option<String>,
    #[serde(default)]
    pub fast: bool,
}

#[derive(Deserialize)]
struct KnownDoc {
    models: Vec<KnownModel>,
}

const KNOWN_JSON: &str = include_str!("cloud_known.json");

pub fn known_models() -> Vec<KnownModel> {
    match serde_json::from_str::<KnownDoc>(KNOWN_JSON) {
        Ok(d) => d.models,
        Err(e) => {
            tracing::error!(error = %e, "known cloud model prices are malformed");
            Vec::new()
        }
    }
}

/// Fills price, context, inputs and effort that the provider's list does
/// not carry, from the known-models snapshot (exact id or dated snapshot).
pub fn apply_known(cards: &mut [CloudModelCard]) {
    let known = known_models();
    for c in cards.iter_mut() {
        let Some(k) = known
            .iter()
            .filter(|k| k.provider == c.provider && same_family(&c.id, &k.id))
            .max_by_key(|k| k.id.len())
        else {
            continue;
        };
        if c.pricing.is_none() {
            c.pricing = Some(Pricing {
                input_per_million: k.input,
                output_per_million: k.output,
            });
        }
        c.context_length = c.context_length.or(k.context);
        c.max_output_tokens = c.max_output_tokens.or(k.max_output);
        c.input.image |= k.image;
        c.input.audio |= k.audio;
        c.input.video |= k.video;
        c.input.file |= k.file;
        c.tools |= k.tools;
        if c.name == c.id {
            c.name = k.name.clone();
        }
        if c.effort.is_none() {
            if let Some(levels) = &k.efforts {
                let levels: Vec<Effort> =
                    levels.iter().filter_map(|l| Effort::from_api(l)).collect();
                c.effort = EffortControl::new(
                    levels,
                    k.default_effort.as_deref().and_then(Effort::from_api),
                );
            }
        }
        c.reasoning |= c.effort.is_some();
        c.fast_mode |= k.fast;
    }
}

// ------------------------------------------------------------ Anthropic

#[derive(Deserialize)]
struct AnthropicList {
    #[serde(default)]
    data: Vec<AnthropicModel>,
    #[serde(default)]
    has_more: bool,
    last_id: Option<String>,
}

#[derive(Deserialize)]
struct AnthropicModel {
    id: String,
    display_name: Option<String>,
    max_input_tokens: Option<u64>,
    max_tokens: Option<u64>,
    #[serde(default)]
    capabilities: serde_json::Value,
}

/// Effort levels from a Claude model's `capabilities`: named levels with
/// adaptive thinking, or on/off for models that take a thinking budget.
fn anthropic_effort(caps: &serde_json::Value) -> Option<EffortControl> {
    let supported = |v: &serde_json::Value| v["supported"].as_bool().unwrap_or(false);
    let levels: Vec<Effort> = ["low", "medium", "high", "xhigh", "max"]
        .into_iter()
        .filter(|l| supported(&caps["effort"][l]))
        .filter_map(Effort::from_api)
        .collect();
    if supported(&caps["effort"]) && !levels.is_empty() {
        return EffortControl::new(levels, None);
    }
    (supported(&caps["thinking"]["types"]["enabled"])
        && !supported(&caps["thinking"]["types"]["adaptive"]))
    .then(|| EffortControl::on_off(Some(false)))
}

/// Parses one page of Anthropic's `GET /v1/models`. Returns the cards and,
/// when there are more, the id to continue after.
pub fn parse_anthropic_models(
    body: &str,
) -> Result<(Vec<CloudModelCard>, Option<String>), serde_json::Error> {
    let list: AnthropicList = serde_json::from_str(body)?;
    let next = list.has_more.then_some(list.last_id).flatten();
    let mut out: Vec<CloudModelCard> = list
        .data
        .into_iter()
        .map(|m| {
            let caps = &m.capabilities;
            let effort = anthropic_effort(caps);
            CloudModelCard {
                reference: cloud_ref(CloudProvider::Anthropic, &m.id),
                provider: CloudProvider::Anthropic,
                name: m.display_name.unwrap_or_else(|| m.id.clone()),
                description: None,
                context_length: clamp_u32(m.max_input_tokens),
                max_output_tokens: clamp_u32(m.max_tokens),
                pricing: None,
                input: Modalities {
                    text: true,
                    image: caps["image_input"]["supported"].as_bool().unwrap_or(false),
                    ..Default::default()
                },
                tools: true,
                reasoning: caps["thinking"]["supported"].as_bool().unwrap_or(false),
                parameters_b: None,
                active_parameters_b: None,
                open_weights: Some(false),
                curated: None,
                effort,
                fast_mode: false,
                id: m.id,
            }
        })
        .collect();
    apply_known(&mut out);
    apply_curated(&mut out);
    Ok((out, next))
}

// ------------------------------------------------------------ Ollama Cloud

#[derive(Deserialize)]
struct OllamaTags {
    #[serde(default)]
    models: Vec<OllamaTag>,
}

#[derive(Deserialize)]
struct OllamaTag {
    name: String,
    #[serde(default)]
    capabilities: Vec<String>,
}

/// Size and context from Ollama's `/api/show`.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct OllamaDetails {
    pub parameters: Option<u64>,
    pub context_length: Option<u32>,
    pub effort: Option<EffortControl>,
}

pub fn parse_ollama_show(body: &str) -> OllamaDetails {
    let Ok(v) = serde_json::from_str::<serde_json::Value>(body) else {
        return OllamaDetails::default();
    };
    let info = v.get("model_info").and_then(|i| i.as_object());
    OllamaDetails {
        parameters: info
            .and_then(|i| i.get("general.parameter_count"))
            .and_then(|p| p.as_u64())
            .filter(|p| *p > 0),
        context_length: info
            .and_then(|i| {
                i.iter()
                    .find(|(k, _)| k.ends_with(".context_length"))
                    .and_then(|(_, v)| v.as_u64())
            })
            .and_then(|c| clamp_u32(Some(c))),
        effort: v.get("thinking").and_then(EffortControl::from_ollama),
    }
}

/// Parses Ollama's `/api/tags`. Only models that write text
/// (`completion`) are kept. Ollama Cloud is paid by plan, so there is no
/// per-token price.
pub fn parse_ollama_tags(body: &str) -> Result<Vec<CloudModelCard>, serde_json::Error> {
    let tags: OllamaTags = serde_json::from_str(body)?;
    let mut out: Vec<CloudModelCard> = tags
        .models
        .into_iter()
        .filter(|m| m.capabilities.is_empty() || m.capabilities.iter().any(|c| c == "completion"))
        .map(|m| {
            let has = |k: &str| m.capabilities.iter().any(|c| c == k);
            CloudModelCard {
                reference: cloud_ref(CloudProvider::Ollama, &m.name),
                provider: CloudProvider::Ollama,
                name: m.name.clone(),
                description: None,
                context_length: None,
                max_output_tokens: None,
                pricing: None,
                input: Modalities {
                    text: true,
                    image: has("vision"),
                    ..Default::default()
                },
                tools: has("tools"),
                reasoning: has("thinking"),
                parameters_b: None,
                active_parameters_b: None,
                open_weights: None,
                curated: None,
                // Refined by `/api/show` (named levels) when it answers.
                effort: has("thinking").then(|| EffortControl::on_off(None)),
                fast_mode: false,
                id: m.name,
            }
        })
        .collect();
    apply_curated(&mut out);
    Ok(out)
}

/// Adds `/api/show` details to an Ollama card.
pub fn apply_ollama_details(card: &mut CloudModelCard, d: OllamaDetails) {
    if let Some(p) = d.parameters {
        card.parameters_b = Some((p as f64 / 1e9 * 10.0).round() / 10.0);
    }
    card.context_length = d.context_length.or(card.context_length);
    if d.effort.is_some() {
        card.effort = d.effort;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const OPENROUTER: &str = r#"{"data":[
      {"id":"deepseek/deepseek-v4-pro","name":"DeepSeek: DeepSeek V4 Pro 0423",
       "description":"DeepSeek V4 Pro is a large-scale Mixture-of-Experts model",
       "context_length":1048576,
       "architecture":{"input_modalities":["text"],"output_modalities":["text"]},
       "pricing":{"prompt":"0.0000016","completion":"0.0000032"},
       "top_provider":{"max_completion_tokens":393216},
       "supported_parameters":["max_tokens","reasoning","tools"],
       "hugging_face_id":"deepseek-ai/DeepSeek-V4-Pro",
       "reasoning":{"mandatory":false,"supported_efforts":["max","high","low"],"default_effort":"high","default_enabled":true}},
      {"id":"moonshotai/kimi-k2.6","name":"MoonshotAI: Kimi K2.6","context_length":262144,
       "architecture":{"input_modalities":["text","image"],"output_modalities":["text"]},
       "pricing":{"prompt":"0.00000065","completion":"0.00000341"},
       "supported_parameters":["tools","reasoning"]},
      {"id":"openrouter/auto","name":"Auto Router","pricing":{"prompt":"-1","completion":"-1"}},
      {"id":"some/image-model","architecture":{"input_modalities":["text"],"output_modalities":["image"]}},
      {"id":"z-ai/glm-5.3-prime","name":"GLM 5.3 Prime"}
    ]}"#;

    #[test]
    fn openrouter_cards_have_prices_and_capabilities() {
        let cards = parse_openai_models(CloudProvider::OpenRouter, OPENROUTER).unwrap();
        assert_eq!(cards.len(), 4, "image-only model is left out");
        let ds = &cards[0];
        assert_eq!(ds.reference, "cloud:openrouter/deepseek/deepseek-v4-pro");
        assert_eq!(ds.context_length, Some(1_048_576));
        assert_eq!(ds.max_output_tokens, Some(393_216));
        let p = ds.pricing.unwrap();
        assert!((p.input_per_million - 1.6).abs() < 1e-9);
        assert!((p.output_per_million - 3.2).abs() < 1e-9);
        assert!(ds.tools && ds.reasoning && !ds.input.image);
        assert_eq!(ds.open_weights, Some(true));
        // Curated notes fill what the API does not say.
        let c = ds.curated.as_ref().unwrap();
        assert_eq!(c.family, "deepseek-v4-pro");
        assert_eq!(ds.parameters_b, Some(1600.0));
        assert_eq!(ds.display_name(), "DeepSeek V4 Pro");
        let e = ds.effort.as_ref().unwrap();
        assert_eq!(
            e.levels,
            vec![Effort::Off, Effort::Low, Effort::High, Effort::Max]
        );
        assert_eq!(e.default, Some(Effort::High));
        // Only "reasoning" among the parameters: on/off.
        assert_eq!(
            cards[1].effort.as_ref().unwrap().levels,
            vec![Effort::Off, Effort::On]
        );
        assert!(cards[1].input.image);
        assert_eq!(cards[2].pricing, None, "variable price is unknown");
        // A different model whose id starts like a curated one is not it.
        assert!(cards[3].curated.is_none());
    }

    #[test]
    fn dated_snapshots_share_the_notes() {
        assert!(same_family(
            "deepseek/deepseek-v4-pro-0813",
            "deepseek/deepseek-v4-pro"
        ));
        assert!(same_family("deepseek-v4-pro:0813", "deepseek-v4-pro"));
        assert!(!same_family("z-ai/glm-5.3-flash", "z-ai/glm-5.3"));
        assert!(!same_family("z-ai/glm-5.3:batch", "z-ai/glm-5.3"));
    }

    #[test]
    fn ollama_tags_and_show() {
        let tags = r#"{"models":[
          {"name":"kimi-k2.6","size":595148192736,"capabilities":["vision","thinking","completion","tools"]},
          {"name":"clef:27b","capabilities":["decision","vision"]},
          {"name":"gpt-oss:120b","capabilities":["completion","tools","thinking"]}]}"#;
        let mut cards = parse_ollama_tags(tags).unwrap();
        assert_eq!(cards.len(), 2);
        assert_eq!(cards[0].reference, "cloud:ollama/kimi-k2.6");
        assert!(cards[0].input.image && cards[0].tools && cards[0].reasoning);
        assert_eq!(cards[0].pricing, None);
        assert_eq!(cards[0].curated.as_ref().unwrap().family, "kimi-k2.6");
        let show = r#"{"model_info":{"general.parameter_count":1042000000000,"kimi-k2.context_length":262144},
            "thinking":{"values":[false,true],"default":true}}"#;
        apply_ollama_details(&mut cards[0], parse_ollama_show(show));
        assert_eq!(cards[0].parameters_b, Some(1042.0));
        assert_eq!(cards[0].context_length, Some(262_144));
        assert_eq!(cards[0].effort.as_ref().unwrap().default, Some(Effort::On));
        assert_eq!(cards[1].curated.as_ref().unwrap().family, "gpt-oss-120b");
    }

    #[test]
    fn minimal_compatible_list() {
        let models = r#"{"object":"list","data":[{"id":"meu-modelo","object":"model"}]}"#;
        let cards = parse_openai_models(CloudProvider::Custom, models).unwrap();
        assert_eq!(cards[0].reference, "cloud:custom/meu-modelo");
        assert!(cards[0].input.text);
        assert!(
            cards[0].tools,
            "compatible providers get tool support by default"
        );
        assert_eq!(cards[0].pricing, None);

        let openrouter = parse_openai_models(CloudProvider::OpenRouter, models).unwrap();
        assert!(
            !openrouter[0].tools,
            "other providers still require explicit metadata"
        );
    }

    #[test]
    fn curated_notes_are_complete() {
        let entries = curated_entries();
        assert!(entries.len() >= 12);
        for e in &entries {
            let n = &e.notes;
            assert!(!e.ids.is_empty(), "{}", n.family);
            assert!(
                !n.summary.is_empty() && !n.strengths.is_empty(),
                "{}",
                n.family
            );
            assert!(
                !n.best_for.is_empty() && !n.roles.is_empty(),
                "{}",
                n.family
            );
        }
        for f in ["deepseek-v4-pro", "kimi-k2.6", "glm-5.3", "gpt-oss-120b"] {
            assert!(curated_families().iter().any(|x| x == f), "{f}");
        }
    }

    #[test]
    fn brief_for_a_coordinator() {
        let mut cards = parse_openai_models(CloudProvider::OpenRouter, OPENROUTER).unwrap();
        let b = cards.remove(0).brief();
        assert!(b.starts_with("DeepSeek V4 Pro (nuvem, OpenRouter)"), "{b}");
        assert!(b.contains("1,6 tri de parâmetros"), "{b}");
        assert!(b.contains("contexto de 1M tokens"), "{b}");
        assert!(b.contains("US$ 1,60 entrada"), "{b}");
        assert!(b.contains("bom para"), "{b}");
    }

    #[test]
    fn mandatory_reasoning_cannot_be_turned_off() {
        let r = ApiReasoning {
            mandatory: true,
            supported_efforts: Some(serde_json::json!(["high", "medium", "low"])),
            default_effort: Some("medium".into()),
            default_enabled: Some(true),
        };
        let e = api_effort(Some(&r), &[]).unwrap();
        assert_eq!(e.levels, vec![Effort::Low, Effort::Medium, Effort::High]);
        assert!(api_effort(None, &["tools".into()]).is_none());
        let off = ApiReasoning {
            mandatory: false,
            supported_efforts: None,
            default_effort: None,
            default_enabled: Some(false),
        };
        let e = api_effort(Some(&off), &[]).unwrap();
        assert_eq!(e.levels, vec![Effort::Off, Effort::On]);
        assert_eq!(e.default, Some(Effort::Off));
    }
}
