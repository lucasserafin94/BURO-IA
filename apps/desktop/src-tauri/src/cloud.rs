//! Cloud models with the user's own key (OpenRouter, Ollama Cloud or any
//! OpenAI-compatible provider). The user pays the provider directly.
//!
//! Local-first rules: off by default, only with the internet on, never
//! picked by "Automático" unless the person allowed it, a spending limit per
//! day and per conversation, and the keys stay in the OS credential store.
//! The computer is the only one that calls the cloud: the phone and the
//! relay only see the answers. Logs never carry message content or keys.

use crate::error::{CmdResult, CommandError};
use crate::settings::{AppSettings, InternetAccess};
use crate::state::{AppState, RuntimeModel};
use buro_conversations::CloudUsage;
use buro_core::{Capability, RuntimeKind};
use buro_runtime::{
    parse_cloud_ref, size_label, usd, CachePrefix, CloudAdapter, CloudModelCard, CloudProvider,
    Dialect, InstalledModel, Meter, ModelRole, Tier, UsageBar, UsageUnit,
};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::{Arc, RwLock};

/// A provider's model list, cached on disk (`<data>/cloud/<provider>.json`).
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CatalogFile {
    pub fetched_at: DateTime<Utc>,
    pub base_url: String,
    pub models: Vec<CloudModelCard>,
}

/// Cached catalogs of every provider.
pub struct CloudState {
    dir: PathBuf,
    catalogs: RwLock<BTreeMap<CloudProvider, CatalogFile>>,
}

const FREE_ROUTER: &str = "cloud:openrouter/openrouter/free";

fn free_router_card() -> CloudModelCard {
    CloudModelCard {
        reference: FREE_ROUTER.into(),
        provider: CloudProvider::OpenRouter,
        id: "openrouter/free".into(),
        name: "OpenRouter · Roteador gratuito".into(),
        description: Some("Escolhe entre os modelos gratuitos disponíveis que atendem ao pedido, inclusive ferramentas. Sujeito à cota do OpenRouter.".into()),
        // This route serves different context sizes. Keep a conservative window.
        context_length: Some(16_384),
        max_output_tokens: None,
        pricing: Some(buro_runtime::Pricing { input_per_million: 0.0, output_per_million: 0.0 }),
        input: buro_runtime::Modalities { text: true, image: true, ..Default::default() },
        tools: true,
        reasoning: false,
        parameters_b: None,
        active_parameters_b: None,
        open_weights: None,
        curated: None,
        effort: None,
        fast_mode: false,
    }
}

impl CloudState {
    pub fn new(dir: PathBuf) -> Self {
        let mut catalogs = BTreeMap::new();
        for p in CloudProvider::ALL {
            let path = dir.join(format!("{}.json", p.id()));
            if let Some(mut c) = std::fs::read_to_string(&path)
                .ok()
                .and_then(|t| serde_json::from_str::<CatalogFile>(&t).ok())
            {
                // Older custom-provider catalogs were cached before model
                // tool metadata was inferred for OpenAI-compatible APIs.
                // Upgrade the in-memory cards on load so an existing NVIDIA
                // catalog can use tools without requiring a manual refresh.
                if p == CloudProvider::Custom {
                    for model in &mut c.models {
                        model.tools = true;
                    }
                }
                catalogs.insert(p, c);
            }
        }
        Self {
            dir,
            catalogs: RwLock::new(catalogs),
        }
    }

    pub fn catalog(&self, p: CloudProvider) -> Option<CatalogFile> {
        self.catalogs.read().ok()?.get(&p).cloned()
    }

    pub fn card(&self, reference: &str) -> Option<CloudModelCard> {
        if reference == FREE_ROUTER {
            return Some(free_router_card());
        }
        let (p, _) = parse_cloud_ref(reference)?;
        self.catalogs
            .read()
            .ok()?
            .get(&p)?
            .models
            .iter()
            .find(|m| m.reference == reference)
            .cloned()
    }

    fn save(&self, p: CloudProvider, file: CatalogFile) -> CmdResult<()> {
        std::fs::create_dir_all(&self.dir)?;
        std::fs::write(
            self.dir.join(format!("{}.json", p.id())),
            serde_json::to_vec_pretty(&file)?,
        )?;
        if let Ok(mut c) = self.catalogs.write() {
            c.insert(p, file);
        }
        Ok(())
    }

    fn forget(&self, p: CloudProvider) {
        let _ = std::fs::remove_file(self.dir.join(format!("{}.json", p.id())));
        if let Ok(mut c) = self.catalogs.write() {
            c.remove(&p);
        }
    }
}

fn key_name(p: CloudProvider) -> String {
    format!("cloud-key-{}", p.id())
}

/// The provider's key from the OS credential store.
pub(crate) fn key(p: CloudProvider) -> Option<String> {
    crate::secrets::get(&key_name(p))
        .ok()
        .flatten()
        .filter(|k| !k.trim().is_empty())
}

fn base_url(p: CloudProvider, settings: &AppSettings) -> Option<String> {
    match p.default_base_url() {
        Some(u) => Some(u.to_string()),
        None => settings
            .cloud
            .custom_url
            .as_deref()
            .map(str::trim)
            .filter(|u| !u.is_empty())
            .map(String::from),
    }
}

/// Whether a provider can be called: an address and, when needed, a key.
fn provider_ready(p: CloudProvider, settings: &AppSettings) -> bool {
    base_url(p, settings).is_some() && (!p.requires_key() || key(p).is_some())
}

/// Why no cloud model can answer right now (`None`: they can).
pub fn unavailable_reason(settings: &AppSettings) -> Option<String> {
    if !settings.cloud.enabled {
        return Some(
            "Os modelos de nuvem estão desligados. Ligue em Configurações → Nuvem.".into(),
        );
    }
    if settings.internet == InternetAccess::Off {
        return Some(
            "A internet está desligada, e os modelos de nuvem precisam dela. Ligue no botão do globo, abaixo da caixa de mensagem."
                .into(),
        );
    }
    if !CloudProvider::ALL
        .iter()
        .any(|p| provider_ready(*p, settings))
    {
        return Some(
            "Nenhum provedor de nuvem tem chave. Adicione uma em Configurações → Nuvem.".into(),
        );
    }
    None
}

/// Why one cloud model cannot answer right now.
pub fn model_unavailable_reason(
    state: &AppState,
    settings: &AppSettings,
    reference: &str,
) -> String {
    if let Some(r) = unavailable_reason(settings) {
        return r;
    }
    let Some((p, _)) = parse_cloud_ref(reference) else {
        return "Modelo de nuvem inválido.".into();
    };
    if !provider_ready(p, settings) {
        return format!(
            "Falta a chave do {}. Adicione em Configurações → Nuvem.",
            p.label()
        );
    }
    if state.cloud.card(reference).is_none() {
        return format!(
            "O {} não lista mais esse modelo. Atualize a lista em Configurações → Nuvem ou escolha outro.",
            p.label()
        );
    }
    "Esse modelo de nuvem não está disponível agora.".into()
}

/// Cloud models offered in the model picker: BURO's curated ones and those
/// the person pinned, from providers that have a key. Empty while cloud
/// models are off or the internet is off.
pub fn picker_models(state: &AppState, settings: &AppSettings) -> Vec<CloudModelCard> {
    if unavailable_reason(settings).is_some() {
        return Vec::new();
    }
    let mut out: Vec<CloudModelCard> = CloudProvider::ALL
        .into_iter()
        .filter(|p| provider_ready(*p, settings))
        .filter_map(|p| state.cloud.catalog(p))
        .flat_map(|c| c.models)
        .filter(|m| m.reference != FREE_ROUTER)
        .filter(|m| m.curated.is_some() || settings.cloud.pinned.contains(&m.reference))
        // A per-token model with no known price could not be held to the
        // spending limit: it is not offered.
        .filter(|m| !m.provider.priced_per_token() || m.pricing.is_some())
        .collect();
    if provider_ready(CloudProvider::OpenRouter, settings) {
        out.push(free_router_card());
    }
    let quality = |m: &CloudModelCard| match m.curated.as_ref().map(|c| c.quality) {
        Some(Tier::High) => 0,
        Some(Tier::Medium) => 1,
        Some(Tier::Low) => 2,
        None => 3,
    };
    out.sort_by(|a, b| {
        a.provider
            .cmp(&b.provider)
            .then(quality(a).cmp(&quality(b)))
            .then(a.display_name().cmp(b.display_name()))
    });
    out
}

/// What BURO can do with a cloud model (for the router and the picker).
pub fn capabilities(card: &CloudModelCard) -> Vec<Capability> {
    let mut caps = vec![Capability::Chat];
    if card.reasoning || card.has_role(ModelRole::Reasoning) {
        caps.push(Capability::Reasoning);
    }
    if card.has_role(ModelRole::Coding) {
        caps.push(Capability::Coding);
    }
    if card.tools {
        caps.push(Capability::Tools);
    }
    if card.input.image {
        caps.push(Capability::Vision);
    }
    caps
}

fn as_runtime_model(card: &CloudModelCard) -> RuntimeModel {
    RuntimeModel {
        runtime: RuntimeKind::Cloud,
        model: InstalledModel {
            name: card.reference.clone(),
            size: 0,
            digest: None,
            family: card.curated.as_ref().map(|c| c.family.clone()),
            parameter_size: card.parameters_b.map(size_label),
            quantization: None,
            modified_at: None,
        },
    }
}

/// Cloud models the chat may use for this request: the picker's when
/// "Automático" may use the cloud, and the one the person chose.
pub fn chat_candidates(
    state: &AppState,
    settings: &AppSettings,
    explicit: Option<&str>,
) -> Vec<RuntimeModel> {
    if unavailable_reason(settings).is_some() {
        return Vec::new();
    }
    let chosen = explicit.or(if settings.auto_mode {
        None
    } else {
        settings.chat_model.as_deref()
    });
    let mut out: Vec<RuntimeModel> = Vec::new();
    if settings.cloud.use_in_auto {
        out.extend(picker_models(state, settings).iter().map(as_runtime_model));
    }
    // The model of this request and the ones chosen for a kind of work.
    for card in chosen
        .into_iter()
        .chain(settings.role_models.all().map(String::as_str))
        .filter(|r| parse_cloud_ref(r).is_some_and(|(p, _)| provider_ready(p, settings)))
        .filter_map(|r| state.cloud.card(r))
    {
        if !out.iter().any(|m| m.model.name == card.reference) {
            out.push(as_runtime_model(&card));
        }
    }
    out
}

/// The cloud model the person picked for this request, if any.
pub fn wanted(settings: &AppSettings, explicit: Option<&str>) -> Option<String> {
    explicit
        .or(if settings.auto_mode {
            None
        } else {
            settings.chat_model.as_deref()
        })
        .filter(|r| buro_runtime::is_cloud_ref(r))
        .map(String::from)
}

/// Spent so far, in US dollars.
#[derive(Debug, Clone, Copy, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Spend {
    pub today_usd: f64,
    pub conversation_usd: f64,
}

fn start_of_today() -> DateTime<Utc> {
    let now = chrono::Local::now();
    now.date_naive()
        .and_hms_opt(0, 0, 0)
        .and_then(|d| d.and_local_timezone(chrono::Local).earliest())
        .map(|d| d.with_timezone(&Utc))
        .unwrap_or_else(|| now.with_timezone(&Utc) - chrono::Duration::hours(24))
}

pub fn spend(state: &AppState, conversation_id: Option<&str>) -> CmdResult<Spend> {
    let store = state.store()?;
    Ok(Spend {
        today_usd: store.cloud_spend_since(start_of_today())?,
        conversation_usd: match conversation_id {
            Some(id) => store.cloud_spend_for_conversation(id)?,
            None => 0.0,
        },
    })
}

fn cents(c: u32) -> f64 {
    c as f64 / 100.0
}

/// The message shown when a limit stops (or prevents) an answer.
pub fn limit_message(settings: &AppSettings, s: Spend) -> String {
    let day = cents(settings.cloud.daily_limit_cents);
    let conv = cents(settings.cloud.conversation_limit_cents);
    let which = if day - s.today_usd <= conv - s.conversation_usd {
        format!("de hoje ({})", usd(day))
    } else {
        format!("desta conversa ({})", usd(conv))
    };
    format!(
        "Parei aqui: o limite de gasto com modelos de nuvem {which} foi atingido. Para continuar, \
         aumente o limite em Configurações → Nuvem ou escolha um modelo local."
    )
}

/// Builds the adapter for one request, with the dollars it may still
/// spend. Refuses when cloud models are off, the key is missing or a
/// spending limit is already reached.
pub fn adapter_for(
    state: &AppState,
    settings: &AppSettings,
    reference: &str,
    conversation_id: &str,
) -> CmdResult<Arc<CloudAdapter>> {
    if let Some(r) = unavailable_reason(settings) {
        return Err(CommandError::new("cloud_off", r));
    }
    let (provider, _) = parse_cloud_ref(reference)
        .ok_or_else(|| CommandError::invalid("Modelo de nuvem inválido."))?;
    let base = base_url(provider, settings).ok_or_else(|| {
        CommandError::new(
            "cloud_off",
            "Falta o endereço do provedor (Configurações → Nuvem).",
        )
    })?;
    let key = key(provider);
    if provider.requires_key() && key.is_none() {
        return Err(CommandError::new(
            "cloud_key",
            format!(
                "Falta a chave do {}. Adicione em Configurações → Nuvem.",
                provider.label()
            ),
        ));
    }
    let card = state.cloud.card(reference);
    let pricing = card.as_ref().and_then(|c| c.pricing);
    let s = spend(state, Some(conversation_id))?;
    let left = (cents(settings.cloud.daily_limit_cents) - s.today_usd)
        .min(cents(settings.cloud.conversation_limit_cents) - s.conversation_usd);
    if provider.priced_per_token() && pricing.is_none() {
        return Err(CommandError::new(
            "cloud_price",
            "O BURO não sabe o preço deste modelo, então não consegue aplicar o limite de gasto. \
             Atualize a lista de modelos em Configurações → Nuvem ou escolha outro.",
        ));
    }
    let paid = pricing.is_some_and(|p| !p.is_free());
    if paid && left <= 0.0 {
        return Err(CommandError::new("spend_limit", limit_message(settings, s)));
    }
    // Effort and fast mode chosen under the message box, for this model in
    // this conversation (agent steps included).
    let choice = crate::model_controls::cloud_choice(state, conversation_id, reference);
    let free_fallbacks = if reference == FREE_ROUTER {
        state
            .cloud
            .catalog(CloudProvider::OpenRouter)
            .map_or_else(Vec::new, |catalog| {
                let mut cards: Vec<_> = catalog
                    .models
                    .into_iter()
                    .filter(|m| {
                        m.id.ends_with(":free")
                            && m.pricing.is_some_and(|p| p.is_free())
                            && m.tools
                            && m.input.text
                            && m.context_length.is_some_and(|n| n >= 16_384)
                    })
                    .collect();
                cards.sort_by_key(|m| std::cmp::Reverse(m.context_length.unwrap_or(0)));
                cards.into_iter().map(|m| m.id).take(12).collect()
            })
    } else {
        Vec::new()
    };
    Ok(Arc::new(
        CloudAdapter::new(provider, base, key)
            .with_pricing(pricing)
            .with_budget(paid.then_some(left))
            .with_max_output(card.and_then(|c| c.max_output_tokens))
            .with_effort(choice.as_ref().and_then(|c| c.effort))
            .with_fast(choice.is_some_and(|c| c.fast))
            .with_free_fallbacks(free_fallbacks),
    ))
}

/// Answer tokens the spending room keeps for the answer (see
/// [`spend_window`]).
const SPEND_ANSWER_TOKENS: f64 = 4096.0;
/// The smallest window the spending room shrinks a cloud model to: below
/// it the limit stops the answer anyway, with its own message.
const MIN_SPEND_WINDOW: u32 = 8192;

/// The window a paid cloud model can use with `left_usd` still allowed by
/// the spending limits: a prompt the limit would refuse (it checks the
/// prompt at full price, cache or not) is shortened instead, so the
/// conversation goes on with its newest part (and a summary) rather than
/// stopping on every turn.
pub fn spend_window(price: &buro_runtime::Pricing, left_usd: f64, window: u32) -> u32 {
    if price.input_per_million <= 0.0 {
        return window;
    }
    let for_prompt = left_usd - SPEND_ANSWER_TOKENS * price.output_per_million / 1_000_000.0;
    let tokens = (for_prompt.max(0.0) / (price.input_per_million / 1_000_000.0)).floor();
    let tokens = if tokens >= f64::from(u32::MAX) {
        u32::MAX
    } else {
        tokens as u32
    };
    window.min(tokens.max(MIN_SPEND_WINDOW))
}

/// The window of `model` for a turn in `conversation_id`: the model's
/// ([`crate::model_presets::context_for`]: a cloud model's whole window),
/// for a paid cloud model no larger than the spending limits still cover
/// ([`spend_window`]).
pub fn turn_context(
    state: &AppState,
    settings: &AppSettings,
    model: &str,
    conversation_id: Option<&str>,
) -> u32 {
    let window = crate::model_presets::context_for(state, settings, model);
    let Some((provider, _)) = parse_cloud_ref(model) else {
        return window;
    };
    let Some(mut price) = state.cloud.card(model).and_then(|c| c.pricing) else {
        return window;
    };
    if price.is_free() {
        return window;
    }
    let fast = conversation_id
        .and_then(|c| crate::model_controls::cloud_choice(state, c, model))
        .is_some_and(|c| c.fast);
    if fast && provider == CloudProvider::Anthropic {
        price.input_per_million *= 2.0;
        price.output_per_million *= 2.0;
    }
    let Ok(s) = spend(state, conversation_id) else {
        return window;
    };
    let mut left = cents(settings.cloud.daily_limit_cents) - s.today_usd;
    if conversation_id.is_some() {
        left = left.min(cents(settings.cloud.conversation_limit_cents) - s.conversation_usd);
    }
    spend_window(&price, left, window)
}

/// Logs what a request used (the spending limits read this log).
pub fn record_usage(
    state: &AppState,
    conversation_id: &str,
    message_id: &str,
    model: &str,
    meter: &Meter,
) {
    if meter.requests == 0 {
        return;
    }
    let res = state.store().and_then(|s| {
        Ok(s.record_cloud_usage(&CloudUsage {
            conversation_id: conversation_id.to_string(),
            message_id: Some(message_id.to_string()),
            model: model.to_string(),
            prompt_tokens: meter.prompt_tokens as i64,
            completion_tokens: meter.completion_tokens as i64,
            cost_usd: meter.cost_usd,
            created_at: Utc::now(),
        })?)
    });
    if let Err(e) = res {
        tracing::error!(error = %e.message, "could not log cloud usage");
    }
    tracing::info!(
        provider = parse_cloud_ref(model).map(|(p, _)| p.id()).unwrap_or(""),
        requests = meter.requests,
        prompt_tokens = meter.prompt_tokens,
        completion_tokens = meter.completion_tokens,
        cost_usd = meter.cost_usd,
        limited = meter.limited,
        "cloud request finished"
    );
}

/// The system-prompt line telling the model where it runs.
pub fn runs_on(card: Option<&CloudModelCard>, reference: &str) -> String {
    let provider = parse_cloud_ref(reference).map_or("", |(p, _)| p.label());
    let name = card.map_or(buro_runtime::api_model(reference), |c| c.display_name());
    format!(
        "\nVocê está rodando com o modelo {name}, na nuvem ({provider}), escolhido pelo usuário com a \
         chave dele; o BURO continua rodando neste computador."
    )
}

/// A prompt this large (tokens) gets a cost notice before it is sent.
const BIG_PROMPT_TOKENS: u64 = 50_000;
/// A request estimated to cost this much (US$) gets a cost notice.
const BIG_PROMPT_USD: f64 = 0.10;
/// Higher costs (US$) that each get one more notice in a conversation.
const COST_STEPS_USD: [f64; 3] = [0.50, 2.0, 10.0];

/// What sending `prompt_tokens` to a model priced `price` should cost (the
/// prompt only: the answer is not known yet).
pub fn prompt_cost(price: &buro_runtime::Pricing, prompt_tokens: u64) -> f64 {
    price.cost(prompt_tokens, 0)
}

/// How expensive a request is: 0 = no notice, 1 = large (over
/// [`BIG_PROMPT_TOKENS`] or [`BIG_PROMPT_USD`]), one more for each of
/// [`COST_STEPS_USD`] it passes. Free models never get a notice.
pub fn cost_level(price: &buro_runtime::Pricing, prompt_tokens: u64) -> u8 {
    cost_level_of(price, prompt_tokens, prompt_cost(price, prompt_tokens))
}

/// [`cost_level`] of a request whose prompt costs `cost`.
fn cost_level_of(price: &buro_runtime::Pricing, prompt_tokens: u64, cost: f64) -> u8 {
    if price.is_free() {
        return 0;
    }
    if prompt_tokens <= BIG_PROMPT_TOKENS && cost <= BIG_PROMPT_USD {
        return 0;
    }
    1 + COST_STEPS_USD.iter().filter(|s| cost > **s).count() as u8
}

fn usd_about(cost: f64) -> String {
    if cost < 0.01 {
        "menos de US$ 0,01".to_string()
    } else {
        format!("cerca de {}", usd(cost))
    }
}

/// "Este envio deve custar cerca de US$ 0,32 (105 mil tokens de contexto)."
/// A cloud model always reads its whole window, so the way to spend less
/// is a shorter conversation (or a model on this computer).
pub fn cost_notice_text(cost: f64, prompt_tokens: u64) -> String {
    format!(
        "Este envio deve custar {} ({} mil tokens de contexto). Para gastar menos, compacte a \
         conversa (\"compacte a conversa\") ou use um modelo deste computador.",
        usd_about(cost),
        prompt_tokens.div_ceil(1000)
    )
}

/// How long Anthropic keeps a cached prompt prefix after its last use.
const CACHE_TTL: std::time::Duration = std::time::Duration::from_secs(5 * 60);

/// What the last Claude request of a conversation left in the provider's
/// cache: when, for which model, and its cached prefix (fingerprints and
/// token counts, never content; kept while the app runs).
type CacheSeen = BTreeMap<String, (std::time::Instant, String, CachePrefix)>;
static CACHE_SEEN: std::sync::Mutex<CacheSeen> = std::sync::Mutex::new(BTreeMap::new());

/// The cache prefix of a Claude request (Anthropic's Messages API) and its
/// messages as Anthropic groups them; `None` for other models.
pub fn claude_prefix(
    reference: &str,
    request: &buro_runtime::ChatRequest,
) -> Option<(CachePrefix, Vec<serde_json::Value>)> {
    parse_cloud_ref(reference)
        .is_some_and(|(p, _)| p.dialect() == Dialect::Messages)
        .then(|| buro_runtime::anthropic_cache_prefix(request))
}

/// Records what a finished turn left in the prompt cache: the prefix it
/// sent (`prefix`), when the provider reported caching it (`meter`: the
/// turn's requests). Anything else forgets the conversation's entry.
pub fn note_cache(conversation_id: &str, model: &str, prefix: Option<&CachePrefix>, meter: &Meter) {
    let cached = meter.cache.read + meter.cache.written > 0;
    if let Ok(mut seen) = CACHE_SEEN.lock() {
        match prefix.filter(|p| cached && p.tokens() > 0) {
            Some(p) => {
                seen.insert(
                    conversation_id.to_string(),
                    (std::time::Instant::now(), model.to_string(), p.clone()),
                );
            }
            None => {
                seen.remove(conversation_id);
            }
        }
    }
}

/// Prompt tokens of the request whose prefix is `next` (`messages`: its
/// messages, see [`claude_prefix`]) that the cache of this conversation
/// still serves: what the last request cached, when it was the same model,
/// less than 5 minutes ago, and the new request starts with the same
/// content (a trimmed oldest message or a changed system prompt is a miss).
fn cached_now(
    conversation_id: &str,
    model: &str,
    next: &CachePrefix,
    messages: &[serde_json::Value],
) -> u64 {
    let Ok(seen) = CACHE_SEEN.lock() else {
        return 0;
    };
    match seen.get(conversation_id) {
        Some((at, m, prev)) if m == model && at.elapsed() < CACHE_TTL => {
            prev.served_to(next, messages)
        }
        _ => 0,
    }
}

/// Cost of sending `prompt_tokens` to Claude, `prefix` of them before the
/// last cache breakpoint and `read` of those already in the prompt cache:
/// those are read at a tenth of the price, the rest of the prefix is
/// written to the cache (a quarter more), ready for the next turn, and the
/// tokens after the breakpoint (the latest turn) cost the normal price.
pub fn cached_prompt_cost(
    price: &buro_runtime::Pricing,
    prompt_tokens: u64,
    prefix: u64,
    read: u64,
) -> f64 {
    let prefix = prefix.min(prompt_tokens);
    let read = read.min(prefix);
    price.cost_cached(
        prompt_tokens,
        0,
        buro_runtime::Cache {
            read,
            written: prefix - read,
        },
    )
}

/// The cost notice of a Claude request, with the prompt cache: what this
/// send costs (`read` of its `prefix` tokens already in the cache) and,
/// when nothing is cached yet, what the next turn costs if it comes within
/// 5 minutes.
pub fn cached_notice_text(
    price: &buro_runtime::Pricing,
    prompt_tokens: u64,
    prefix: u64,
    read: u64,
) -> String {
    let k = |t: u64| t.div_ceil(1000);
    let cost = cached_prompt_cost(price, prompt_tokens, prefix, read);
    let cache = if read > 0 {
        format!(
            " {} mil deles vêm do cache da Anthropic, que cobra 10% do preço por eles.",
            k(read.min(prompt_tokens))
        )
    } else {
        format!(
            " Respondendo em até 5 minutos, a conversa já enviada vem do cache da Anthropic \
             (10% do preço): o próximo envio sai por {}.",
            usd_about(cached_prompt_cost(price, prompt_tokens, prefix, prefix))
        )
    };
    format!(
        "Este envio deve custar {} ({} mil tokens de contexto).{cache} Para gastar menos, \
         compacte a conversa (\"compacte a conversa\") ou use um modelo deste computador.",
        usd_about(cost),
        k(prompt_tokens)
    )
}

/// Highest cost level already told, per conversation (kept while the app
/// runs).
static COST_TOLD: std::sync::Mutex<BTreeMap<String, u8>> = std::sync::Mutex::new(BTreeMap::new());

/// Whether a request at `level` gets a notice in `conversation_id`: only
/// when it is higher than the last one told there (once per threshold, not
/// every turn). Records it.
pub fn should_tell_cost(conversation_id: &str, level: u8) -> bool {
    if level == 0 {
        return false;
    }
    let Ok(mut told) = COST_TOLD.lock() else {
        return false;
    };
    let last = told.get(conversation_id).copied().unwrap_or(0);
    if level <= last {
        return false;
    }
    told.insert(conversation_id.to_string(), level);
    true
}

/// The cost notice for sending `prompt_tokens` to the cloud model
/// `reference` in this conversation, when it is large and not told yet.
/// Uses the price of this request (fast mode costs twice as much).
pub fn cost_notice(
    state: &AppState,
    conversation_id: &str,
    reference: &str,
    prompt_tokens: u64,
    claude: Option<&(CachePrefix, Vec<serde_json::Value>)>,
) -> Option<String> {
    let mut price = state.cloud.card(reference)?.pricing?;
    let fast = crate::model_controls::cloud_choice(state, conversation_id, reference)
        .is_some_and(|c| c.fast);
    if fast && parse_cloud_ref(reference).is_some_and(|(p, _)| p == CloudProvider::Anthropic) {
        price.input_per_million *= 2.0;
        price.output_per_million *= 2.0;
    }
    // Claude: the prompt cache (BURO marks the stable prefix) changes the
    // cost; the level follows what this send should really cost.
    if let Some((prefix, messages)) = claude {
        let read = cached_now(conversation_id, reference, prefix, messages);
        let cost = cached_prompt_cost(&price, prompt_tokens, prefix.tokens(), read);
        let level = cost_level_of(&price, prompt_tokens, cost);
        return should_tell_cost(conversation_id, level)
            .then(|| cached_notice_text(&price, prompt_tokens, prefix.tokens(), read));
    }
    let level = cost_level(&price, prompt_tokens);
    should_tell_cost(conversation_id, level)
        .then(|| cost_notice_text(prompt_cost(&price, prompt_tokens), prompt_tokens))
}

// ------------------------------------------------------------------ commands

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ProviderStatus {
    pub id: CloudProvider,
    pub label: &'static str,
    pub has_key: bool,
    pub requires_key: bool,
    pub base_url: Option<String>,
    pub keys_url: Option<&'static str>,
    pub model_count: usize,
    pub fetched_at: Option<DateTime<Utc>>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CloudStatus {
    /// Cloud models can answer right now.
    pub available: bool,
    pub reason: Option<String>,
    pub providers: Vec<ProviderStatus>,
    pub spent_today_usd: f64,
    pub spent_conversation_usd: f64,
    pub daily_limit_usd: f64,
    pub conversation_limit_usd: f64,
}

pub fn status(
    state: &AppState,
    settings: &AppSettings,
    conversation_id: Option<&str>,
) -> CmdResult<CloudStatus> {
    let s = spend(state, conversation_id)?;
    let reason = unavailable_reason(settings);
    Ok(CloudStatus {
        available: reason.is_none(),
        reason,
        providers: CloudProvider::ALL
            .into_iter()
            .map(|p| {
                let cat = state.cloud.catalog(p);
                ProviderStatus {
                    id: p,
                    label: p.label(),
                    has_key: key(p).is_some(),
                    requires_key: p.requires_key(),
                    base_url: base_url(p, settings),
                    keys_url: p.keys_url(),
                    model_count: cat.as_ref().map_or(0, |c| c.models.len()),
                    fetched_at: cat.map(|c| c.fetched_at),
                }
            })
            .collect(),
        spent_today_usd: s.today_usd,
        spent_conversation_usd: s.conversation_usd,
        daily_limit_usd: cents(settings.cloud.daily_limit_cents),
        conversation_limit_usd: cents(settings.cloud.conversation_limit_cents),
    })
}

#[tauri::command]
pub fn cloud_status(
    state: tauri::State<'_, AppState>,
    conversation_id: Option<String>,
) -> CmdResult<CloudStatus> {
    status(&state, &state.settings()?, conversation_id.as_deref())
}

fn provider_arg(id: &str) -> CmdResult<CloudProvider> {
    CloudProvider::from_id(id).ok_or_else(|| CommandError::invalid("Provedor desconhecido."))
}

/// Saves (or, with `None`, removes) a provider's key in the OS credential
/// store. Removing a key also forgets its model list.
#[tauri::command]
pub fn set_cloud_key(
    state: tauri::State<'_, AppState>,
    provider: String,
    key: Option<String>,
) -> CmdResult<CloudStatus> {
    let p = provider_arg(&provider)?;
    store_key(&state, p, key.as_deref(), "user")?;
    status(&state, &state.settings()?, None)
}

/// Saves (or, with `None`, removes) a provider's key and audits it. Shared
/// by the manual key entry and "Conectar com OpenRouter".
pub(crate) fn store_key(
    state: &AppState,
    p: CloudProvider,
    key: Option<&str>,
    actor: &str,
) -> CmdResult<()> {
    match key.map(str::trim).filter(|k| !k.is_empty()) {
        Some(k) => {
            if k.len() > 400 || !k.chars().all(|c| c.is_ascii_graphic()) {
                return Err(CommandError::invalid("Essa chave não parece válida."));
            }
            crate::secrets::set(&key_name(p), k)?;
        }
        None => {
            crate::secrets::delete(&key_name(p))?;
            state.cloud.forget(p);
        }
    }
    let on = self::key(p).is_some();
    let _ = state.store().map(|s| {
        s.audit(
            actor,
            "cloud.key",
            Some(p.label()),
            if on { "allowed" } else { "removed" },
            None,
        )
    });
    Ok(())
}

/// Downloads a provider's model list (`/models`) and caches it. Only with
/// the internet on; sends the key, never a conversation.
#[tauri::command]
pub async fn refresh_cloud_models(
    state: tauri::State<'_, AppState>,
    provider: String,
) -> CmdResult<CloudStatus> {
    let p = provider_arg(&provider)?;
    refresh_models(&state, p).await?;
    status(&state, &state.settings()?, None)
}

/// Downloads a provider's model list and caches it (see
/// `refresh_cloud_models`).
pub(crate) async fn refresh_models(state: &AppState, p: CloudProvider) -> CmdResult<()> {
    let settings = state.settings()?;
    if settings.internet == InternetAccess::Off {
        return Err(CommandError::new(
            "internet_off",
            "Ligue a internet para buscar a lista de modelos do provedor.",
        ));
    }
    let base = base_url(p, &settings).ok_or_else(|| {
        CommandError::invalid("Informe o endereço do provedor compatível primeiro.")
    })?;
    let adapter = CloudAdapter::new(p, base.clone(), key(p));
    let models = adapter.fetch_catalog().await.map_err(|e| {
        CommandError::new(
            "cloud",
            match e {
                buro_runtime::RuntimeError::MissingKey => {
                    format!("Falta a chave do {}.", p.label())
                }
                buro_runtime::RuntimeError::KeyRejected => {
                    format!("O {} recusou a chave. Confira e salve de novo.", p.label())
                }
                other => format!("Não consegui buscar a lista de modelos: {other}"),
            },
        )
    })?;
    let count = models.len();
    state.cloud.save(
        p,
        CatalogFile {
            fetched_at: Utc::now(),
            base_url: base,
            models,
        },
    )?;
    let _ = state.store().map(|s| {
        s.audit(
            "user",
            "network.cloud.models",
            Some(p.label()),
            "allowed",
            Some(&format!("{count} modelos")),
        )
    });
    Ok(())
}

/// The usage popover of the composer: BURO's own limits (always) and what
/// the provider reports about the key (when it has an API for it).
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CloudUsageView {
    pub provider: CloudProvider,
    pub provider_label: &'static str,
    /// Spending counted by BURO against its limits.
    pub buro: Vec<UsageBar>,
    /// What the provider reports (empty when it reports nothing).
    pub provider_bars: Vec<UsageBar>,
    pub notes: Vec<String>,
}

pub async fn usage(
    state: &AppState,
    settings: &AppSettings,
    conversation_id: Option<&str>,
    model: &str,
) -> CmdResult<CloudUsageView> {
    let (provider, _) = parse_cloud_ref(model)
        .ok_or_else(|| CommandError::invalid("Escolha um modelo de nuvem."))?;
    let s = spend(state, conversation_id)?;
    let mut buro = vec![UsageBar {
        label: "Limite do BURO hoje".into(),
        used: s.today_usd,
        limit: Some(cents(settings.cloud.daily_limit_cents)),
        unit: UsageUnit::Usd,
        resets_at: Some(start_of_today() + chrono::Duration::days(1)),
    }];
    if conversation_id.is_some() {
        buro.push(UsageBar {
            label: "Limite do BURO nesta conversa".into(),
            used: s.conversation_usd,
            limit: Some(cents(settings.cloud.conversation_limit_cents)),
            unit: UsageUnit::Usd,
            resets_at: None,
        });
    }
    let mut notes = Vec::new();
    if state.cloud.card(model).is_some_and(|c| c.pricing.is_none()) {
        notes.push(format!(
            "O {} cobra pelo plano, sem preço por token: o BURO não sabe o custo de cada resposta,              então os limites do BURO não se aplicam a ele.",
            provider.label()
        ));
    }
    let mut provider_bars = Vec::new();
    if settings.internet == InternetAccess::Off {
        notes.push("Ligue a internet para ver o uso informado pelo provedor.".into());
    } else if let Some(base) = base_url(provider, settings) {
        match CloudAdapter::new(provider, base, key(provider)).fetch_usage().await {
            Ok(u) => {
                provider_bars = u.bars;
                notes.extend(u.notes);
            }
            Err(buro_runtime::RuntimeError::Unsupported(_)) => notes.push(
                "Este provedor não informa o uso por API; os números acima são os contados pelo BURO."
                    .into(),
            ),
            Err(e) => notes.push(format!(
                "Não consegui ler o uso no {}: {}",
                provider.label(),
                CommandError::from(e).message
            )),
        }
    }
    Ok(CloudUsageView {
        provider,
        provider_label: provider.label(),
        buro,
        provider_bars,
        notes,
    })
}

#[tauri::command]
pub async fn cloud_usage(
    state: tauri::State<'_, AppState>,
    conversation_id: Option<String>,
    model: String,
) -> CmdResult<CloudUsageView> {
    let settings = state.settings()?;
    usage(&state, &settings, conversation_id.as_deref(), &model).await
}

/// One model as the UI shows it.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CloudModelView {
    #[serde(flatten)]
    pub card: CloudModelCard,
    pub display_name: String,
    pub capabilities: Vec<Capability>,
    pub pinned: bool,
    /// One line for the picker ("1,6 tri · US$ 1,60 / US$ 3,20 por 1M").
    pub price_label: String,
}

pub fn price_label(card: &CloudModelCard) -> String {
    match card.pricing {
        Some(p) if p.is_free() => "grátis".into(),
        Some(p) => format!(
            "{} entrada · {} saída por 1M tokens",
            usd(p.input_per_million),
            usd(p.output_per_million)
        ),
        None if card.provider.priced_per_token() => "preço desconhecido".into(),
        None => "pelo plano do provedor".into(),
    }
}

pub fn view(card: CloudModelCard, settings: &AppSettings) -> CloudModelView {
    CloudModelView {
        display_name: card.display_name().to_string(),
        capabilities: capabilities(&card),
        pinned: settings.cloud.pinned.contains(&card.reference),
        price_label: price_label(&card),
        card,
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CloudModelsView {
    pub available: bool,
    pub reason: Option<String>,
    pub models: Vec<CloudModelView>,
}

/// The picker's cloud section (`all = false`), or every cached model of the
/// providers with a key, for Configurações → Nuvem (`all = true`).
pub fn models_view(state: &AppState, settings: &AppSettings, all: bool) -> CloudModelsView {
    let reason = unavailable_reason(settings);
    let cards = if all {
        let mut cards: Vec<_> = CloudProvider::ALL
            .into_iter()
            .filter(|p| provider_ready(*p, settings))
            .filter_map(|p| state.cloud.catalog(p))
            .flat_map(|c| c.models)
            .filter(|m| m.reference != FREE_ROUTER)
            .collect();
        if provider_ready(CloudProvider::OpenRouter, settings) {
            cards.insert(0, free_router_card());
        }
        cards
    } else {
        picker_models(state, settings)
    };
    CloudModelsView {
        available: reason.is_none(),
        reason,
        models: cards.into_iter().map(|c| view(c, settings)).collect(),
    }
}

#[tauri::command]
pub fn list_cloud_models(
    state: tauri::State<'_, AppState>,
    all: Option<bool>,
) -> CmdResult<CloudModelsView> {
    Ok(models_view(
        &state,
        &state.settings()?,
        all.unwrap_or(false),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn free_router_has_its_own_zero_price_and_agent_capability() {
        let state = CloudState::new(PathBuf::new());
        let card = state.card(FREE_ROUTER).unwrap();
        assert_eq!(
            parse_cloud_ref(&card.reference),
            Some((CloudProvider::OpenRouter, "openrouter/free"))
        );
        assert!(card.pricing.unwrap().is_free());
        assert!(capabilities(&card).contains(&Capability::Tools));
    }
    use buro_runtime::{Modalities, Pricing};

    #[test]
    fn big_prompts_get_a_cost_estimate() {
        // Claude Sonnet-like: US$ 3 per million input tokens.
        let sonnet = Pricing {
            input_per_million: 3.0,
            output_per_million: 15.0,
        };
        assert!((prompt_cost(&sonnet, 100_000) - 0.30).abs() < 1e-9);
        // Small prompts: nothing to say.
        assert_eq!(cost_level(&sonnet, 20_000), 0);
        // Over 50k tokens, or over US$ 0,10.
        assert_eq!(cost_level(&sonnet, 60_000), 1);
        let opus = Pricing {
            input_per_million: 15.0,
            output_per_million: 75.0,
        };
        assert_eq!(cost_level(&opus, 10_000), 1); // US$ 0,15
        assert_eq!(cost_level(&opus, 150_000), 3); // US$ 2,25
                                                   // Free models never get a notice.
        let free = Pricing {
            input_per_million: 0.0,
            output_per_million: 0.0,
        };
        assert_eq!(cost_level(&free, 500_000), 0);
        let t = cost_notice_text(prompt_cost(&sonnet, 110_000), 110_000);
        assert!(
            t.starts_with("Este envio deve custar cerca de US$ 0,33 (110 mil tokens de contexto)."),
            "{t}"
        );
        // A big prompt on a cheap model.
        let cheap = Pricing {
            input_per_million: 0.05,
            output_per_million: 0.1,
        };
        assert!(cost_notice_text(prompt_cost(&cheap, 60_000), 60_000).contains("menos de US$ 0,01"));
        // The window is not the way to spend less any more.
        assert!(!t.contains("diminua o contexto"));
    }

    #[test]
    fn the_spending_limit_sizes_a_paid_cloud_window() {
        // Claude Opus: US$ 5 / M input, 25 / M output.
        let opus = Pricing {
            input_per_million: 5.0,
            output_per_million: 25.0,
        };
        // US$ 0,50 left: about 80k tokens of prompt after the answer's room,
        // not the 1M window the limit would refuse on every turn.
        let w = spend_window(&opus, 0.50, 1_000_000);
        assert!((70_000..=80_000).contains(&w), "{w}");
        // A prompt of that size fits what the limit allows.
        let cost = opus.cost(u64::from(w), 4096);
        assert!(cost <= 0.50 + 1e-9, "{cost}");
        // Plenty left: the whole window.
        assert_eq!(spend_window(&opus, 100.0, 1_000_000), 1_000_000);
        // Nothing left: the floor (the limit then stops it with its message).
        assert_eq!(spend_window(&opus, 0.0, 1_000_000), MIN_SPEND_WINDOW);
        assert_eq!(spend_window(&opus, -1.0, 1_000_000), MIN_SPEND_WINDOW);
        // Never above the model's window; free models are not sized.
        assert_eq!(spend_window(&opus, 0.50, 32_768), 32_768);
        let free = Pricing {
            input_per_million: 0.0,
            output_per_million: 0.0,
        };
        assert_eq!(spend_window(&free, 0.0, 1_000_000), 1_000_000);
    }

    #[test]
    fn claude_cost_counts_the_prompt_cache() {
        // Claude Sonnet: US$ 3 / M input.
        let sonnet = Pricing {
            input_per_million: 3.0,
            output_per_million: 15.0,
        };
        // Nothing cached yet: the prefix (390k) is written to the cache (a
        // quarter more); the latest turn after it (10k) at the normal price.
        let first = cached_prompt_cost(&sonnet, 400_000, 390_000, 0);
        assert!((first - (390_000.0 * 3.75 + 10_000.0 * 3.0) / 1e6).abs() < 1e-9);
        // The whole prefix from the cache: 390k at 10% + 10k plain.
        let c = cached_prompt_cost(&sonnet, 400_000, 390_000, 390_000);
        assert!((c - (390_000.0 * 0.3 + 10_000.0 * 3.0) / 1e6).abs() < 1e-9);
        assert!(c < 0.2);
        let t = cached_notice_text(&sonnet, 400_000, 390_000, 390_000);
        assert!(
            t.starts_with("Este envio deve custar cerca de US$ 0,15 (400 mil tokens"),
            "{t}"
        );
        assert!(t.contains("390 mil deles vêm do cache da Anthropic"), "{t}");
        let t = cached_notice_text(&sonnet, 400_000, 390_000, 0);
        assert!(t.contains("cerca de US$ 1,49"), "{t}");
        assert!(
            t.contains("o próximo envio sai por cerca de US$ 0,15"),
            "{t}"
        );
        // The level follows the cached cost.
        assert_eq!(cost_level_of(&sonnet, 400_000, c), 1);
        assert_eq!(cost_level_of(&sonnet, 400_000, first), 2);
    }

    fn claude_request(turns: &[(buro_runtime::ChatRole, &str)]) -> buro_runtime::ChatRequest {
        buro_runtime::ChatRequest {
            model: "cloud:anthropic/claude-opus-5-5".into(),
            messages: turns
                .iter()
                .map(|(role, c)| buro_runtime::ChatMessage {
                    role: *role,
                    content: (*c).to_string(),
                })
                .collect(),
            temperature: None,
            num_ctx: None,
            think: None,
            images: Vec::new(),
            num_gpu: None,
            effort: None,
            sampling: Default::default(),
        }
    }

    #[test]
    fn the_cache_counts_only_when_the_prompt_starts_the_same() {
        use buro_runtime::ChatRole::{Assistant as A, System as S, User as U};
        let opus = "cloud:anthropic/claude-opus-5-5";
        let long = "palavra ".repeat(4000);
        let turn1 = claude_request(&[(S, "Regras."), (U, &long), (A, "R1"), (U, "P2")]);
        let p1 = claude_prefix(opus, &turn1).unwrap();
        let cached = Meter {
            requests: 1,
            cache: buro_runtime::Cache {
                read: 0,
                written: 8000,
            },
            ..Default::default()
        };
        note_cache("conv-cache", opus, Some(&p1.0), &cached);
        // The next turn continues the same conversation: served.
        let turn2 = claude_request(&[
            (S, "Regras."),
            (U, &long),
            (A, "R1"),
            (U, "P2"),
            (A, "R2"),
            (U, "P3"),
        ]);
        let p2 = claude_prefix(opus, &turn2).unwrap();
        assert_eq!(cached_now("conv-cache", opus, &p2.0, &p2.1), p1.0.tokens());
        // The oldest message trimmed: only the system prompt is served.
        let trimmed = claude_request(&[(S, "Regras."), (A, "R1"), (U, "P2"), (A, "R2"), (U, "P3")]);
        let p3 = claude_prefix(opus, &trimmed).unwrap();
        assert_eq!(
            cached_now("conv-cache", opus, &p3.0, &p3.1),
            p1.0.system_tokens
        );
        // Another model, another conversation: nothing.
        assert_eq!(
            cached_now(
                "conv-cache",
                "cloud:anthropic/claude-sonnet-5-5",
                &p2.0,
                &p2.1
            ),
            0
        );
        assert_eq!(cached_now("conv-other", opus, &p2.0, &p2.1), 0);
        // Not a Claude request: no prefix.
        assert!(claude_prefix("cloud:openai/gpt-6-luna", &turn1).is_none());
        // A turn that cached nothing forgets the entry.
        note_cache("conv-cache", opus, Some(&p2.0), &Meter::default());
        assert_eq!(cached_now("conv-cache", opus, &p2.0, &p2.1), 0);
    }

    #[test]
    fn the_cost_notice_comes_once_per_threshold() {
        let conv = "conv-cost-once";
        assert!(!should_tell_cost(conv, 0));
        assert!(should_tell_cost(conv, 1));
        // The next turns at the same level: no notice.
        assert!(!should_tell_cost(conv, 1));
        assert!(!should_tell_cost(conv, 1));
        // A higher cost crosses a new threshold: told once more.
        assert!(should_tell_cost(conv, 3));
        assert!(!should_tell_cost(conv, 2));
        assert!(!should_tell_cost(conv, 3));
        // Another conversation is told on its own.
        assert!(should_tell_cost("conv-cost-other", 1));
    }

    fn card(reference: &str, image: bool) -> CloudModelCard {
        let (provider, id) = parse_cloud_ref(reference).unwrap();
        CloudModelCard {
            reference: reference.into(),
            provider,
            id: id.into(),
            name: id.into(),
            description: None,
            context_length: Some(262_144),
            max_output_tokens: None,
            pricing: Some(Pricing {
                input_per_million: 0.65,
                output_per_million: 3.41,
            }),
            input: Modalities {
                text: true,
                image,
                ..Default::default()
            },
            tools: true,
            reasoning: true,
            parameters_b: Some(1042.0),
            active_parameters_b: None,
            open_weights: Some(true),
            curated: None,
            effort: None,
            fast_mode: false,
        }
    }

    #[test]
    fn cached_custom_catalog_enables_tools_for_existing_models() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(dir.path()).unwrap();
        let mut old_custom = card("cloud:custom/nvidia/nemotron-3-ultra-550b-a55b", false);
        old_custom.tools = false;
        let mut old_openrouter = card("cloud:openrouter/test/model", false);
        old_openrouter.tools = false;
        for (provider, model) in [
            (CloudProvider::Custom, old_custom),
            (CloudProvider::OpenRouter, old_openrouter),
        ] {
            let file = CatalogFile {
                fetched_at: Utc::now(),
                base_url: "https://example.invalid/v1".into(),
                models: vec![model],
            };
            std::fs::write(
                dir.path().join(format!("{}.json", provider.id())),
                serde_json::to_vec(&file).unwrap(),
            )
            .unwrap();
        }

        let state = CloudState::new(dir.path().to_path_buf());
        assert!(
            state
                .card("cloud:custom/nvidia/nemotron-3-ultra-550b-a55b")
                .unwrap()
                .tools
        );
        assert!(!state.card("cloud:openrouter/test/model").unwrap().tools);
    }

    #[test]
    fn off_by_default_and_needs_internet() {
        let mut s = AppSettings::default();
        assert!(unavailable_reason(&s).unwrap().contains("desligados"));
        s.cloud.enabled = true;
        assert!(unavailable_reason(&s).unwrap().contains("internet"));
    }

    #[test]
    fn capabilities_follow_the_card() {
        let caps = capabilities(&card("cloud:openrouter/moonshotai/kimi-k2.6", true));
        assert!(caps.contains(&Capability::Vision));
        assert!(caps.contains(&Capability::Tools));
        assert!(caps.contains(&Capability::Reasoning));
        let caps = capabilities(&card("cloud:openrouter/z-ai/glm-5.3", false));
        assert!(!caps.contains(&Capability::Vision));
    }

    #[test]
    fn wanted_only_in_manual_or_explicit() {
        let mut s = AppSettings {
            chat_model: Some("cloud:openrouter/z-ai/glm-5.3".into()),
            ..Default::default()
        };
        assert_eq!(wanted(&s, None), None, "auto mode ignores the saved model");
        s.auto_mode = false;
        assert_eq!(
            wanted(&s, None).as_deref(),
            Some("cloud:openrouter/z-ai/glm-5.3")
        );
        assert_eq!(wanted(&s, Some("llamacpp:qwen3/q4")), None);
    }

    #[test]
    fn limit_message_names_the_limit_hit() {
        let s = AppSettings::default();
        let m = limit_message(
            &s,
            Spend {
                today_usd: 1.0,
                conversation_usd: 0.1,
            },
        );
        assert!(m.contains("de hoje (US$ 1,00)"), "{m}");
        let m = limit_message(
            &s,
            Spend {
                today_usd: 0.2,
                conversation_usd: 0.5,
            },
        );
        assert!(m.contains("desta conversa (US$ 0,50)"), "{m}");
    }

    #[test]
    fn prices_for_the_picker() {
        let c = card("cloud:openrouter/moonshotai/kimi-k2.6", true);
        assert_eq!(
            price_label(&c),
            "US$ 0,65 entrada · US$ 3,41 saída por 1M tokens"
        );
        let mut unknown = c.clone();
        unknown.pricing = None;
        assert_eq!(price_label(&unknown), "preço desconhecido");
        let mut plan = card("cloud:ollama/kimi-k2.6", true);
        plan.pricing = None;
        assert_eq!(price_label(&plan), "pelo plano do provedor");
    }
}
