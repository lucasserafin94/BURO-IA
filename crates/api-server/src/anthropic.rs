//! Anthropic's Messages API (`/v1/messages`) on top of the OpenAI-style
//! chat llama-server speaks: requests are translated before they go out,
//! and answers (whole or as Anthropic's SSE events) are translated back.
//!
//! Text, base64 images and tools: `tools`/`tool_choice` become OpenAI
//! functions, `tool_use` and `tool_result` blocks in the history become
//! `tool_calls` and `tool` messages, and the model's calls come back as
//! `tool_use` blocks (also streamed, as `input_json_delta`). That is what
//! Claude Code needs to run on a local model. Anthropic's server tools
//! (web search, code execution…), which have no `input_schema`, run on
//! Anthropic's side: they are left out, as a local model cannot run them.

use crate::ollama::{bad_arguments, call_arguments};
use serde_json::{json, Map, Value};

/// An Anthropic request turned into a llama-server chat request.
#[derive(Debug, Clone, PartialEq)]
pub struct Translated {
    pub model: String,
    pub stream: bool,
    /// `thinking: {type: "enabled"}` or `"adaptive"`: the reasoning goes
    /// back as `thinking` blocks (otherwise it is left out, as Anthropic does).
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
        // Results of Anthropic's own server tools: nothing a local model ran.
        Some("server_tool_use" | "web_search_tool_result" | "web_fetch_tool_result") => Ok(None),
        // A document's text (PDFs as base64 are not read here).
        Some("document") => match block.pointer("/source/type").and_then(Value::as_str) {
            Some("text") => Ok(Some(json!({ "type": "text",
                "text": block.pointer("/source/data").and_then(Value::as_str).unwrap_or("") }))),
            _ => Err("documentos só como texto (source.type = \"text\")".into()),
        },
        Some(other) => Err(format!("bloco de conteúdo \"{other}\" não suportado")),
        None => Err("bloco de conteúdo sem \"type\"".into()),
    }
}

/// Text and image parts as an OpenAI `content`: a plain string when it is
/// all text (chat templates handle a string best).
fn content(parts: Vec<Value>) -> Value {
    if parts.iter().all(|p| p["type"] == "text") {
        let text: Vec<&str> = parts
            .iter()
            .filter_map(|p| p.get("text").and_then(Value::as_str))
            .collect();
        json!(text.join("\n\n"))
    } else {
        Value::Array(parts)
    }
}

/// A `tool_result`'s content as text (images in it are listed apart).
fn tool_result_text(block: &Value, images: &mut Vec<Value>) -> Result<String, String> {
    let text = match block.get("content") {
        None | Some(Value::Null) => String::new(),
        Some(Value::String(s)) => s.clone(),
        Some(Value::Array(items)) => {
            let mut texts = Vec::new();
            for item in items {
                match part(item)? {
                    Some(p) if p["type"] == "text" => {
                        texts.push(p["text"].as_str().unwrap_or("").to_string())
                    }
                    Some(p) => images.push(p),
                    None => {}
                }
            }
            texts.join("\n\n")
        }
        Some(_) => return Err("\"tool_result.content\" deve ser texto ou lista de blocos".into()),
    };
    let is_error = block.get("is_error").and_then(Value::as_bool) == Some(true);
    Ok(if is_error {
        format!("Erro: {text}")
    } else {
        text
    })
}

/// One Anthropic message as one or more OpenAI messages: an assistant turn
/// with `tool_use` blocks gets `tool_calls`; `tool_result` blocks become
/// `tool` messages, ahead of the rest of the user's turn.
fn message(m: &Value) -> Result<Vec<Value>, String> {
    let role = match str_field(m, "role") {
        Some(r @ ("user" | "assistant")) => r,
        Some(other) => {
            return Err(format!(
                "papel \"{other}\" inválido (use user ou assistant)"
            ))
        }
        None => return Err("mensagem sem \"role\"".into()),
    };
    let blocks = match m.get("content") {
        Some(Value::String(s)) => return Ok(vec![json!({ "role": role, "content": s })]),
        Some(Value::Array(blocks)) => blocks,
        _ => return Err("mensagem sem \"content\"".into()),
    };
    let mut parts = Vec::new();
    let mut calls = Vec::new();
    let mut results = Vec::new();
    let mut result_images = Vec::new();
    for b in blocks {
        match str_field(b, "type") {
            Some("tool_use") if role == "assistant" => {
                let id = str_field(b, "id").ok_or("\"tool_use\" sem \"id\"")?;
                let name = str_field(b, "name").ok_or("\"tool_use\" sem \"name\"")?;
                let input = b.get("input").cloned().unwrap_or_else(|| json!({}));
                calls.push(json!({ "id": id, "type": "function",
                    "function": { "name": name, "arguments": input.to_string() } }));
            }
            Some("tool_result") if role == "user" => {
                let id =
                    str_field(b, "tool_use_id").ok_or("\"tool_result\" sem \"tool_use_id\"")?;
                let text = tool_result_text(b, &mut result_images)?;
                results.push(json!({ "role": "tool", "tool_call_id": id, "content": text }));
            }
            Some(t @ ("tool_use" | "tool_result")) => {
                return Err(format!("bloco \"{t}\" no papel errado ({role})"))
            }
            _ => {
                if let Some(p) = part(b)? {
                    parts.push(p);
                }
            }
        }
    }
    let mut out = results;
    // Images a tool returned (a screenshot) go to the model with the turn.
    parts.splice(0..0, result_images);
    if role == "assistant" && !calls.is_empty() {
        let text = content(parts);
        let text = if text == json!("") { Value::Null } else { text };
        out.push(json!({ "role": "assistant", "content": text, "tool_calls": calls }));
    } else if !parts.is_empty() || out.is_empty() {
        out.push(json!({ "role": role, "content": content(parts) }));
    }
    Ok(out)
}

/// Anthropic tools as OpenAI functions. Server tools (no `input_schema`)
/// are left out.
fn tools(list: &[Value]) -> Result<Vec<Value>, String> {
    let mut out = Vec::new();
    for t in list {
        let Some(schema) = t.get("input_schema") else {
            continue;
        };
        let name = str_field(t, "name")
            .filter(|n| !n.is_empty())
            .ok_or("ferramenta sem \"name\"")?;
        let mut f = json!({ "name": name, "parameters": schema });
        if let Some(d) = str_field(t, "description") {
            f["description"] = json!(d);
        }
        out.push(json!({ "type": "function", "function": f }));
    }
    Ok(out)
}

/// `tool_choice` as OpenAI's, and whether parallel calls are allowed.
fn tool_choice(choice: &Value) -> Result<(Value, bool), String> {
    let parallel = choice
        .get("disable_parallel_tool_use")
        .and_then(Value::as_bool)
        != Some(true);
    let c = match str_field(choice, "type") {
        Some("auto") => json!("auto"),
        Some("any") => json!("required"),
        Some("none") => json!("none"),
        Some("tool") => {
            let name = str_field(choice, "name").ok_or("\"tool_choice\" sem \"name\"")?;
            json!({ "type": "function", "function": { "name": name } })
        }
        _ => return Err("\"tool_choice.type\" deve ser auto, any, tool ou none".into()),
    };
    Ok((c, parallel))
}

pub fn request(req: &Value) -> Result<Translated, String> {
    let model = str_field(req, "model")
        .filter(|m| !m.trim().is_empty())
        .map(str::to_string)
        .ok_or_else(|| "o campo \"model\" é obrigatório".to_string())?;
    let functions = match req.get("tools") {
        None | Some(Value::Null) => Vec::new(),
        Some(Value::Array(list)) => tools(list)?,
        Some(_) => return Err("\"tools\" deve ser uma lista".into()),
    };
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
        messages.extend(message(m)?);
    }
    let stream = req.get("stream").and_then(Value::as_bool).unwrap_or(false);
    let mut body = Map::new();
    body.insert("model".into(), json!(model));
    body.insert("messages".into(), Value::Array(messages));
    body.insert("stream".into(), json!(stream));
    if stream {
        body.insert("stream_options".into(), json!({ "include_usage": true }));
    }
    if !functions.is_empty() {
        body.insert("tools".into(), Value::Array(functions));
        if let Some(choice) = req.get("tool_choice").filter(|v| !v.is_null()) {
            let (c, parallel) = tool_choice(choice)?;
            body.insert("tool_choice".into(), c);
            if !parallel {
                body.insert("parallel_tool_calls".into(), json!(false));
            }
        }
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
    // Structured outputs: `output_format` (and its later home,
    // `output_config.format`) with a JSON schema, enforced by the engine's
    // grammar.
    let format = req
        .get("output_format")
        .or_else(|| req.pointer("/output_config/format"))
        .filter(|v| !v.is_null());
    if let Some(f) = format {
        match (str_field(f, "type"), f.get("schema")) {
            (Some("json_schema"), Some(schema)) if schema.is_object() => {
                body.insert(
                    "response_format".into(),
                    json!({ "type": "json_schema", "json_schema": { "name": "resposta", "schema": schema } }),
                );
            }
            _ => {
                return Err(
                    "\"output_format\" deve ser { \"type\": \"json_schema\", \"schema\": {...} }"
                        .into(),
                )
            }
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
        // What newer clients send: the model decides whether to think, so
        // the switch stays as the template has it.
        Some("adaptive") => true,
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
        "tool_calls" => "tool_use",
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

/// A tool call's id, or one made up (Anthropic's form) when the engine
/// gave none.
fn tool_id(id: Option<&str>, index: usize) -> String {
    match id.filter(|i| !i.is_empty()) {
        Some(i) => i.to_string(),
        None => format!("toolu_{index:02}{}", chrono::Utc::now().timestamp_millis()),
    }
}

/// A whole (non-streamed) llama-server answer as one Anthropic message.
/// `Err` when a tool call's arguments are not a JSON object.
pub fn whole(model: &str, id: &str, resp: &Value, thinking: bool) -> Result<Value, String> {
    let choice = resp.pointer("/choices/0").cloned().unwrap_or_default();
    let msg = choice.get("message").cloned().unwrap_or_default();
    let mut content = Vec::new();
    if thinking {
        if let Some(t) = str_field(&msg, "reasoning_content").filter(|t| !t.is_empty()) {
            content.push(json!({ "type": "thinking", "thinking": t, "signature": "" }));
        }
    }
    let text = str_field(&msg, "content").unwrap_or("");
    let mut finish = str_field(&choice, "finish_reason").unwrap_or("stop");
    let mut calls = Vec::new();
    for c in msg
        .get("tool_calls")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
    {
        let field = |p: &str| c.pointer(p).and_then(Value::as_str).unwrap_or("");
        let name = field("/function/name");
        let args = field("/function/arguments");
        match call_arguments(args) {
            // Cut before its first argument, it reads as a call without any.
            Some(_) if finish == "length" && args.trim().is_empty() => {}
            Some(input) => calls.push((str_field(c, "id"), name, input)),
            // Cut by `max_tokens`, and the stop reason says so.
            None if finish == "length" => {}
            None => return Err(bad_arguments(name)),
        }
    }
    if !text.is_empty() || (content.is_empty() && calls.is_empty()) {
        content.push(json!({ "type": "text", "text": text }));
    }
    if !calls.is_empty() && finish != "length" {
        finish = "tool_calls";
    }
    for (i, (call_id, name, input)) in calls.into_iter().enumerate() {
        content.push(json!({
            "type": "tool_use",
            "id": tool_id(call_id, i),
            "name": name,
            "input": input,
        }));
    }
    let (input, output) = tokens(resp);
    Ok(json!({
        "id": id,
        "type": "message",
        "role": "assistant",
        "model": model,
        "content": content,
        "stop_reason": stop_reason(finish),
        "stop_sequence": null,
        "usage": { "input_tokens": input.unwrap_or(0), "output_tokens": output.unwrap_or(0) },
    }))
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
    /// A tool call: the engine's index of the call.
    Tool(u64),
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
    /// Tool calls streamed so far.
    tools: usize,
    /// Name and arguments of the call being streamed.
    call: (String, String),
    /// A call whose arguments turned out not to be JSON.
    broken: Option<String>,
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
            tools: 0,
            call: Default::default(),
            broken: None,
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
        if let Some(open) = self.open.take() {
            if matches!(open, Block::Tool(_)) {
                let (name, args) = std::mem::take(&mut self.call);
                if call_arguments(&args).is_none() {
                    self.broken.get_or_insert(name);
                }
            }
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
            // Opened by `tool_call` with its id and name.
            Block::Tool(_) => return,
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
            for call in delta
                .get("tool_calls")
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
            {
                self.tool_call(call, &mut out);
            }
            if let Some(r) = str_field(c, "finish_reason") {
                self.stop_reason = stop_reason(r);
            }
            if self.tools > 0 && self.stop_reason == "end_turn" {
                self.stop_reason = "tool_use";
            }
        }
        out
    }

    /// A streamed piece of a tool call: the first one (with the name) opens
    /// a `tool_use` block, the arguments follow as `input_json_delta`.
    fn tool_call(&mut self, call: &Value, out: &mut Vec<Event>) {
        let index = call.get("index").and_then(Value::as_u64).unwrap_or(0);
        if self.open != Some(Block::Tool(index)) {
            self.close(out);
            let id = tool_id(str_field(call, "id"), self.tools);
            let name = call
                .pointer("/function/name")
                .and_then(Value::as_str)
                .unwrap_or("");
            out.push((
                "content_block_start",
                json!({ "type": "content_block_start", "index": self.next,
                    "content_block": { "type": "tool_use", "id": id, "name": name, "input": {} } }),
            ));
            self.open = Some(Block::Tool(index));
            self.call = (name.to_string(), String::new());
            self.next += 1;
            self.tools += 1;
        }
        let args = call
            .pointer("/function/arguments")
            .and_then(Value::as_str)
            .unwrap_or("");
        if !args.is_empty() {
            self.call.1.push_str(args);
            out.push(self.delta(json!({ "type": "input_json_delta", "partial_json": args })));
        }
    }

    /// Closes the open block, then `message_delta` and `message_stop`.
    /// `Err` when a tool call's arguments were not JSON (unless
    /// `max_tokens` cut them, which the stop reason tells).
    pub fn finish(&mut self) -> Result<Vec<Event>, String> {
        let mut out = Vec::new();
        if self.next == 0 {
            // An empty answer still has one (empty) text block.
            self.ensure(Block::Text, &mut out);
        }
        self.close(&mut out);
        if let Some(name) = self.broken.take() {
            if self.stop_reason != "max_tokens" {
                return Err(bad_arguments(&name));
            }
        }
        out.push((
            "message_delta",
            json!({ "type": "message_delta",
                "delta": { "stop_reason": self.stop_reason, "stop_sequence": null },
                "usage": { "input_tokens": self.input_tokens, "output_tokens": self.output_tokens } }),
        ));
        out.push(("message_stop", json!({ "type": "message_stop" })));
        Ok(out)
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
    fn bad_fields_are_refused() {
        let base = json!({ "model": "m", "max_tokens": 5, "messages": [{ "role": "user", "content": "oi" }] });
        for (k, v) in [
            ("max_tokens", json!(0)),
            ("temperature", json!("quente")),
            ("stop_sequences", json!("FIM")),
            ("system", json!(5)),
            ("tools", json!("x")),
            ("tools", json!([{ "input_schema": {} }])),
        ] {
            let mut r = base.clone();
            r[k] = v;
            assert!(request(&r).is_err(), "{k}");
        }
        let mut r = base.clone();
        r["messages"] = json!([{ "role": "user", "content": [{ "type": "image", "source": { "type": "url", "url": "https://x" } }] }]);
        assert!(request(&r).unwrap_err().contains("base64"));
        // A tool_use only comes from the assistant.
        let mut r = base.clone();
        r["messages"] = json!([{ "role": "user", "content": [{ "type": "tool_use", "id": "a", "name": "b", "input": {} }] }]);
        assert!(request(&r).is_err());
        assert!(request(&json!({ "model": "m", "messages": [] })).is_err());
        assert!(request(&json!({ "messages": [{ "role": "user", "content": "oi" }] })).is_err());
    }

    #[test]
    fn tools_and_tool_turns_become_openai_functions() {
        let t = request(&json!({
            "model": "m", "max_tokens": 100,
            "tools": [
                { "name": "Read", "description": "Lê um arquivo",
                  "input_schema": { "type": "object", "properties": { "path": { "type": "string" } } },
                  "cache_control": { "type": "ephemeral" } },
                { "type": "web_search_20250305", "name": "web_search", "max_uses": 3 }
            ],
            "tool_choice": { "type": "any", "disable_parallel_tool_use": true },
            "messages": [
                { "role": "user", "content": "leia a.txt" },
                { "role": "assistant", "content": [
                    { "type": "text", "text": "Vou ler." },
                    { "type": "tool_use", "id": "toolu_1", "name": "Read", "input": { "path": "a.txt" } }
                ]},
                { "role": "user", "content": [
                    { "type": "tool_result", "tool_use_id": "toolu_1", "content": [{ "type": "text", "text": "olá" }] },
                    { "type": "text", "text": "e agora?" }
                ]},
                { "role": "assistant", "content": [
                    { "type": "tool_use", "id": "toolu_2", "name": "Read", "input": { "path": "b.txt" } }
                ]},
                { "role": "user", "content": [
                    { "type": "tool_result", "tool_use_id": "toolu_2", "content": "não existe", "is_error": true }
                ]}
            ]
        }))
        .unwrap();
        let b = &t.body;
        // The server tool (web search) runs at Anthropic: left out.
        assert_eq!(b["tools"].as_array().map(Vec::len), Some(1));
        assert_eq!(b["tools"][0]["function"]["name"], "Read");
        assert_eq!(b["tools"][0]["function"]["parameters"]["type"], "object");
        assert_eq!(b["tool_choice"], "required");
        assert_eq!(b["parallel_tool_calls"], false);
        let m = b["messages"].as_array().unwrap();
        assert_eq!(m[1]["role"], "assistant");
        assert_eq!(m[1]["content"], "Vou ler.");
        assert_eq!(m[1]["tool_calls"][0]["id"], "toolu_1");
        assert_eq!(
            m[1]["tool_calls"][0]["function"]["arguments"],
            r#"{"path":"a.txt"}"#
        );
        assert_eq!(
            m[2],
            json!({ "role": "tool", "tool_call_id": "toolu_1", "content": "olá" })
        );
        assert_eq!(m[3], json!({ "role": "user", "content": "e agora?" }));
        assert_eq!(m[4]["content"], Value::Null);
        assert_eq!(m[5]["content"], "Erro: não existe");
        assert_eq!(m.len(), 6);

        let named = request(
            &json!({ "model": "m", "tools": [{ "name": "x", "input_schema": {} }],
            "tool_choice": { "type": "tool", "name": "x" },
            "messages": [{ "role": "user", "content": "oi" }] }),
        )
        .unwrap();
        assert_eq!(named.body["tool_choice"]["function"]["name"], "x");
        assert!(named.body.get("parallel_tool_calls").is_none());
    }

    #[test]
    fn tool_calls_come_back_as_tool_use_blocks() {
        let resp = json!({ "choices": [{ "finish_reason": "tool_calls", "message": {
            "content": "",
            "tool_calls": [
                { "id": "call_9", "type": "function", "function": { "name": "Read", "arguments": "{\"path\":\"a.txt\"}" } },
                { "type": "function", "function": { "name": "Bash", "arguments": "" } }
            ] } }] });
        let m = whole("m", "msg_1", &resp, false).unwrap();
        assert_eq!(m["stop_reason"], "tool_use");
        assert_eq!(
            m["content"][0],
            json!({ "type": "tool_use", "id": "call_9", "name": "Read", "input": { "path": "a.txt" } })
        );
        assert!(m["content"][1]["id"]
            .as_str()
            .unwrap()
            .starts_with("toolu_"));
        assert_eq!(m["content"][1]["input"], json!({}));
        assert_eq!(m["content"].as_array().map(Vec::len), Some(2));
    }

    #[test]
    fn broken_arguments_are_an_error_unless_max_tokens_cut_them() {
        let whole_with = |finish: &str, args: &str| {
            let resp = json!({ "choices": [{ "finish_reason": finish, "message": { "content": "Vou ver.",
                "tool_calls": [{ "id": "c", "function": { "name": "Bash", "arguments": args } }] } }] });
            whole("m", "msg_1", &resp, false)
        };
        let half = "{\"cmd\":";
        assert!(whole_with("tool_calls", half).unwrap_err().contains("Bash"));
        // Cut in the middle of the arguments, or before the first one.
        for args in [half, ""] {
            let m = whole_with("length", args).unwrap();
            assert_eq!(m["stop_reason"], "max_tokens");
            assert_eq!(m["content"].as_array().map(Vec::len), Some(1));
        }

        let streamed = |finish: &str| {
            let mut s = StreamTranslator::new("m", "msg_1", false);
            s.chunk(
                &json!({ "choices": [{ "delta": { "tool_calls": [{ "index": 0, "id": "c",
                "function": { "name": "Bash", "arguments": "{\"cmd\":" } }] } }] }),
            );
            s.chunk(&json!({ "choices": [{ "delta": {}, "finish_reason": finish }] }));
            s.finish()
        };
        assert!(streamed("tool_calls").unwrap_err().contains("Bash"));
        let end = streamed("length").unwrap();
        assert_eq!(end[1].1["delta"]["stop_reason"], "max_tokens");
        assert_eq!(end[2].0, "message_stop");
    }

    #[test]
    fn streamed_tool_calls_become_input_json_deltas() {
        let mut s = StreamTranslator::new("m", "msg_3", false);
        let mut ev = Vec::new();
        ev.extend(s.chunk(&json!({ "choices": [{ "delta": { "content": "Vou ler." } }] })));
        ev.extend(s.chunk(&json!({ "choices": [{ "delta": { "tool_calls": [
            { "index": 0, "id": "call_1", "type": "function", "function": { "name": "Read", "arguments": "" } }] } }] })));
        ev.extend(s.chunk(&json!({ "choices": [{ "delta": { "tool_calls": [
            { "index": 0, "function": { "arguments": "{\"path\":" } }] } }] })));
        ev.extend(s.chunk(&json!({ "choices": [{ "delta": { "tool_calls": [
            { "index": 0, "function": { "arguments": "\"a.txt\"}" } }] } }] })));
        ev.extend(s.chunk(&json!({ "choices": [{ "delta": { "tool_calls": [
            { "index": 1, "id": "call_2", "function": { "name": "Bash", "arguments": "{}" } }] } }] })));
        ev.extend(s.chunk(&json!({ "choices": [{ "delta": {}, "finish_reason": "tool_calls" }] })));
        ev.extend(s.finish().unwrap());
        let names: Vec<&str> = ev.iter().map(|e| e.0).collect();
        assert_eq!(
            names,
            [
                "content_block_start",
                "content_block_delta",
                "content_block_stop",
                "content_block_start",
                "content_block_delta",
                "content_block_delta",
                "content_block_stop",
                "content_block_start",
                "content_block_delta",
                "content_block_stop",
                "message_delta",
                "message_stop"
            ]
        );
        assert_eq!(
            ev[3].1["content_block"],
            json!({ "type": "tool_use", "id": "call_1", "name": "Read", "input": {} })
        );
        assert_eq!(ev[3].1["index"], 1);
        assert_eq!(
            ev[4].1["delta"],
            json!({ "type": "input_json_delta", "partial_json": "{\"path\":" })
        );
        assert_eq!(ev[7].1["index"], 2);
        assert_eq!(ev[10].1["delta"]["stop_reason"], "tool_use");
    }

    #[test]
    fn json_schemas_become_the_engines_response_format() {
        let schema = json!({ "type": "object", "properties": { "nome": { "type": "string" } }, "required": ["nome"] });
        for key in ["output_format", "output_config"] {
            let mut r = json!({ "model": "m", "max_tokens": 50, "messages": [{ "role": "user", "content": "oi" }] });
            let f = json!({ "type": "json_schema", "schema": schema });
            if key == "output_format" {
                r["output_format"] = f;
            } else {
                r["output_config"] = json!({ "format": f });
            }
            let t = request(&r).unwrap();
            assert_eq!(t.body["response_format"]["type"], "json_schema");
            assert_eq!(t.body["response_format"]["json_schema"]["schema"], schema);
        }
        let r = json!({ "model": "m", "output_format": { "type": "json" },
            "messages": [{ "role": "user", "content": "oi" }] });
        assert!(request(&r).is_err());
    }

    #[test]
    fn thinking_turns_the_template_switch() {
        let t = request(&json!({ "model": "m", "stream": true, "thinking": { "type": "enabled", "budget_tokens": 1024 },
            "messages": [{ "role": "user", "content": "oi" }] }))
        .unwrap();
        assert!(t.thinking && t.stream);
        assert_eq!(t.body["chat_template_kwargs"]["enable_thinking"], true);
        assert_eq!(t.body["stream_options"]["include_usage"], true);
        let t = request(&json!({ "model": "m", "thinking": { "type": "adaptive" },
            "messages": [{ "role": "user", "content": "oi" }] }))
        .unwrap();
        assert!(t.thinking);
        assert!(t.body.get("chat_template_kwargs").is_none());
    }

    #[test]
    fn whole_answers_have_blocks_stop_reason_and_usage() {
        let resp = json!({
            "choices": [{ "message": { "content": "391", "reasoning_content": "17*23" }, "finish_reason": "length" }],
            "usage": { "prompt_tokens": 9, "completion_tokens": 2 }
        });
        let m = whole("gemma3-12b", "msg_1", &resp, false).unwrap();
        assert_eq!(m["type"], "message");
        assert_eq!(m["content"], json!([{ "type": "text", "text": "391" }]));
        assert_eq!(m["stop_reason"], "max_tokens");
        assert_eq!(m["usage"], json!({ "input_tokens": 9, "output_tokens": 2 }));
        let m = whole("gemma3-12b", "msg_1", &resp, true).unwrap();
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
        ev.extend(s.finish().unwrap());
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
        let names: Vec<&str> = s.finish().unwrap().iter().map(|e| e.0).collect();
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
