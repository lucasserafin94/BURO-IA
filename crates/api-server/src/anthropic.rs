//! Anthropic's Messages API (`/v1/messages`) on top of the OpenAI-style
//! chat llama-server speaks: requests are translated before they go out,
//! and answers (whole or as Anthropic's SSE events) are translated back.
//!
//! Text and base64 images only. Tools are refused with a clear error
//! instead of being dropped: a client that sent tools expects them to work.

use serde_json::{json, Map, Value};

/// Refusal for requests that carry tools or tool blocks.
pub const TOOLS_UNSUPPORTED: &str = "tools não suportados ainda na API Anthropic do BURO; \
para ferramentas use /v1/chat/completions (OpenAI) ou /api/chat (Ollama)";

/// An Anthropic request turned into a llama-server chat request.
#[derive(Debug, Clone, PartialEq)]
pub struct Translated {
    pub model: String,
    pub stream: bool,
    /// `thinking: {type: "enabled"}`: the reasoning goes back as
    /// `thinking` blocks (otherwise it is left out, as Anthropic does).
    pub thinking: bool,
    pub body: Value,
}

fn str_field<'a>(v: &'a Value, key: &str) -> Option<&'a str> {
    v.get(key).and_then(Value::as_str)
}

/// `system` as a string or a list of text blocks.
fn system_text(system: &Value) -> Result<String, String> {
    match system {
        Value::String(s) => Ok(s.clone()),
        Value::Array(blocks) => {
            let mut parts = Vec::new();
            for b in blocks {
                match str_field(b, "type") {
                    Some("text") => parts.push(str_field(b, "text").unwrap_or("").to_string()),
                    other => {
                        return Err(format!(
                            "\"system\" só aceita blocos de texto (veio \"{}\")",
                            other.unwrap_or("?")
                        ))
                    }
                }
            }
            Ok(parts.join("\n\n"))
        }
        Value::Null => Ok(String::new()),
        _ => Err("\"system\" deve ser um texto ou uma lista de blocos de texto".into()),
    }
}

/// One content block as an OpenAI content part (`None`: left out).
fn part(block: &Value) -> Result<Option<Value>, String> {
    match str_field(block, "type") {
        Some("text") => Ok(Some(
            json!({ "type": "text", "text": str_field(block, "text").unwrap_or("") }),
        )),
        Some("image") => {
            let source = block.get("source").cloned().unwrap_or_default();
            let url = match str_field(&source, "type") {
                Some("base64") => {
                    let media = str_field(&source, "media_type").unwrap_or("image/png");
                    let data = str_field(&source, "data").unwrap_or("");
                    if data.is_empty() {
                        return Err("imagem sem \"data\"".into());
                    }
                    format!("data:{media};base64,{data}")
                }
                Some("url") => {
                    return Err(
                        "imagens por URL não são suportadas; envie a imagem em base64".into(),
                    )
                }
                _ => return Err("imagem com \"source\" inválido".into()),
            };
            Ok(Some(
                json!({ "type": "image_url", "image_url": { "url": url } }),
            ))
        }
        // Earlier reasoning is not sent back to the model (Anthropic drops it too).
        Some("thinking" | "redacted_thinking") => Ok(None),
        Some("tool_use" | "tool_result" | "server_tool_use" | "web_search_tool_result") => {
            Err(TOOLS_UNSUPPORTED.into())
        }
        Some(other) => Err(format!("bloco de conteúdo \"{other}\" não suportado")),
        None => Err("bloco de conteúdo sem \"type\"".into()),
    }
}

fn message(m: &Value) -> Result<Value, String> {
    let role = match str_field(m, "role") {
        Some(r @ ("user" | "assistant")) => r,
        Some(other) => {
            return Err(format!(
                "papel \"{other}\" inválido (use user ou assistant)"
            ))
        }
        None => return Err("mensagem sem \"role\"".into()),
    };
    let content = match m.get("content") {
        Some(Value::String(s)) => json!(s),
        Some(Value::Array(blocks)) => {
            let mut parts = Vec::new();
            for b in blocks {
                if let Some(p) = part(b)? {
                    parts.push(p);
                }
            }
            if parts.iter().all(|p| p["type"] == "text") {
                // Plain text: chat templates handle a string best.
                let text: Vec<&str> = parts
                    .iter()
                    .filter_map(|p| p.get("text").and_then(Value::as_str))
                    .collect();
                json!(text.join("\n\n"))
            } else {
                Value::Array(parts)
            }
        }
        _ => return Err("mensagem sem \"content\"".into()),
    };
    Ok(json!({ "role": role, "content": content }))
}

pub fn request(req: &Value) -> Result<Translated, String> {
    let model = str_field(req, "model")
        .filter(|m| !m.trim().is_empty())
        .map(str::to_string)
        .ok_or_else(|| "o campo \"model\" é obrigatório".to_string())?;
    if req
        .get("tools")
        .and_then(Value::as_array)
        .is_some_and(|t| !t.is_empty())
    {
        return Err(TOOLS_UNSUPPORTED.into());
    }
    let list = req
        .get("messages")
        .and_then(Value::as_array)
        .ok_or_else(|| "o campo \"messages\" é obrigatório".to_string())?;
    if list.is_empty() {
        return Err("\"messages\" não pode ser vazio".into());
    }
    let mut messages = Vec::new();
    let system = system_text(req.get("system").unwrap_or(&Value::Null))?;
    if !system.is_empty() {
        messages.push(json!({ "role": "system", "content": system }));
    }
    for m in list {
        messages.push(message(m)?);
    }
    let stream = req.get("stream").and_then(Value::as_bool).unwrap_or(false);
    let mut body = Map::new();
    body.insert("model".into(), json!(model));
    body.insert("messages".into(), Value::Array(messages));
    body.insert("stream".into(), json!(stream));
    if stream {
        body.insert("stream_options".into(), json!({ "include_usage": true }));
    }
    if let Some(v) = req.get("max_tokens") {
        match v.as_u64() {
            Some(n) if n >= 1 => {
                body.insert("max_tokens".into(), json!(n));
            }
            _ => return Err("\"max_tokens\" deve ser um inteiro maior que zero".into()),
        }
    }
    for key in ["temperature", "top_p", "top_k"] {
        if let Some(v) = req.get(key).filter(|v| !v.is_null()) {
            if !v.is_number() {
                return Err(format!("\"{key}\" deve ser um número"));
            }
            body.insert(key.into(), v.clone());
        }
    }
    if let Some(stops) = req.get("stop_sequences").filter(|v| !v.is_null()) {
        let list: Option<Vec<&str>> = stops
            .as_array()
            .map(|a| a.iter().map(Value::as_str).collect::<Option<Vec<_>>>())
            .unwrap_or(None);
        let Some(list) = list else {
            return Err("\"stop_sequences\" deve ser uma lista de textos".into());
        };
        if !list.is_empty() {
            body.insert("stop".into(), json!(list));
        }
    }
    let thinking = match req.pointer("/thinking/type").and_then(Value::as_str) {
        Some("enabled") => {
            body.insert(
                "chat_template_kwargs".into(),
                json!({ "enable_thinking": true }),
            );
            true
        }
        Some("disabled") => {
            body.insert(
                "chat_template_kwargs".into(),
                json!({ "enable_thinking": false }),
            );
            false
        }
        _ => false,
    };
    Ok(Translated {
        model,
        stream,
        thinking,
        body: Value::Object(body),
    })
}

/// OpenAI's `finish_reason` as Anthropic's `stop_reason`.
fn stop_reason(finish: &str) -> &'static str {
    match finish {
        "length" => "max_tokens",
        _ => "end_turn",
    }
}

/// Token counts from `usage`, or from llama-server's `timings`.
fn tokens(v: &Value) -> (Option<u64>, Option<u64>) {
    let u = |p: &str| v.pointer(p).and_then(Value::as_u64);
    (
        u("/usage/prompt_tokens").or_else(|| u("/timings/prompt_n")),
        u("/usage/completion_tokens").or_else(|| u("/timings/predicted_n")),
    )
}

/// A whole (non-streamed) llama-server answer as one Anthropic message.
pub fn whole(model: &str, id: &str, resp: &Value, thinking: bool) -> Value {
    let choice = resp.pointer("/choices/0").cloned().unwrap_or_default();
    let msg = choice.get("message").cloned().unwrap_or_default();
    let mut content = Vec::new();
    if thinking {
        if let Some(t) = str_field(&msg, "reasoning_content").filter(|t| !t.is_empty()) {
            content.push(json!({ "type": "thinking", "thinking": t, "signature": "" }));
        }
    }
    let text = str_field(&msg, "content").unwrap_or("");
    if !text.is_empty() || content.is_empty() {
        content.push(json!({ "type": "text", "text": text }));
    }
    let (input, output) = tokens(resp);
    json!({
        "id": id,
        "type": "message",
        "role": "assistant",
        "model": model,
        "content": content,
        "stop_reason": stop_reason(str_field(&choice, "finish_reason").unwrap_or("stop")),
        "stop_sequence": null,
        "usage": { "input_tokens": input.unwrap_or(0), "output_tokens": output.unwrap_or(0) },
    })
}

/// One Anthropic SSE event: its name and its data.
pub type Event = (&'static str, Value);

/// `event: <name>` + `data: <json>` as sent on the wire.
pub fn sse(event: &Event) -> String {
    format!("event: {}\ndata: {}\n\n", event.0, event.1)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Block {
    Text,
    Thinking,
}

/// Builds Anthropic's stream events from OpenAI's streamed chunks.
pub struct StreamTranslator {
    model: String,
    id: String,
    thinking: bool,
    open: Option<Block>,
    /// Index of the next content block.
    next: usize,
    stop_reason: &'static str,
    input_tokens: u64,
    output_tokens: u64,
}

impl StreamTranslator {
    pub fn new(model: impl Into<String>, id: impl Into<String>, thinking: bool) -> Self {
        Self {
            model: model.into(),
            id: id.into(),
            thinking,
            open: None,
            next: 0,
            stop_reason: "end_turn",
            input_tokens: 0,
            output_tokens: 0,
        }
    }

    /// `message_start` (and a `ping`, as Anthropic sends).
    pub fn start(&self) -> Vec<Event> {
        vec![
            (
                "message_start",
                json!({ "type": "message_start", "message": {
                    "id": self.id, "type": "message", "role": "assistant", "model": self.model,
                    "content": [], "stop_reason": null, "stop_sequence": null,
                    "usage": { "input_tokens": 0, "output_tokens": 0 },
                }}),
            ),
            ("ping", json!({ "type": "ping" })),
        ]
    }

    fn close(&mut self, out: &mut Vec<Event>) {
        if self.open.take().is_some() {
            out.push((
                "content_block_stop",
                json!({ "type": "content_block_stop", "index": self.next - 1 }),
            ));
        }
    }

    /// Opens a block of `kind` (closing another one) when needed.
    fn ensure(&mut self, kind: Block, out: &mut Vec<Event>) {
        if self.open == Some(kind) {
            return;
        }
        self.close(out);
        let block = match kind {
            Block::Text => json!({ "type": "text", "text": "" }),
            Block::Thinking => json!({ "type": "thinking", "thinking": "", "signature": "" }),
        };
        out.push((
            "content_block_start",
            json!({ "type": "content_block_start", "index": self.next, "content_block": block }),
        ));
        self.open = Some(kind);
        self.next += 1;
    }

    fn delta(&self, delta: Value) -> Event {
        (
            "content_block_delta",
            json!({ "type": "content_block_delta", "index": self.next - 1, "delta": delta }),
        )
    }

    /// Events for one llama-server chunk (often one, sometimes none).
    pub fn chunk(&mut self, chunk: &Value) -> Vec<Event> {
        let (input, output) = tokens(chunk);
        if let Some(n) = input {
            self.input_tokens = n;
        }
        if let Some(n) = output {
            self.output_tokens = n;
        }
        let mut out = Vec::new();
        let choices = chunk
            .get("choices")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();
        for c in &choices {
            let delta = c.get("delta").cloned().unwrap_or_default();
            let reasoning = str_field(&delta, "reasoning_content")
                .or_else(|| str_field(&delta, "reasoning"))
                .unwrap_or("");
            if self.thinking && !reasoning.is_empty() {
                self.ensure(Block::Thinking, &mut out);
                out.push(self.delta(json!({ "type": "thinking_delta", "thinking": reasoning })));
            }
            let text = str_field(&delta, "content").unwrap_or("");
            if !text.is_empty() {
                self.ensure(Block::Text, &mut out);
                out.push(self.delta(json!({ "type": "text_delta", "text": text })));
            }
            if let Some(r) = str_field(c, "finish_reason") {
                self.stop_reason = stop_reason(r);
            }
        }
        out
    }

    /// Closes the open block, then `message_delta` and `message_stop`.
    pub fn finish(&mut self) -> Vec<Event> {
        let mut out = Vec::new();
        if self.next == 0 {
            // An empty answer still has one (empty) text block.
            self.ensure(Block::Text, &mut out);
        }
        self.close(&mut out);
        out.push((
            "message_delta",
            json!({ "type": "message_delta",
                "delta": { "stop_reason": self.stop_reason, "stop_sequence": null },
                "usage": { "input_tokens": self.input_tokens, "output_tokens": self.output_tokens } }),
        ));
        out.push(("message_stop", json!({ "type": "message_stop" })));
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn requests_map_system_blocks_images_and_sampling() {
        let t = request(&json!({
            "model": "gemma3-12b",
            "max_tokens": 64,
            "system": [{ "type": "text", "text": "seja breve" }, { "type": "text", "text": "em pt" }],
            "messages": [
                { "role": "user", "content": [
                    { "type": "text", "text": "o que é isto?" },
                    { "type": "image", "source": { "type": "base64", "media_type": "image/jpeg", "data": "/9j/AA" } }
                ]},
                { "role": "assistant", "content": [{ "type": "thinking", "thinking": "x" }, { "type": "text", "text": "um gato" }] },
                { "role": "user", "content": "certeza?" }
            ],
            "temperature": 0.2, "top_p": 0.9, "top_k": 40,
            "stop_sequences": ["FIM"],
        }))
        .unwrap();
        assert!(!t.stream, "Anthropic does not stream unless asked");
        let b = &t.body;
        assert_eq!(
            b["messages"][0],
            json!({ "role": "system", "content": "seja breve\n\nem pt" })
        );
        assert_eq!(
            b["messages"][1]["content"][1]["image_url"]["url"],
            "data:image/jpeg;base64,/9j/AA"
        );
        assert_eq!(b["messages"][2]["content"], "um gato");
        assert_eq!(b["messages"][3]["content"], "certeza?");
        assert_eq!(b["max_tokens"], 64);
        assert_eq!(b["temperature"], 0.2);
        assert_eq!(b["top_k"], 40);
        assert_eq!(b["stop"], json!(["FIM"]));
        assert!(b.get("stream_options").is_none());
    }

    #[test]
    fn tools_and_bad_fields_are_refused() {
        let base = json!({ "model": "m", "max_tokens": 5, "messages": [{ "role": "user", "content": "oi" }] });
        let mut r = base.clone();
        r["tools"] = json!([{ "name": "hora", "input_schema": {} }]);
        assert_eq!(request(&r).unwrap_err(), TOOLS_UNSUPPORTED);
        let mut r = base.clone();
        r["messages"] =
            json!([{ "role": "user", "content": [{ "type": "tool_result", "tool_use_id": "x" }] }]);
        assert_eq!(request(&r).unwrap_err(), TOOLS_UNSUPPORTED);
        // An empty tool list is the same as none.
        let mut r = base.clone();
        r["tools"] = json!([]);
        assert!(request(&r).is_ok());
        for (k, v) in [
            ("max_tokens", json!(0)),
            ("temperature", json!("quente")),
            ("stop_sequences", json!("FIM")),
            ("system", json!(5)),
        ] {
            let mut r = base.clone();
            r[k] = v;
            assert!(request(&r).is_err(), "{k}");
        }
        let mut r = base.clone();
        r["messages"] = json!([{ "role": "user", "content": [{ "type": "image", "source": { "type": "url", "url": "https://x" } }] }]);
        assert!(request(&r).unwrap_err().contains("base64"));
        assert!(request(&json!({ "model": "m", "messages": [] })).is_err());
        assert!(request(&json!({ "messages": [{ "role": "user", "content": "oi" }] })).is_err());
    }

    #[test]
    fn thinking_turns_the_template_switch() {
        let t = request(&json!({ "model": "m", "stream": true, "thinking": { "type": "enabled", "budget_tokens": 1024 },
            "messages": [{ "role": "user", "content": "oi" }] }))
        .unwrap();
        assert!(t.thinking && t.stream);
        assert_eq!(t.body["chat_template_kwargs"]["enable_thinking"], true);
        assert_eq!(t.body["stream_options"]["include_usage"], true);
    }

    #[test]
    fn whole_answers_have_blocks_stop_reason_and_usage() {
        let resp = json!({
            "choices": [{ "message": { "content": "391", "reasoning_content": "17*23" }, "finish_reason": "length" }],
            "usage": { "prompt_tokens": 9, "completion_tokens": 2 }
        });
        let m = whole("gemma3-12b", "msg_1", &resp, false);
        assert_eq!(m["type"], "message");
        assert_eq!(m["content"], json!([{ "type": "text", "text": "391" }]));
        assert_eq!(m["stop_reason"], "max_tokens");
        assert_eq!(m["usage"], json!({ "input_tokens": 9, "output_tokens": 2 }));
        let m = whole("gemma3-12b", "msg_1", &resp, true);
        assert_eq!(m["content"][0]["type"], "thinking");
        assert_eq!(m["content"][1]["text"], "391");
    }

    #[test]
    fn stream_events_follow_anthropics_order() {
        let mut s = StreamTranslator::new("m", "msg_1", true);
        let mut ev: Vec<Event> = s.start();
        ev.extend(s.chunk(&json!({ "choices": [{ "delta": { "reasoning_content": "hmm" } }] })));
        ev.extend(s.chunk(&json!({ "choices": [{ "delta": { "content": "Ol" } }] })));
        ev.extend(s.chunk(
            &json!({ "choices": [{ "delta": { "content": "á" }, "finish_reason": "stop" }] }),
        ));
        ev.extend(s.chunk(
            &json!({ "choices": [], "usage": { "prompt_tokens": 7, "completion_tokens": 2 } }),
        ));
        ev.extend(s.finish());
        let names: Vec<&str> = ev.iter().map(|e| e.0).collect();
        assert_eq!(
            names,
            [
                "message_start",
                "ping",
                "content_block_start",
                "content_block_delta",
                "content_block_stop",
                "content_block_start",
                "content_block_delta",
                "content_block_delta",
                "content_block_stop",
                "message_delta",
                "message_stop"
            ]
        );
        assert_eq!(ev[3].1["delta"]["type"], "thinking_delta");
        assert_eq!(ev[5].1["index"], 1);
        assert_eq!(
            ev[6].1["delta"],
            json!({ "type": "text_delta", "text": "Ol" })
        );
        assert_eq!(ev[9].1["delta"]["stop_reason"], "end_turn");
        assert_eq!(ev[9].1["usage"]["output_tokens"], 2);
        assert!(sse(&ev[10]).starts_with("event: message_stop\ndata: {"));

        // Reasoning is left out unless asked for; an empty answer has one empty block.
        let mut s = StreamTranslator::new("m", "msg_2", false);
        assert!(s
            .chunk(&json!({ "choices": [{ "delta": { "reasoning_content": "x" } }] }))
            .is_empty());
        let names: Vec<&str> = s.finish().iter().map(|e| e.0).collect();
        assert_eq!(
            names,
            [
                "content_block_start",
                "content_block_stop",
                "message_delta",
                "message_stop"
            ]
        );
    }
}
