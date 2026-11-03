//! Ollama's `/api/chat` and `/api/generate` on top of the OpenAI-style API
//! llama-server speaks: requests are translated before they go out, and
//! answers (streamed or whole) are translated back.

use serde_json::{json, Map, Value};
use std::time::Instant;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    /// `/api/chat`: the answer goes in `message`.
    Chat,
    /// `/api/generate`: the answer goes in `response`.
    Generate,
}

/// An Ollama request turned into an OpenAI chat request.
#[derive(Debug, Clone, PartialEq)]
pub struct Translated {
    pub model: String,
    pub stream: bool,
    pub body: Value,
    /// `/api/generate` with an empty prompt only loads the model.
    pub load_only: bool,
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

/// `options` and `format` of an Ollama request, as OpenAI fields.
fn apply_options(req: &Value, body: &mut Map<String, Value>) {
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
    if let Some(think) = req.get("think").and_then(Value::as_bool) {
        body.insert(
            "chat_template_kwargs".into(),
            json!({ "enable_thinking": think }),
        );
    }
}

fn model_of(req: &Value) -> Result<String, String> {
    str_field(req, "model")
        .or_else(|| str_field(req, "name"))
        .filter(|m| !m.trim().is_empty())
        .map(str::to_string)
        .ok_or_else(|| "o campo \"model\" é obrigatório".to_string())
}

/// Tool calls from Ollama (arguments as an object) to OpenAI (a string).
fn tool_calls_to_openai(calls: &Value) -> Value {
    let list = calls.as_array().cloned().unwrap_or_default();
    Value::Array(
        list.iter()
            .enumerate()
            .map(|(i, c)| {
                let f = c.get("function").cloned().unwrap_or_default();
                let args = match f.get("arguments") {
                    Some(Value::String(s)) => s.clone(),
                    Some(v) => v.to_string(),
                    None => "{}".into(),
                };
                json!({
                    "id": format!("call_{i}"),
                    "type": "function",
                    "function": { "name": f.get("name").cloned().unwrap_or_default(), "arguments": args },
                })
            })
            .collect(),
    )
}

pub fn chat_request(req: &Value) -> Result<Translated, String> {
    let model = model_of(req)?;
    let messages = req
        .get("messages")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let messages: Vec<Value> = messages
        .iter()
        .map(|m| {
            let role = str_field(m, "role").unwrap_or("user");
            let mut out = json!({
                "role": role,
                "content": content(str_field(m, "content").unwrap_or(""), m.get("images")),
            });
            if let Some(calls) = m.get("tool_calls") {
                out["tool_calls"] = tool_calls_to_openai(calls);
            }
            if role == "tool" {
                if let Some(name) = str_field(m, "tool_name").or_else(|| str_field(m, "name")) {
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
    apply_options(req, &mut body);
    Ok(Translated {
        model,
        stream,
        body: Value::Object(body),
        load_only: false,
    })
}

pub fn generate_request(req: &Value) -> Result<Translated, String> {
    let model = model_of(req)?;
    let prompt = str_field(req, "prompt").unwrap_or("");
    let mut messages = Vec::new();
    if let Some(system) = str_field(req, "system").filter(|s| !s.is_empty()) {
        messages.push(json!({ "role": "system", "content": system }));
    }
    messages.push(json!({ "role": "user", "content": content(prompt, req.get("images")) }));
    let stream = req.get("stream").and_then(Value::as_bool).unwrap_or(true);
    let mut body = Map::new();
    body.insert("model".into(), json!(model));
    body.insert("messages".into(), Value::Array(messages));
    body.insert("stream".into(), json!(stream));
    if stream {
        body.insert("stream_options".into(), json!({ "include_usage": true }));
    }
    apply_options(req, &mut body);
    Ok(Translated {
        load_only: prompt.trim().is_empty() && req.get("images").is_none(),
        model,
        stream,
        body: Value::Object(body),
    })
}

fn now() -> String {
    chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Micros, true)
}

/// Builds Ollama's answer lines from OpenAI's streamed chunks.
pub struct StreamTranslator {
    kind: Kind,
    model: String,
    started: Instant,
    /// Tool calls arrive in pieces; Ollama sends them whole.
    calls: Vec<(String, String)>,
    done_reason: String,
    prompt_tokens: u64,
    completion_tokens: u64,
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
        }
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

    /// Lines to send for one OpenAI chunk (often one, sometimes none).
    pub fn chunk(&mut self, chunk: &Value) -> Vec<Value> {
        if let Some(u) = chunk.get("usage").filter(|u| u.is_object()) {
            self.prompt_tokens = u.get("prompt_tokens").and_then(Value::as_u64).unwrap_or(0);
            self.completion_tokens = u
                .get("completion_tokens")
                .and_then(Value::as_u64)
                .unwrap_or(0);
        }
        let mut out = Vec::new();
        let choices = chunk
            .get("choices")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();
        for c in &choices {
            let delta = c.get("delta").cloned().unwrap_or_default();
            let text = str_field(&delta, "content").unwrap_or("");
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
                    self.calls.push((String::new(), String::new()));
                }
                if let Some(f) = tc.get("function") {
                    if let Some(n) = str_field(f, "name") {
                        self.calls[i].0.push_str(n);
                    }
                    if let Some(a) = str_field(f, "arguments") {
                        self.calls[i].1.push_str(a);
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

    /// The last line (`done: true`) with the counters Ollama clients show.
    pub fn finish(&mut self) -> Vec<Value> {
        let mut out = Vec::new();
        if !self.calls.is_empty() && self.kind == Kind::Chat {
            let calls: Vec<Value> = self
                .calls
                .iter()
                .map(|(name, args)| {
                    let arguments = serde_json::from_str::<Value>(args).unwrap_or(json!({}));
                    json!({ "function": { "name": name, "arguments": arguments } })
                })
                .collect();
            let mut l = self.line("", "");
            l["message"]["tool_calls"] = Value::Array(calls);
            out.push(l);
        }
        let mut last = self.line("", "");
        last["done"] = json!(true);
        last["done_reason"] = json!(self.done_reason);
        let nanos = self.started.elapsed().as_nanos() as u64;
        last["total_duration"] = json!(nanos);
        last["eval_count"] = json!(self.completion_tokens);
        last["prompt_eval_count"] = json!(self.prompt_tokens);
        if self.kind == Kind::Generate {
            last["context"] = json!([]);
        }
        out.push(last);
        out
    }
}

/// A whole (non-streamed) OpenAI answer as one Ollama answer.
pub fn whole_response(kind: Kind, model: &str, resp: &Value) -> Value {
    let mut t = StreamTranslator::new(kind, model);
    let choice = resp.pointer("/choices/0").cloned().unwrap_or_default();
    let msg = choice.get("message").cloned().unwrap_or_default();
    // Same shape as one streamed delta with everything in it.
    let mut delta = json!({
        "content": str_field(&msg, "content").unwrap_or(""),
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
    let mut fin = t.finish();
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
    last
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
        let end = s.finish();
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
        let v = whole_response(Kind::Chat, "m", &resp);
        assert_eq!(v["message"]["content"], "391");
        assert_eq!(
            v["message"]["tool_calls"][0]["function"]["arguments"]["a"],
            1
        );
        assert_eq!(v["done"], true);
        let g = whole_response(Kind::Generate, "m", &resp);
        assert_eq!(g["response"], "391");
    }
}
