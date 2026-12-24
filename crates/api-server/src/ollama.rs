//! Ollama's `/api/chat` and `/api/generate` on top of the OpenAI-style API
//! llama-server speaks: requests are translated before they go out, and
//! answers (streamed or whole) are translated back.

use serde_json::{json, Map, Value};
use std::time::{Duration, Instant};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    /// `/api/chat`: the answer goes in `message`.
    Chat,
    /// `/api/generate`: the answer goes in `response`.
    Generate,
}

/// Which llama-server endpoint an Ollama request goes to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Target {
    /// `/v1/chat/completions`: the model's chat template is applied.
    Chat,
    /// `/v1/completions`: `raw` prompts, already formatted by the client.
    Completions,
    /// `/infill`: `prompt` + `suffix` (editors' fill-in-the-middle).
    Infill,
}

impl Target {
    pub fn path(self) -> &'static str {
        match self {
            Target::Chat => "/v1/chat/completions",
            Target::Completions => "/v1/completions",
            Target::Infill => "/infill",
        }
    }
}

/// An Ollama request turned into a llama-server request.
#[derive(Debug, Clone, PartialEq)]
pub struct Translated {
    pub model: String,
    pub stream: bool,
    pub body: Value,
    pub target: Target,
    /// No prompt and no messages: Ollama only loads (or unloads) the model.
    pub load_only: bool,
    /// `keep_alive: 0`: the client wants the model out of memory.
    pub unload: bool,
    /// `keep_alive` as sent (see [`KeepAlive`]).
    pub keep_alive: KeepAlive,
    /// `options.num_ctx`: the context the client wants the model loaded with.
    pub num_ctx: Option<u32>,
}

/// Ollama's `keep_alive`: how long the model stays loaded after the answer.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum KeepAlive {
    /// Not sent (or not understood): BURO's own rule ("Liberar a placa").
    Default,
    /// Zero: out of memory right after the answer.
    Unload,
    /// A duration (`"5m"`, `"1h30m"`, `300`): kept loaded.
    For(Duration),
    /// Negative: kept loaded.
    Forever,
}

impl KeepAlive {
    /// Numbers are seconds; texts are Go durations (`"10m"`, `"1h30m"`,
    /// `"45s"`, `"-1"`) or plain seconds.
    pub fn parse(v: Option<&Value>) -> Self {
        let secs = match v {
            Some(Value::Number(n)) => n.as_f64(),
            Some(Value::String(s)) => go_duration_secs(s.trim()),
            _ => None,
        };
        match secs {
            None => KeepAlive::Default,
            Some(0.0) => KeepAlive::Unload,
            Some(s) if s < 0.0 => KeepAlive::Forever,
            Some(s) => KeepAlive::For(Duration::from_secs_f64(s.min(1e12))),
        }
    }
}

/// `"1h30m"`, `"5m"`, `"0.5s"`, `"-1"`, `"300"`: seconds (`None` if not one).
fn go_duration_secs(s: &str) -> Option<f64> {
    if s.is_empty() {
        return None;
    }
    if let Ok(n) = s.parse::<f64>() {
        return n.is_finite().then_some(n);
    }
    let (sign, mut rest) = match s.strip_prefix('-') {
        Some(r) => (-1.0, r),
        None => (1.0, s.strip_prefix('+').unwrap_or(s)),
    };
    let mut total = 0.0;
    while !rest.is_empty() {
        let num_end = rest
            .find(|c: char| !(c.is_ascii_digit() || c == '.'))
            .unwrap_or(rest.len());
        let n: f64 = rest.get(..num_end)?.parse().ok()?;
        rest = rest.get(num_end..)?;
        let unit_end = rest
            .find(|c: char| c.is_ascii_digit() || c == '.')
            .unwrap_or(rest.len());
        let scale = match rest.get(..unit_end)? {
            "h" => 3600.0,
            "m" => 60.0,
            "s" => 1.0,
            "ms" => 1e-3,
            "us" | "µs" => 1e-6,
            "ns" => 1e-9,
            _ => return None,
        };
        total += n * scale;
        rest = rest.get(unit_end..)?;
    }
    Some(sign * total)
}

/// `options.num_ctx` (or a top-level `num_ctx`) when it is a positive
/// whole number.
pub fn num_ctx(req: &Value) -> Option<u32> {
    req.pointer("/options/num_ctx")
        .or_else(|| req.get("num_ctx"))
        .and_then(Value::as_u64)
        .filter(|n| *n > 0)
        .map(|n| u32::try_from(n).unwrap_or(u32::MAX))
}

fn str_field<'a>(v: &'a Value, key: &str) -> Option<&'a str> {
    v.get(key).and_then(Value::as_str)
}

/// Text plus base64 images in OpenAI's content-parts form.
fn content(text: &str, images: Option<&Value>) -> Value {
    let images: Vec<&str> = images
        .and_then(Value::as_array)
        .map(|a| a.iter().filter_map(Value::as_str).collect())
        .unwrap_or_default();
    if images.is_empty() {
        return json!(text);
    }
    let mut parts = vec![json!({ "type": "text", "text": text })];
    for b64 in images {
        let url = if b64.starts_with("data:") {
            b64.to_string()
        } else {
            format!("data:{};base64,{b64}", mime_of(b64))
        };
        parts.push(json!({ "type": "image_url", "image_url": { "url": url } }));
    }
    Value::Array(parts)
}

/// Image type from the first bytes of its base64 text.
fn mime_of(b64: &str) -> &'static str {
    match b64.get(..4) {
        Some("/9j/") => "image/jpeg",
        Some("R0lG") => "image/gif",
        Some("UklG") => "image/webp",
        _ => "image/png",
    }
}

/// `options`, `format` and `think` of an Ollama request, as OpenAI fields.
fn apply_options(req: &Value, body: &mut Map<String, Value>) -> Result<(), String> {
    if let Some(opts) = req.get("options").and_then(Value::as_object) {
        for (from, to) in [
            ("temperature", "temperature"),
            ("top_p", "top_p"),
            ("top_k", "top_k"),
            ("min_p", "min_p"),
            ("seed", "seed"),
            ("stop", "stop"),
            ("num_predict", "max_tokens"),
            ("repeat_penalty", "repeat_penalty"),
            ("presence_penalty", "presence_penalty"),
            ("frequency_penalty", "frequency_penalty"),
        ] {
            if let Some(v) = opts.get(from) {
                // Ollama's -1 / -2 mean "no limit".
                if to == "max_tokens" && v.as_i64().is_some_and(|n| n < 0) {
                    continue;
                }
                body.insert(to.into(), v.clone());
            }
        }
    }
    match req.get("format") {
        Some(Value::String(s)) if s == "json" => {
            body.insert("response_format".into(), json!({ "type": "json_object" }));
        }
        Some(schema @ Value::Object(_)) => {
            body.insert(
                "response_format".into(),
                json!({ "type": "json_schema", "json_schema": { "name": "resposta", "schema": schema } }),
            );
        }
        _ => {}
    }
    match req.get("think") {
        None | Some(Value::Null) => {}
        Some(Value::Bool(think)) => {
            body.insert(
                "chat_template_kwargs".into(),
                json!({ "enable_thinking": think }),
            );
        }
        Some(level) => {
            let level = level.as_str().and_then(effort).ok_or(
                "\"think\" deve ser true, false, \"low\", \"medium\", \"high\" ou \"max\"",
            )?;
            body.insert("chat_template_kwargs".into(), thinking_kwargs(level));
        }
    }
    Ok(())
}

/// A level of effort as the chat templates name it. They know three (the
/// ones above `high` are other vendors'). `None`: not a level.
pub(crate) fn effort(level: &str) -> Option<&'static str> {
    match level {
        "low" => Some("low"),
        "medium" => Some("medium"),
        "high" | "xhigh" | "max" => Some("high"),
        _ => None,
    }
}

/// Thinking on, at a level: templates read one switch or the other
/// (`enable_thinking` in Qwen3's, `reasoning_effort` in gpt-oss's).
pub(crate) fn thinking_kwargs(effort: &str) -> Value {
    json!({ "enable_thinking": true, "reasoning_effort": effort })
}

pub(crate) fn model_of(req: &Value) -> Result<String, String> {
    str_field(req, "model")
        .or_else(|| str_field(req, "name"))
        .filter(|m| !m.trim().is_empty())
        .map(str::to_string)
        .ok_or_else(|| "o campo \"model\" é obrigatório".to_string())
}

/// The tool calls of a conversation and the ids they go to the engine
/// with. Ollama's `id` is optional: chat templates that tie a result to its
/// call need one that no other call of the conversation has.
#[derive(Default)]
struct CallIds {
    calls: Vec<Call>,
}

struct Call {
    /// The client's id, if it sent one.
    given: Option<String>,
    /// The id sent to the engine.
    id: String,
    name: String,
    answered: bool,
}

impl CallIds {
    /// An assistant's calls, from Ollama's form (arguments as an object) to
    /// OpenAI's (a string).
    fn asked(&mut self, calls: &Value) -> Value {
        let list = calls.as_array().map(Vec::as_slice).unwrap_or_default();
        let given: Vec<Option<&str>> = list
            .iter()
            .map(|c| str_field(c, "id").filter(|id| !id.is_empty()))
            .collect();
        let calls = list.iter().zip(&given).map(|(c, given_id)| {
            let f = c.get("function").cloned().unwrap_or_default();
            let args = match f.get("arguments") {
                Some(Value::String(s)) => s.clone(),
                Some(v) => v.to_string(),
                None => "{}".into(),
            };
            let taken = |id: &str| self.calls.iter().any(|c| c.id == id);
            let id = match given_id {
                Some(id) if !taken(id) => (*id).to_string(),
                _ => (self.calls.len()..)
                    .map(|n| format!("call_{n}"))
                    .find(|id| !taken(id) && !given.contains(&Some(id.as_str())))
                    .unwrap_or_default(),
            };
            let name = str_field(&f, "name").unwrap_or("");
            self.calls.push(Call {
                given: given_id.map(str::to_string),
                id: id.clone(),
                name: name.to_string(),
                answered: false,
            });
            json!({ "id": id, "type": "function", "function": { "name": name, "arguments": args } })
        });
        calls.collect()
    }

    /// The call a `tool` message answers: by its id, else by the tool's
    /// name, else the first one still without an answer.
    fn answered(&mut self, id: Option<&str>, name: Option<&str>) -> Option<&Call> {
        let by_id = self
            .calls
            .iter()
            .rposition(|c| id.is_some() && c.given.as_deref() == id);
        let open = |name: Option<&str>| {
            self.calls
                .iter()
                .position(|c| !c.answered && name.is_none_or(|n| n == c.name))
        };
        let found = by_id
            .or_else(|| name.and_then(|n| open(Some(n))))
            .or_else(|| open(None))?;
        let call = self.calls.get_mut(found)?;
        call.answered = true;
        Some(call)
    }
}

pub fn chat_request(req: &Value) -> Result<Translated, String> {
    let model = model_of(req)?;
    let messages = req
        .get("messages")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let mut ids = CallIds::default();
    let messages: Vec<Value> = messages
        .iter()
        .map(|m| {
            let role = str_field(m, "role").unwrap_or("user");
            let mut out = json!({
                "role": role,
                "content": content(str_field(m, "content").unwrap_or(""), m.get("images")),
            });
            if let Some(calls) = m.get("tool_calls") {
                out["tool_calls"] = ids.asked(calls);
            }
            if role == "tool" {
                let given = str_field(m, "tool_call_id").filter(|id| !id.is_empty());
                let name = str_field(m, "tool_name").or_else(|| str_field(m, "name"));
                let call = ids.answered(given, name);
                if let Some(id) = call.map(|c| c.id.as_str()).or(given) {
                    out["tool_call_id"] = json!(id);
                }
                if let Some(name) = name.or(call.map(|c| c.name.as_str())) {
                    out["name"] = json!(name);
                }
            }
            out
        })
        .collect();
    let stream = req.get("stream").and_then(Value::as_bool).unwrap_or(true);
    let mut body = Map::new();
    body.insert("model".into(), json!(model));
    body.insert("messages".into(), Value::Array(messages));
    body.insert("stream".into(), json!(stream));
    if stream {
        body.insert("stream_options".into(), json!({ "include_usage": true }));
    }
    if let Some(tools) = req.get("tools").filter(|t| t.is_array()) {
        body.insert("tools".into(), tools.clone());
    }
    apply_options(req, &mut body)?;
    let keep_alive = KeepAlive::parse(req.get("keep_alive"));
    Ok(Translated {
        load_only: body["messages"].as_array().is_some_and(Vec::is_empty),
        unload: keep_alive == KeepAlive::Unload,
        keep_alive,
        num_ctx: num_ctx(req),
        target: Target::Chat,
        model,
        stream,
        body: Value::Object(body),
    })
}

/// Same order as Ollama: `raw` sends the prompt as it is (the suffix is
/// then ignored, the prompt already carries the FIM tokens); otherwise a
/// `suffix` asks for an insertion; otherwise it is one chat turn.
pub fn generate_request(req: &Value) -> Result<Translated, String> {
    let model = model_of(req)?;
    let prompt = str_field(req, "prompt").unwrap_or("");
    let raw = req.get("raw").and_then(Value::as_bool).unwrap_or(false);
    let suffix = str_field(req, "suffix").filter(|s| !s.is_empty());
    let target = match (raw, suffix) {
        (true, _) => Target::Completions,
        (false, Some(_)) => Target::Infill,
        (false, None) => Target::Chat,
    };
    let stream = req.get("stream").and_then(Value::as_bool).unwrap_or(true);
    let mut body = Map::new();
    body.insert("model".into(), json!(model));
    match target {
        Target::Chat => {
            let mut messages = Vec::new();
            if let Some(system) = str_field(req, "system").filter(|s| !s.is_empty()) {
                messages.push(json!({ "role": "system", "content": system }));
            }
            messages.push(json!({ "role": "user", "content": content(prompt, req.get("images")) }));
            body.insert("messages".into(), Value::Array(messages));
        }
        Target::Completions => {
            body.insert("prompt".into(), json!(prompt));
        }
        Target::Infill => {
            body.insert("input_prefix".into(), json!(prompt));
            body.insert("input_suffix".into(), json!(suffix.unwrap_or("")));
        }
    }
    body.insert("stream".into(), json!(stream));
    if stream && target != Target::Infill {
        body.insert("stream_options".into(), json!({ "include_usage": true }));
    }
    apply_options(req, &mut body)?;
    if target != Target::Chat {
        // Without a chat template there is no thinking to turn on or off.
        body.remove("chat_template_kwargs");
    }
    let keep_alive = KeepAlive::parse(req.get("keep_alive"));
    Ok(Translated {
        load_only: prompt.trim().is_empty() && req.get("images").is_none() && suffix.is_none(),
        unload: keep_alive == KeepAlive::Unload,
        keep_alive,
        num_ctx: num_ctx(req),
        target,
        model,
        stream,
        body: Value::Object(body),
    })
}

fn now() -> String {
    chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Micros, true)
}

#[derive(Default)]
struct PartialCall {
    id: String,
    name: String,
    arguments: String,
}

/// Builds Ollama's answer lines from OpenAI's streamed chunks.
pub struct StreamTranslator {
    kind: Kind,
    model: String,
    started: Instant,
    /// Tool calls arrive in pieces; Ollama sends them whole.
    calls: Vec<PartialCall>,
    done_reason: String,
    prompt_tokens: u64,
    completion_tokens: u64,
    /// llama-server's `timings`, for the durations Ollama clients divide by.
    prompt_ms: Option<f64>,
    predicted_ms: Option<f64>,
    load: Duration,
}

impl StreamTranslator {
    pub fn new(kind: Kind, model: impl Into<String>) -> Self {
        Self {
            kind,
            model: model.into(),
            started: Instant::now(),
            calls: Vec::new(),
            done_reason: "stop".into(),
            prompt_tokens: 0,
            completion_tokens: 0,
            prompt_ms: None,
            predicted_ms: None,
            load: Duration::ZERO,
        }
    }

    /// When the request arrived and how long loading the model took, so
    /// `total_duration` and `load_duration` cover the whole request.
    pub fn timed(mut self, started: Instant, load: Duration) -> Self {
        self.started = started;
        self.load = load;
        self
    }

    fn line(&self, text: &str, thinking: &str) -> Value {
        let mut v = json!({ "model": self.model, "created_at": now(), "done": false });
        match self.kind {
            Kind::Chat => {
                let mut m = json!({ "role": "assistant", "content": text });
                if !thinking.is_empty() {
                    m["thinking"] = json!(thinking);
                }
                v["message"] = m;
            }
            Kind::Generate => {
                v["response"] = json!(text);
                if !thinking.is_empty() {
                    v["thinking"] = json!(thinking);
                }
            }
        }
        v
    }

    /// Lines to send for one llama-server chunk (often one, sometimes
    /// none): OpenAI chat or completion chunks, or `/infill`'s own form.
    pub fn chunk(&mut self, chunk: &Value) -> Vec<Value> {
        if let Some(u) = chunk.get("usage").filter(|u| u.is_object()) {
            self.prompt_tokens = u.get("prompt_tokens").and_then(Value::as_u64).unwrap_or(0);
            self.completion_tokens = u
                .get("completion_tokens")
                .and_then(Value::as_u64)
                .unwrap_or(0);
        }
        if let Some(n) = chunk.get("tokens_evaluated").and_then(Value::as_u64) {
            self.prompt_tokens = n;
        }
        if let Some(n) = chunk.get("tokens_predicted").and_then(Value::as_u64) {
            self.completion_tokens = n;
        }
        if let Some(t) = chunk.get("timings").filter(|t| t.is_object()) {
            let ms = |key: &str| t.get(key).and_then(Value::as_f64);
            self.prompt_ms = ms("prompt_ms").or(self.prompt_ms);
            self.predicted_ms = ms("predicted_ms").or(self.predicted_ms);
            let n = |key: &str| t.get(key).and_then(Value::as_u64).unwrap_or(0);
            if self.prompt_tokens == 0 {
                self.prompt_tokens = n("prompt_n");
            }
            if self.completion_tokens == 0 {
                self.completion_tokens = n("predicted_n");
            }
        }
        let mut out = Vec::new();
        // `/infill`: `{"content": …, "stop": …}`, with no `choices`.
        if chunk.get("choices").is_none() {
            if let Some(text) = str_field(chunk, "content").filter(|t| !t.is_empty()) {
                out.push(self.line(text, ""));
            }
            if chunk.get("stop").and_then(Value::as_bool) == Some(true) {
                self.done_reason = match str_field(chunk, "stop_type") {
                    Some("limit") => "length".into(),
                    _ => "stop".into(),
                };
            }
            return out;
        }
        let choices = chunk
            .get("choices")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();
        for c in &choices {
            let delta = c.get("delta").cloned().unwrap_or_default();
            // `/v1/completions` puts the text in `choices[i].text`.
            let text = str_field(&delta, "content")
                .or_else(|| str_field(c, "text"))
                .unwrap_or("");
            let thinking = str_field(&delta, "reasoning_content")
                .or_else(|| str_field(&delta, "reasoning"))
                .unwrap_or("");
            if !text.is_empty() || !thinking.is_empty() {
                out.push(self.line(text, thinking));
            }
            for tc in delta
                .get("tool_calls")
                .and_then(Value::as_array)
                .cloned()
                .unwrap_or_default()
            {
                let i = tc.get("index").and_then(Value::as_u64).unwrap_or(0) as usize;
                while self.calls.len() <= i {
                    self.calls.push(PartialCall::default());
                }
                if let Some(id) = str_field(&tc, "id").filter(|id| !id.is_empty()) {
                    self.calls[i].id = id.to_string();
                }
                if let Some(f) = tc.get("function") {
                    if let Some(n) = str_field(f, "name") {
                        self.calls[i].name.push_str(n);
                    }
                    if let Some(a) = str_field(f, "arguments") {
                        self.calls[i].arguments.push_str(a);
                    }
                }
            }
            if let Some(r) = str_field(c, "finish_reason") {
                self.done_reason = match r {
                    "length" => "length".into(),
                    _ => "stop".into(),
                };
            }
        }
        out
    }

    /// The tool calls (Ollama sends them whole, near the end) and the last
    /// line. `Err` when a call's arguments are not a JSON object: sent as
    /// `{}` they would run a tool the model did not ask for.
    pub fn finish(&mut self) -> Result<Vec<Value>, String> {
        let mut out = Vec::new();
        if !self.calls.is_empty() && self.kind == Kind::Chat {
            let mut calls = Vec::new();
            for (i, c) in self.calls.iter().enumerate() {
                let cut = self.done_reason == "length";
                match call_arguments(&c.arguments) {
                    // Cut before its first argument, it reads as a call
                    // without any.
                    Some(_) if cut && c.arguments.trim().is_empty() => {}
                    Some(a) => {
                        let id = if c.id.is_empty() {
                            crate::unique_id("call")
                        } else {
                            c.id.clone()
                        };
                        calls.push(json!({ "id": id,
                            "function": { "index": i, "name": c.name, "arguments": a } }));
                    }
                    // Cut by the token limit, and `done_reason` says so.
                    None if cut => {}
                    None => return Err(bad_arguments(&c.name)),
                }
            }
            if !calls.is_empty() {
                let mut l = self.line("", "");
                l["message"]["tool_calls"] = Value::Array(calls);
                out.push(l);
            }
        }
        out.push(self.last());
        Ok(out)
    }

    /// The only line of a request that just loads or unloads the model.
    pub fn nothing_said(&self, done_reason: &str) -> Value {
        let mut last = self.last();
        last["done_reason"] = json!(done_reason);
        last
    }

    /// The last line (`done: true`) with the counters Ollama clients show.
    fn last(&self) -> Value {
        let mut last = self.line("", "");
        last["done"] = json!(true);
        last["done_reason"] = json!(self.done_reason);
        let nanos = self.started.elapsed().as_nanos() as u64;
        last["total_duration"] = json!(nanos);
        last["load_duration"] = json!(self.load.as_nanos() as u64);
        last["eval_count"] = json!(self.completion_tokens);
        last["prompt_eval_count"] = json!(self.prompt_tokens);
        let nanos_of = |ms: f64| (ms * 1e6).max(0.0) as u64;
        if let Some(ms) = self.prompt_ms {
            last["prompt_eval_duration"] = json!(nanos_of(ms));
        }
        if let Some(ms) = self.predicted_ms {
            last["eval_duration"] = json!(nanos_of(ms));
        }
        if self.kind == Kind::Generate {
            last["context"] = json!([]);
        }
        last
    }
}

/// A call's `arguments` (a JSON text) as an object. `None` when it is not
/// one; an empty text means no arguments.
pub(crate) fn call_arguments(text: &str) -> Option<Value> {
    if text.trim().is_empty() {
        return Some(json!({}));
    }
    match serde_json::from_str::<Value>(text) {
        Ok(v @ Value::Object(_)) => Some(v),
        Ok(Value::Null) => Some(json!({})),
        _ => None,
    }
}

/// What the client reads when a call cannot be delivered.
pub(crate) fn bad_arguments(name: &str) -> String {
    format!(
        "o modelo chamou a ferramenta \"{name}\" com argumentos que não são um JSON válido; tente de novo"
    )
}

/// A whole (non-streamed) llama-server answer as one Ollama answer.
pub fn whole_response(kind: Kind, model: &str, resp: &Value) -> Result<Value, String> {
    whole_with(StreamTranslator::new(kind, model), resp)
}

/// [`whole_response`] with a translator that already knows the timings.
pub fn whole_with(mut t: StreamTranslator, resp: &Value) -> Result<Value, String> {
    let kind = t.kind;
    if resp.get("choices").is_none() {
        // `/infill` answers in its streamed form, all at once.
        let text = str_field(resp, "content").unwrap_or("").to_string();
        t.chunk(resp);
        let mut last = t.last();
        last["response"] = json!(text);
        return Ok(last);
    }
    let choice = resp.pointer("/choices/0").cloned().unwrap_or_default();
    let msg = choice.get("message").cloned().unwrap_or_default();
    // Same shape as one streamed delta with everything in it.
    let mut delta = json!({
        "content": str_field(&msg, "content")
            .or_else(|| str_field(&choice, "text"))
            .unwrap_or(""),
        "reasoning_content": str_field(&msg, "reasoning_content").unwrap_or(""),
    });
    if let Some(calls) = msg.get("tool_calls").and_then(Value::as_array) {
        let indexed: Vec<Value> = calls
            .iter()
            .enumerate()
            .map(|(i, c)| {
                let mut c = c.clone();
                c["index"] = json!(i);
                c
            })
            .collect();
        delta["tool_calls"] = Value::Array(indexed);
    }
    let chunk = json!({
        "choices": [{ "delta": delta, "finish_reason": choice.get("finish_reason").cloned().unwrap_or(json!("stop")) }],
        "usage": resp.get("usage").cloned().unwrap_or_default(),
        "timings": resp.get("timings").cloned().unwrap_or_default(),
    });
    let lines = t.chunk(&chunk);
    let text: String = lines
        .iter()
        .filter_map(|l| match kind {
            Kind::Chat => l.pointer("/message/content").and_then(Value::as_str),
            Kind::Generate => l.get("response").and_then(Value::as_str),
        })
        .collect();
    let thinking = str_field(&msg, "reasoning_content").unwrap_or("");
    let mut fin = t.finish()?;
    let mut last = fin.pop().unwrap_or_default();
    match kind {
        Kind::Chat => {
            last["message"]["content"] = json!(text);
            if !thinking.is_empty() {
                last["message"]["thinking"] = json!(thinking);
            }
            if let Some(calls) = fin.first().and_then(|l| l.pointer("/message/tool_calls")) {
                last["message"]["tool_calls"] = calls.clone();
            }
        }
        Kind::Generate => {
            last["response"] = json!(text);
            if !thinking.is_empty() {
                last["thinking"] = json!(thinking);
            }
        }
    }
    Ok(last)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn chat_request_maps_options_images_and_format() {
        let t = chat_request(&json!({
            "model": "gemma3-12b",
            "messages": [
                { "role": "system", "content": "seja breve" },
                { "role": "user", "content": "o que é isto?", "images": ["/9j/AAAA"] }
            ],
            "options": { "temperature": 0.2, "num_predict": 64, "num_ctx": 8192 },
            "format": "json",
        }))
        .unwrap();
        assert_eq!(t.model, "gemma3-12b");
        assert!(t.stream, "Ollama streams unless told not to");
        let b = &t.body;
        assert_eq!(b["temperature"], 0.2);
        assert_eq!(b["max_tokens"], 64);
        assert!(b.get("num_ctx").is_none());
        assert_eq!(b["response_format"]["type"], "json_object");
        assert_eq!(
            b["messages"][1]["content"][1]["image_url"]["url"],
            "data:image/jpeg;base64,/9j/AAAA"
        );
        assert_eq!(b["stream_options"]["include_usage"], true);
    }

    #[test]
    fn unlimited_num_predict_is_not_sent() {
        let t = chat_request(&json!({
            "model": "m", "messages": [], "stream": false, "options": { "num_predict": -1 }
        }))
        .unwrap();
        assert!(t.body.get("max_tokens").is_none());
        assert!(!t.stream);
    }

    #[test]
    fn generate_with_no_prompt_only_loads() {
        let t = generate_request(&json!({ "model": "m" })).unwrap();
        assert!(t.load_only);
        let t = generate_request(&json!({ "model": "m", "prompt": "oi", "system": "s" })).unwrap();
        assert!(!t.load_only);
        assert_eq!(t.body["messages"][0]["role"], "system");
        assert!(generate_request(&json!({ "prompt": "oi" })).is_err());
    }

    #[test]
    fn empty_chat_only_loads_and_keep_alive_zero_unloads() {
        let t = chat_request(&json!({ "model": "m", "messages": [] })).unwrap();
        assert!(t.load_only && !t.unload);
        let t = chat_request(
            &json!({ "model": "m", "messages": [{ "role": "user", "content": "oi" }] }),
        )
        .unwrap();
        assert!(!t.load_only);
        for k in [json!(0), json!("0"), json!("0s"), json!("0m"), json!(0.0)] {
            let t = generate_request(&json!({ "model": "m", "keep_alive": k })).unwrap();
            assert!(t.load_only && t.unload, "{k}");
        }
        for k in [json!(-1), json!("5m"), json!("-1"), json!(null)] {
            let t = generate_request(&json!({ "model": "m", "keep_alive": k })).unwrap();
            assert!(!t.unload, "{k}");
        }
    }

    #[test]
    fn keep_alive_and_num_ctx_are_parsed() {
        let p = |v: Value| KeepAlive::parse(Some(&v));
        assert_eq!(KeepAlive::parse(None), KeepAlive::Default);
        assert_eq!(p(json!(null)), KeepAlive::Default);
        assert_eq!(p(json!("sempre")), KeepAlive::Default);
        assert_eq!(p(json!(0)), KeepAlive::Unload);
        assert_eq!(p(json!("0m")), KeepAlive::Unload);
        assert_eq!(p(json!(-1)), KeepAlive::Forever);
        assert_eq!(p(json!("-1m")), KeepAlive::Forever);
        assert_eq!(p(json!("5m")), KeepAlive::For(Duration::from_secs(300)));
        assert_eq!(p(json!("1h30m")), KeepAlive::For(Duration::from_secs(5400)));
        assert_eq!(p(json!(45)), KeepAlive::For(Duration::from_secs(45)));
        assert_eq!(p(json!("90")), KeepAlive::For(Duration::from_secs(90)));
        assert_eq!(
            p(json!("1.5s")),
            KeepAlive::For(Duration::from_millis(1500))
        );
        assert_eq!(p(json!("5x")), KeepAlive::Default);

        let t = chat_request(
            &json!({ "model": "m", "messages": [{ "role": "user", "content": "oi" }],
            "keep_alive": 0, "options": { "num_ctx": 16384 } }),
        )
        .unwrap();
        assert_eq!(t.num_ctx, Some(16384));
        assert!(t.unload && !t.load_only, "answer first, then unload");
        let t =
            generate_request(&json!({ "model": "m", "prompt": "oi", "options": { "num_ctx": 0 } }))
                .unwrap();
        assert_eq!(t.num_ctx, None);
        assert_eq!(t.keep_alive, KeepAlive::Default);
    }

    #[test]
    fn raw_prompts_and_suffixes_skip_the_chat_template() {
        let fim = "<|fim_prefix|>def f(<|fim_suffix|>)<|fim_middle|>";
        // Like Ollama, `raw` wins over `suffix`: the prompt already has the FIM tokens.
        let t = generate_request(&json!({
            "model": "m", "prompt": fim, "raw": true, "suffix": "x", "system": "s", "think": false
        }))
        .unwrap();
        assert_eq!(t.target, Target::Completions);
        assert_eq!(t.body["prompt"], fim);
        assert!(t.body.get("messages").is_none());
        assert!(t.body.get("chat_template_kwargs").is_none());
        let t = generate_request(&json!({
            "model": "m", "prompt": "def f(", "suffix": "):\n", "options": { "num_predict": 16 }
        }))
        .unwrap();
        assert_eq!(t.target, Target::Infill);
        assert_eq!(t.body["input_prefix"], "def f(");
        assert_eq!(t.body["input_suffix"], "):\n");
        assert_eq!(t.body["max_tokens"], 16);
        assert!(t.body.get("messages").is_none());
        // A suffix with an empty prefix still asks for an insertion.
        let t = generate_request(&json!({ "model": "m", "prompt": "", "suffix": "x" })).unwrap();
        assert!(!t.load_only);
        let t = generate_request(&json!({ "model": "m", "prompt": "oi", "suffix": "" })).unwrap();
        assert_eq!(t.target, Target::Chat);
    }

    #[test]
    fn completion_and_infill_answers_become_response() {
        let mut s = StreamTranslator::new(Kind::Generate, "m");
        let l = s.chunk(&json!({ "choices": [{ "text": "x)", "index": 0 }] }));
        assert_eq!(l[0]["response"], "x)");
        let mut s = StreamTranslator::new(Kind::Generate, "m");
        let l = s.chunk(&json!({ "content": "x", "stop": false }));
        assert_eq!(l[0]["response"], "x");
        let l = s.chunk(&json!({ "content": "", "stop": true, "stop_type": "limit",
            "tokens_predicted": 4, "tokens_evaluated": 9 }));
        assert!(l.is_empty());
        let last = s.finish().unwrap().pop().unwrap();
        assert_eq!(last["done_reason"], "length");
        assert_eq!(last["eval_count"], 4);
        assert_eq!(last["prompt_eval_count"], 9);

        let g = whole_response(
            Kind::Generate,
            "m",
            &json!({ "choices": [{ "text": "391", "finish_reason": "stop" }] }),
        )
        .unwrap();
        assert_eq!(g["response"], "391");
        let g = whole_response(
            Kind::Generate,
            "m",
            &json!({ "content": "a + b", "stop": true, "tokens_predicted": 3 }),
        )
        .unwrap();
        assert_eq!(g["response"], "a + b");
        assert_eq!(g["eval_count"], 3);
    }

    #[test]
    fn timings_become_durations_for_tokens_per_second() {
        let mut s = StreamTranslator::new(Kind::Chat, "m")
            .timed(Instant::now(), Duration::from_millis(1500));
        s.chunk(&json!({ "choices": [{ "delta": {}, "finish_reason": "stop" }],
            "timings": { "prompt_n": 12, "prompt_ms": 40.5, "predicted_n": 5, "predicted_ms": 100.0 } }));
        let last = s.finish().unwrap().pop().unwrap();
        assert_eq!(last["prompt_eval_duration"], 40_500_000);
        assert_eq!(last["eval_duration"], 100_000_000);
        assert_eq!(last["load_duration"], 1_500_000_000u64);
        // Counters from `timings` when `usage` did not come.
        assert_eq!(last["eval_count"], 5);
        assert_eq!(last["prompt_eval_count"], 12);

        let resp = json!({
            "choices": [{ "message": { "content": "ok" }, "finish_reason": "stop" }],
            "usage": { "prompt_tokens": 3, "completion_tokens": 1 },
            "timings": { "prompt_ms": 2.0, "predicted_ms": 8.0 }
        });
        let v = whole_response(Kind::Generate, "m", &resp).unwrap();
        assert_eq!(v["eval_duration"], 8_000_000);
        assert_eq!(v["prompt_eval_duration"], 2_000_000);
        assert_eq!(v["eval_count"], 1);
    }

    #[test]
    fn stream_lines_carry_text_thinking_tools_and_counters() {
        let mut s = StreamTranslator::new(Kind::Chat, "m");
        let l = s.chunk(&json!({ "choices": [{ "delta": { "reasoning_content": "hmm" } }] }));
        assert_eq!(l[0]["message"]["thinking"], "hmm");
        let l = s.chunk(&json!({ "choices": [{ "delta": { "content": "Olá" } }] }));
        assert_eq!(l[0]["message"]["content"], "Olá");
        assert_eq!(l[0]["done"], false);
        s.chunk(&json!({ "choices": [{ "delta": { "tool_calls": [{ "index": 0, "function": { "name": "hora", "arguments": "{\"tz\":" } }] } }] }));
        s.chunk(&json!({ "choices": [{ "delta": { "tool_calls": [{ "index": 0, "function": { "arguments": "\"BRT\"}" } }] }, "finish_reason": "tool_calls" }] }));
        s.chunk(
            &json!({ "choices": [], "usage": { "prompt_tokens": 12, "completion_tokens": 5 } }),
        );
        let end = s.finish().unwrap();
        assert_eq!(
            end[0]["message"]["tool_calls"][0]["function"]["arguments"]["tz"],
            "BRT"
        );
        let last = end.last().unwrap();
        assert_eq!(last["done"], true);
        assert_eq!(last["eval_count"], 5);
        assert_eq!(last["prompt_eval_count"], 12);
    }

    #[test]
    fn whole_answers_keep_text_and_tool_calls() {
        let resp = json!({
            "choices": [{ "message": { "role": "assistant", "content": "391",
                "tool_calls": [{ "function": { "name": "f", "arguments": "{\"a\":1}" } }] },
                "finish_reason": "stop" }],
            "usage": { "prompt_tokens": 3, "completion_tokens": 1 }
        });
        let v = whole_response(Kind::Chat, "m", &resp).unwrap();
        assert_eq!(v["message"]["content"], "391");
        assert_eq!(
            v["message"]["tool_calls"][0]["function"]["arguments"]["a"],
            1
        );
        assert_eq!(v["done"], true);
        let g = whole_response(Kind::Generate, "m", &resp).unwrap();
        assert_eq!(g["response"], "391");
    }

    #[test]
    fn a_call_with_broken_arguments_is_an_error_not_an_empty_call() {
        let part = |args: &str, finish: &str| {
            json!({ "choices": [{ "delta": { "tool_calls": [{ "index": 0,
                "function": { "name": "apagar", "arguments": args } }] }, "finish_reason": finish }] })
        };
        let mut s = StreamTranslator::new(Kind::Chat, "m");
        s.chunk(&part("{\"pasta\":", "tool_calls"));
        assert!(s.finish().unwrap_err().contains("apagar"));
        // Cut by the limit: the call is left out and the reason says why.
        let mut s = StreamTranslator::new(Kind::Chat, "m");
        s.chunk(&part("{\"pasta\":", "length"));
        let end = s.finish().unwrap();
        assert_eq!(end.len(), 1);
        assert_eq!(end[0]["done_reason"], "length");
        // Also when nothing of the arguments was written yet.
        let mut s = StreamTranslator::new(Kind::Chat, "m");
        s.chunk(&part("", "length"));
        let end = s.finish().unwrap();
        assert_eq!(end.len(), 1, "{end:?}");
        // No arguments at all is a valid call.
        let mut s = StreamTranslator::new(Kind::Chat, "m");
        s.chunk(&part("", "tool_calls"));
        let end = s.finish().unwrap();
        assert_eq!(
            end[0]["message"]["tool_calls"][0]["function"]["arguments"],
            json!({})
        );
        let whole = json!({ "choices": [{ "finish_reason": "tool_calls", "message": { "content": null,
            "tool_calls": [{ "function": { "name": "apagar", "arguments": "[1]" } }] } }] });
        assert!(whole_response(Kind::Chat, "m", &whole).is_err());
    }

    #[test]
    fn think_takes_levels_and_refuses_what_it_does_not_know() {
        let kwargs = |think: Value| {
            let req = json!({ "model": "m", "think": think,
                "messages": [{ "role": "user", "content": "oi" }] });
            chat_request(&req).map(|t| t.body["chat_template_kwargs"].clone())
        };
        assert_eq!(
            kwargs(json!(true)).unwrap(),
            json!({ "enable_thinking": true })
        );
        assert_eq!(kwargs(Value::Null).unwrap(), Value::Null);
        for (level, sent) in [("low", "low"), ("medium", "medium"), ("max", "high")] {
            assert_eq!(
                kwargs(json!(level)).unwrap(),
                json!({ "enable_thinking": true, "reasoning_effort": sent })
            );
        }
        assert!(kwargs(json!("muito")).is_err());
        assert!(kwargs(json!(3)).is_err());
    }

    /// Two turns with tools: what each call was, and which one a result
    /// answers, survives with and without ids from the client.
    #[test]
    fn every_call_of_a_conversation_has_its_own_id() {
        let call = |id: Option<&str>, name: &str| {
            let mut c = json!({ "function": { "name": name, "arguments": {} } });
            if let Some(id) = id {
                c["id"] = json!(id);
            }
            c
        };
        let ids = |messages: Value| -> Vec<Vec<String>> {
            let t = chat_request(&json!({ "model": "m", "messages": messages })).unwrap();
            t.body["messages"]
                .as_array()
                .unwrap()
                .iter()
                .map(|m| match m["tool_calls"].as_array() {
                    Some(calls) => calls
                        .iter()
                        .map(|c| c["id"].as_str().unwrap().to_string())
                        .collect(),
                    None => m["tool_call_id"]
                        .as_str()
                        .map(str::to_string)
                        .into_iter()
                        .collect(),
                })
                .collect()
        };
        // Older clients: no ids. Results come out of order, by name.
        assert_eq!(
            ids(json!([
                { "role": "assistant", "tool_calls": [call(None, "hora"), call(None, "clima")] },
                { "role": "tool", "tool_name": "clima", "content": "sol" },
                { "role": "tool", "tool_name": "hora", "content": "10h" },
                { "role": "assistant", "tool_calls": [call(None, "hora")] },
                { "role": "tool", "content": "11h" },
            ])),
            [
                vec!["call_0", "call_1"],
                vec!["call_1"],
                vec!["call_0"],
                vec!["call_2"],
                vec!["call_2"]
            ]
        );
        // The client's ids are kept, and never reused for a call without one.
        assert_eq!(
            ids(json!([
                { "role": "assistant", "tool_calls": [call(None, "hora"), call(Some("call_0"), "hora")] },
                { "role": "tool", "tool_call_id": "call_0", "tool_name": "hora", "content": "b" },
                { "role": "tool", "tool_name": "hora", "content": "a" },
            ])),
            [vec!["call_1", "call_0"], vec!["call_0"], vec!["call_1"]]
        );
        // Ids that restart every turn (BURO's did) are told apart.
        assert_eq!(
            ids(json!([
                { "role": "assistant", "tool_calls": [call(Some("call_0"), "hora")] },
                { "role": "tool", "tool_call_id": "call_0", "content": "a" },
                { "role": "assistant", "tool_calls": [call(Some("call_0"), "hora")] },
                { "role": "tool", "tool_call_id": "call_0", "content": "b" },
            ])),
            [
                vec!["call_0"],
                vec!["call_0"],
                vec!["call_1"],
                vec!["call_1"]
            ]
        );
    }
}
