//! OpenAI's Responses API (`/v1/responses`) on top of llama-server's chat
//! completions. Codex speaks only this API since it dropped Chat
//! Completions for custom providers, so this is what runs Codex on a
//! local model.
//!
//! Requests: `instructions` and the `input` items (`message`,
//! `function_call`, `function_call_output`) become chat messages; function
//! tools become chat tools. Tools a local model cannot use are left out:
//! namespaces (MCP and connected apps, megabytes of definitions), web
//! search, and other hosted tools. `text.format` with a JSON schema becomes
//! `response_format`. Answers come back as a `response` object, or as the
//! Responses API's SSE events with `stream: true`.

use crate::ollama::{effort, thinking_kwargs};
use serde_json::{json, Map, Value};

/// A Responses request turned into a llama-server chat request.
#[derive(Debug, Clone, PartialEq)]
pub struct Translated {
    pub model: String,
    pub stream: bool,
    pub body: Value,
}

fn str_field<'a>(v: &'a Value, key: &str) -> Option<&'a str> {
    v.get(key).and_then(Value::as_str)
}

/// A message's content (a string or a list of parts) as chat content.
fn content(c: &Value) -> Result<Value, String> {
    let parts = match c {
        Value::String(s) => return Ok(json!(s)),
        Value::Array(parts) => parts,
        Value::Null => return Ok(json!("")),
        _ => return Err("\"content\" deve ser texto ou lista de partes".into()),
    };
    let mut out = Vec::new();
    for p in parts {
        match str_field(p, "type") {
            Some("input_text" | "output_text" | "text") => {
                out.push(json!({ "type": "text", "text": str_field(p, "text").unwrap_or("") }))
            }
            Some("refusal") => {
                out.push(json!({ "type": "text", "text": str_field(p, "refusal").unwrap_or("") }))
            }
            Some("input_image") => {
                let url = str_field(p, "image_url")
                    .or_else(|| p.pointer("/image_url/url").and_then(Value::as_str))
                    .unwrap_or("");
                if !url.starts_with("data:") {
                    return Err(
                        "imagens só em base64 (data:...); envie o arquivo, não o endereço".into(),
                    );
                }
                out.push(json!({ "type": "image_url", "image_url": { "url": url } }));
            }
            Some("input_file") => {
                return Err("arquivos (input_file) não são suportados; envie o texto".into())
            }
            Some(other) => return Err(format!("parte \"{other}\" não suportada")),
            None => return Err("parte sem \"type\"".into()),
        }
    }
    if out.iter().all(|p| p["type"] == "text") {
        let text: Vec<&str> = out
            .iter()
            .filter_map(|p| p.get("text").and_then(Value::as_str))
            .collect();
        Ok(json!(text.join("\n\n")))
    } else {
        Ok(Value::Array(out))
    }
}

/// A function call's output (a string or a list of parts) as text.
fn output_text(o: &Value) -> String {
    match o {
        Value::String(s) => s.clone(),
        Value::Array(parts) => parts
            .iter()
            .filter_map(|p| str_field(p, "text"))
            .collect::<Vec<_>>()
            .join("\n\n"),
        Value::Null => String::new(),
        other => other.to_string(),
    }
}

/// The `input` items as chat messages. Consecutive function calls (and the
/// assistant text before them) make one assistant message with
/// `tool_calls`, as chat templates expect.
fn messages(input: &Value) -> Result<Vec<Value>, String> {
    let items = match input {
        Value::String(s) => return Ok(vec![json!({ "role": "user", "content": s })]),
        Value::Array(items) => items,
        _ => return Err("\"input\" deve ser texto ou lista de itens".into()),
    };
    let mut out: Vec<Value> = Vec::new();
    for item in items {
        let kind = str_field(item, "type").unwrap_or("message");
        match kind {
            "message" => {
                let role = match str_field(item, "role") {
                    Some("developer" | "system") => "system",
                    Some("user") => "user",
                    Some("assistant") => "assistant",
                    other => return Err(format!("papel \"{}\" inválido", other.unwrap_or("?"))),
                };
                out.push(json!({ "role": role,
                    "content": content(item.get("content").unwrap_or(&Value::Null))? }));
            }
            "function_call" => {
                let call_id = str_field(item, "call_id").ok_or("function_call sem \"call_id\"")?;
                let name = str_field(item, "name").ok_or("function_call sem \"name\"")?;
                let call = json!({ "id": call_id, "type": "function", "function": {
                    "name": name, "arguments": str_field(item, "arguments").unwrap_or("{}") } });
                // Joins the assistant message right before (its text or
                // its other calls).
                match out.last_mut() {
                    Some(last) if last["role"] == "assistant" => {
                        if let Some(calls) =
                            last.get_mut("tool_calls").and_then(Value::as_array_mut)
                        {
                            calls.push(call);
                        } else {
                            last["tool_calls"] = json!([call]);
                        }
                    }
                    _ => out.push(
                        json!({ "role": "assistant", "content": null, "tool_calls": [call] }),
                    ),
                }
            }
            "function_call_output" => {
                let call_id =
                    str_field(item, "call_id").ok_or("function_call_output sem \"call_id\"")?;
                out.push(json!({ "role": "tool", "tool_call_id": call_id,
                    "content": output_text(item.get("output").unwrap_or(&Value::Null)) }));
            }
            // Earlier reasoning stays out (as with the other APIs).
            "reasoning" => {}
            other => return Err(format!("item \"{other}\" não suportado")),
        }
    }
    // Several system messages (Codex sends two) become one, first: some
    // chat templates accept only one, at the start.
    let (system, rest): (Vec<Value>, Vec<Value>) =
        out.into_iter().partition(|m| m["role"] == "system");
    let mut merged = Vec::new();
    if !system.is_empty() {
        let text: Vec<String> = system
            .iter()
            .map(|m| match &m["content"] {
                Value::String(s) => s.clone(),
                other => output_text(other),
            })
            .collect();
        merged.push(json!({ "role": "system", "content": text.join("\n\n") }));
    }
    merged.extend(rest);
    Ok(merged)
}

/// Function tools as chat tools; the rest is left out (see the module).
fn tools(list: &[Value]) -> Vec<Value> {
    list.iter()
        .filter(|t| str_field(t, "type") == Some("function"))
        .filter_map(|t| {
            let name = str_field(t, "name").filter(|n| !n.is_empty())?;
            let mut f = json!({ "name": name,
                "parameters": t.get("parameters").cloned().unwrap_or_else(|| json!({ "type": "object" })) });
            if let Some(d) = str_field(t, "description") {
                f["description"] = json!(d);
            }
            Some(json!({ "type": "function", "function": f }))
        })
        .collect()
}

pub fn request(req: &Value) -> Result<Translated, String> {
    let model = str_field(req, "model")
        .filter(|m| !m.trim().is_empty())
        .map(str::to_string)
        .ok_or_else(|| "o campo \"model\" é obrigatório".to_string())?;
    let mut msgs = messages(req.get("input").unwrap_or(&Value::Null))?;
    if let Some(i) = str_field(req, "instructions").filter(|i| !i.trim().is_empty()) {
        match msgs.first_mut() {
            Some(first) if first["role"] == "system" => {
                let rest = first["content"].as_str().unwrap_or("").to_string();
                first["content"] = json!(format!("{i}\n\n{rest}"));
            }
            _ => msgs.insert(0, json!({ "role": "system", "content": i })),
        }
    }
    if !msgs.iter().any(|m| m["role"] != "system") {
        return Err("\"input\" não tem mensagens".into());
    }
    let stream = req.get("stream").and_then(Value::as_bool).unwrap_or(false);
    let mut body = Map::new();
    body.insert("model".into(), json!(model));
    body.insert("messages".into(), Value::Array(msgs));
    body.insert("stream".into(), json!(stream));
    if stream {
        body.insert("stream_options".into(), json!({ "include_usage": true }));
    }
    let functions = req
        .get("tools")
        .and_then(Value::as_array)
        .map(|t| tools(t))
        .unwrap_or_default();
    if !functions.is_empty() {
        body.insert("tools".into(), Value::Array(functions));
        match req.get("tool_choice") {
            Some(Value::String(c)) if matches!(c.as_str(), "auto" | "none" | "required") => {
                body.insert("tool_choice".into(), json!(c));
            }
            Some(c @ Value::Object(_)) if str_field(c, "type") == Some("function") => {
                let name = str_field(c, "name").unwrap_or("");
                body.insert(
                    "tool_choice".into(),
                    json!({ "type": "function", "function": { "name": name } }),
                );
            }
            _ => {}
        }
        if let Some(p) = req.get("parallel_tool_calls").and_then(Value::as_bool) {
            body.insert("parallel_tool_calls".into(), json!(p));
        }
    }
    if let Some(v) = req.get("max_output_tokens").filter(|v| !v.is_null()) {
        match v.as_u64() {
            Some(n) if n >= 1 => {
                body.insert("max_tokens".into(), json!(n));
            }
            _ => return Err("\"max_output_tokens\" deve ser um inteiro maior que zero".into()),
        }
    }
    for key in ["temperature", "top_p"] {
        if let Some(v) = req.get(key).filter(|v| !v.is_null()) {
            if !v.is_number() {
                return Err(format!("\"{key}\" deve ser um número"));
            }
            body.insert(key.into(), v.clone());
        }
    }
    match req.pointer("/text/format") {
        Some(f) if str_field(f, "type") == Some("json_schema") => {
            let schema = f.get("schema").cloned().unwrap_or_else(|| json!({}));
            body.insert(
                "response_format".into(),
                json!({ "type": "json_schema", "json_schema": {
                    "name": str_field(f, "name").unwrap_or("resposta"), "schema": schema } }),
            );
        }
        Some(f) if str_field(f, "type") == Some("json_object") => {
            body.insert("response_format".into(), json!({ "type": "json_object" }));
        }
        _ => {}
    }
    // "Raciocínio mínimo": the model's thinking switch off, where it has
    // one. The other levels go to the template as it names them.
    match req.pointer("/reasoning/effort").and_then(Value::as_str) {
        Some("none" | "minimal") => {
            body.insert(
                "chat_template_kwargs".into(),
                json!({ "enable_thinking": false }),
            );
        }
        Some(level) => {
            if let Some(level) = effort(level) {
                body.insert("chat_template_kwargs".into(), thinking_kwargs(level));
            }
        }
        None => {}
    }
    Ok(Translated {
        model,
        stream,
        body: Value::Object(body),
    })
}

fn now() -> i64 {
    chrono::Utc::now().timestamp()
}

/// Token counts, from `usage` or from llama-server's `timings`.
#[derive(Debug, Clone, Copy, Default)]
struct Usage {
    input: u64,
    /// Part of `input` the engine still had from the last request.
    cached: u64,
    output: u64,
    /// Part of `output` spent thinking.
    reasoning: u64,
}

impl Usage {
    /// Keeps what a chunk says and what earlier ones said.
    fn read(&mut self, v: &Value) {
        let any = |paths: &[&str]| {
            let n = paths.iter().find_map(|p| v.pointer(p)?.as_u64());
            n.filter(|n| *n > 0)
        };
        for (field, paths) in [
            (
                &mut self.input,
                ["/usage/prompt_tokens", "/timings/prompt_n"].as_slice(),
            ),
            (
                &mut self.output,
                &["/usage/completion_tokens", "/timings/predicted_n"],
            ),
            (
                &mut self.cached,
                &["/usage/prompt_tokens_details/cached_tokens"],
            ),
            (
                &mut self.reasoning,
                &["/usage/completion_tokens_details/reasoning_tokens"],
            ),
        ] {
            if let Some(n) = any(paths) {
                *field = n;
            }
        }
    }

    fn json(self) -> Value {
        json!({ "input_tokens": self.input, "output_tokens": self.output,
            "total_tokens": self.input + self.output,
            "input_tokens_details": { "cached_tokens": self.cached },
            "output_tokens_details": { "reasoning_tokens": self.reasoning } })
    }
}

/// The model's reasoning as it is (`summary` is for hosted models, which
/// hide it).
fn reasoning_item(id: &str, text: &str) -> Value {
    json!({ "type": "reasoning", "id": id, "summary": [],
        "content": [{ "type": "reasoning_text", "text": text }] })
}

/// The reasoning in a message or a delta.
fn reasoning_of(v: &Value) -> &str {
    str_field(v, "reasoning_content")
        .or_else(|| str_field(v, "reasoning"))
        .unwrap_or("")
}

fn message_item(id: &str, text: &str, status: &str) -> Value {
    json!({ "type": "message", "id": id, "status": status, "role": "assistant",
        "content": [{ "type": "output_text", "text": text, "annotations": [] }] })
}

fn call_item(id: &str, call_id: &str, name: &str, args: &str, status: &str) -> Value {
    json!({ "type": "function_call", "id": id, "call_id": call_id, "name": name,
        "arguments": args, "status": status })
}

/// The `response` object.
fn response(
    id: &str,
    model: &str,
    status: &str,
    output: Vec<Value>,
    usage: Option<Value>,
) -> Value {
    let mut r = json!({ "id": id, "object": "response", "created_at": now(), "status": status,
        "model": model, "output": output, "usage": usage, "error": null,
        "incomplete_details": null, "parallel_tool_calls": true, "tool_choice": "auto", "tools": [] });
    if status == "incomplete" {
        r["incomplete_details"] = json!({ "reason": "max_output_tokens" });
    }
    r
}

/// A whole llama-server answer as a `response`.
pub fn whole(model: &str, id: &str, resp: &Value) -> Value {
    let choice = resp.pointer("/choices/0").cloned().unwrap_or_default();
    let msg = choice.get("message").cloned().unwrap_or_default();
    let mut output = Vec::new();
    let reasoning = reasoning_of(&msg);
    if !reasoning.is_empty() {
        output.push(reasoning_item(&format!("rs_{id}"), reasoning));
    }
    let status = if str_field(&choice, "finish_reason") == Some("length") {
        "incomplete"
    } else {
        "completed"
    };
    let text = str_field(&msg, "content").unwrap_or("");
    let calls = msg
        .get("tool_calls")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    if !text.is_empty() || calls.is_empty() {
        output.push(message_item(&format!("msg_{id}"), text, "completed"));
    }
    for (i, c) in calls.iter().enumerate() {
        let call_id = str_field(c, "id")
            .filter(|s| !s.is_empty())
            .map_or_else(|| format!("call_{id}_{i}"), str::to_string);
        output.push(call_item(
            &format!("fc_{id}_{i}"),
            &call_id,
            c.pointer("/function/name")
                .and_then(Value::as_str)
                .unwrap_or(""),
            c.pointer("/function/arguments")
                .and_then(Value::as_str)
                .unwrap_or("{}"),
            "completed",
        ));
    }
    // The limit cuts the last item (reasoning has no status).
    if let Some(last) = output.last_mut().filter(|i| i["type"] != "reasoning") {
        last["status"] = json!(status);
    }
    let mut usage = Usage::default();
    usage.read(resp);
    response(
        &format!("resp_{id}"),
        model,
        status,
        output,
        Some(usage.json()),
    )
}

/// One SSE event: its name and its data.
pub type Event = (&'static str, Value);

/// `event: <name>` + `data: <json>`, with the event's sequence number.
pub fn sse(event: &Event) -> String {
    format!("event: {}\ndata: {}\n\n", event.0, event.1)
}

/// What is being streamed right now.
#[derive(Debug, Clone, PartialEq)]
enum Open {
    Reasoning {
        item: String,
        text: String,
    },
    Text {
        item: String,
        text: String,
    },
    Call {
        engine_index: u64,
        item: String,
        call_id: String,
        name: String,
        args: String,
    },
}

/// Builds the Responses API's stream events from llama-server's chunks.
pub struct StreamTranslator {
    model: String,
    id: String,
    seq: u64,
    open: Option<Open>,
    done: Vec<Value>,
    calls: usize,
    status: &'static str,
    usage: Usage,
}

impl StreamTranslator {
    pub fn new(model: impl Into<String>, id: impl Into<String>) -> Self {
        Self {
            model: model.into(),
            id: id.into(),
            seq: 0,
            open: None,
            done: Vec::new(),
            calls: 0,
            status: "completed",
            usage: Usage::default(),
        }
    }

    fn resp_id(&self) -> String {
        format!("resp_{}", self.id)
    }

    fn event(&mut self, name: &'static str, mut data: Value) -> Event {
        data["type"] = json!(name);
        data["sequence_number"] = json!(self.seq);
        self.seq += 1;
        (name, data)
    }

    /// `response.created` and `response.in_progress`.
    pub fn start(&mut self) -> Vec<Event> {
        let r = response(&self.resp_id(), &self.model, "in_progress", vec![], None);
        vec![
            self.event("response.created", json!({ "response": r })),
            self.in_progress(),
        ]
    }

    /// `response.in_progress`: also what keeps the connection alive, as
    /// Codex measures silence between events and does not count comments.
    pub fn in_progress(&mut self) -> Event {
        let r = response(&self.resp_id(), &self.model, "in_progress", vec![], None);
        self.event("response.in_progress", json!({ "response": r }))
    }

    /// Ends the open item. The token limit cuts the last one: it is then
    /// `incomplete`, as a client must not run half a call.
    fn close(&mut self, out: &mut Vec<Event>) {
        let index = self.done.len();
        match self.open.take() {
            Some(Open::Reasoning { item, text }) => {
                let e = self.event(
                    "response.reasoning_text.done",
                    json!({ "item_id": item,
                    "output_index": index, "content_index": 0, "text": text }),
                );
                out.push(e);
                let part = json!({ "type": "reasoning_text", "text": text });
                let e = self.event(
                    "response.content_part.done",
                    json!({ "item_id": item,
                    "output_index": index, "content_index": 0, "part": part }),
                );
                out.push(e);
                let full = reasoning_item(&item, &text);
                let e = self.event(
                    "response.output_item.done",
                    json!({ "output_index": index, "item": full }),
                );
                out.push(e);
                self.done.push(full);
            }
            Some(Open::Text { item, text }) => {
                let part = json!({ "type": "output_text", "text": text, "annotations": [] });
                let e = self.event(
                    "response.output_text.done",
                    json!({ "item_id": item,
                    "output_index": index, "content_index": 0, "text": text }),
                );
                out.push(e);
                let e = self.event(
                    "response.content_part.done",
                    json!({ "item_id": item,
                    "output_index": index, "content_index": 0, "part": part }),
                );
                out.push(e);
                let full = message_item(&item, &text, self.status);
                let e = self.event(
                    "response.output_item.done",
                    json!({ "output_index": index, "item": full }),
                );
                out.push(e);
                self.done.push(full);
            }
            Some(Open::Call {
                item,
                call_id,
                name,
                args,
                ..
            }) => {
                let e = self.event(
                    "response.function_call_arguments.done",
                    json!({ "item_id": item,
                    "output_index": index, "arguments": args }),
                );
                out.push(e);
                let full = call_item(&item, &call_id, &name, &args, self.status);
                let e = self.event(
                    "response.output_item.done",
                    json!({ "output_index": index, "item": full }),
                );
                out.push(e);
                self.done.push(full);
            }
            None => {}
        }
    }

    fn reasoning(&mut self, delta: &str, out: &mut Vec<Event>) {
        if !matches!(self.open, Some(Open::Reasoning { .. })) {
            self.close(out);
            let index = self.done.len();
            let item = format!("rs_{}_{index}", self.id);
            let e = self.event(
                "response.output_item.added",
                json!({ "output_index": index,
                "item": { "type": "reasoning", "id": item, "summary": [], "content": [] } }),
            );
            out.push(e);
            // OpenAI's JS SDK adds the text to this part, and throws when
            // it was not announced.
            let e = self.event(
                "response.content_part.added",
                json!({ "item_id": item,
                "output_index": index, "content_index": 0,
                "part": { "type": "reasoning_text", "text": "" } }),
            );
            out.push(e);
            self.open = Some(Open::Reasoning {
                item,
                text: String::new(),
            });
        }
        let index = self.done.len();
        if let Some(Open::Reasoning { item, text }) = &mut self.open {
            text.push_str(delta);
            let item = item.clone();
            let e = self.event(
                "response.reasoning_text.delta",
                json!({ "item_id": item,
                "output_index": index, "content_index": 0, "delta": delta }),
            );
            out.push(e);
        }
    }

    fn text(&mut self, delta: &str, out: &mut Vec<Event>) {
        if !matches!(self.open, Some(Open::Text { .. })) {
            self.close(out);
            let index = self.done.len();
            let item = format!("msg_{}_{index}", self.id);
            let e = self.event("response.output_item.added", json!({ "output_index": index,
                "item": { "type": "message", "id": item, "status": "in_progress", "role": "assistant", "content": [] } }));
            out.push(e);
            let e = self.event(
                "response.content_part.added",
                json!({ "item_id": item,
                "output_index": index, "content_index": 0,
                "part": { "type": "output_text", "text": "", "annotations": [] } }),
            );
            out.push(e);
            self.open = Some(Open::Text {
                item,
                text: String::new(),
            });
        }
        // The open item is the next one of the output.
        let index = self.done.len();
        if let Some(Open::Text { item, text }) = &mut self.open {
            text.push_str(delta);
            let item = item.clone();
            let e = self.event(
                "response.output_text.delta",
                json!({ "item_id": item,
                "output_index": index, "content_index": 0, "delta": delta }),
            );
            out.push(e);
        }
    }

    fn call(&mut self, call: &Value, out: &mut Vec<Event>) {
        let engine_index = call.get("index").and_then(Value::as_u64).unwrap_or(0);
        let same =
            matches!(&self.open, Some(Open::Call { engine_index: i, .. }) if *i == engine_index);
        if !same {
            self.close(out);
            let index = self.done.len();
            let item = format!("fc_{}_{index}", self.id);
            let call_id = str_field(call, "id").filter(|s| !s.is_empty()).map_or_else(
                || format!("call_{}_{}", self.id, self.calls),
                str::to_string,
            );
            let name = call
                .pointer("/function/name")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string();
            let e = self.event(
                "response.output_item.added",
                json!({ "output_index": index,
                "item": call_item(&item, &call_id, &name, "", "in_progress") }),
            );
            out.push(e);
            self.open = Some(Open::Call {
                engine_index,
                item,
                call_id,
                name,
                args: String::new(),
            });
            self.calls += 1;
        }
        let delta = call
            .pointer("/function/arguments")
            .and_then(Value::as_str)
            .unwrap_or("");
        if delta.is_empty() {
            return;
        }
        let index = self.done.len();
        if let Some(Open::Call { item, args, .. }) = &mut self.open {
            args.push_str(delta);
            let item = item.clone();
            let e = self.event(
                "response.function_call_arguments.delta",
                json!({ "item_id": item, "output_index": index, "delta": delta }),
            );
            out.push(e);
        }
    }

    /// Events for one llama-server chunk.
    pub fn chunk(&mut self, chunk: &Value) -> Vec<Event> {
        self.usage.read(chunk);
        let mut out = Vec::new();
        let choices = chunk
            .get("choices")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();
        for c in &choices {
            let delta = c.get("delta").cloned().unwrap_or_default();
            let thought = reasoning_of(&delta);
            if !thought.is_empty() {
                self.reasoning(thought, &mut out);
            }
            if let Some(t) = str_field(&delta, "content").filter(|t| !t.is_empty()) {
                self.text(t, &mut out);
            }
            for call in delta
                .get("tool_calls")
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
            {
                self.call(call, &mut out);
            }
            if str_field(c, "finish_reason") == Some("length") {
                self.status = "incomplete";
            }
        }
        out
    }

    /// Closes the open item, then `response.completed` (or `.incomplete`).
    pub fn finish(&mut self) -> Vec<Event> {
        let mut out = Vec::new();
        let said = matches!(self.open, Some(Open::Text { .. } | Open::Call { .. }))
            || self.done.iter().any(|i| i["type"] != "reasoning");
        if !said {
            // An empty answer still has one (empty) message.
            self.text("", &mut out);
        }
        self.close(&mut out);
        let r = response(
            &self.resp_id(),
            &self.model,
            self.status,
            self.done.clone(),
            Some(self.usage.json()),
        );
        let name = if self.status == "incomplete" {
            "response.incomplete"
        } else {
            "response.completed"
        };
        let e = self.event(name, json!({ "response": r }));
        out.push(e);
        out
    }

    /// `response.failed` with an error code clients know and the message.
    pub fn failed(&mut self, code: &str, message: &str) -> Event {
        let mut r = response(
            &self.resp_id(),
            &self.model,
            "failed",
            self.done.clone(),
            None,
        );
        r["error"] = json!({ "code": code, "message": message });
        self.event("response.failed", json!({ "response": r }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The shape of what Codex sends (trimmed).
    fn codex_like() -> Value {
        json!({
            "model": "qwen3-coder", "stream": true, "tool_choice": "auto", "parallel_tool_calls": true,
            "reasoning": { "effort": "medium", "summary": "auto" }, "store": false,
            "include": ["reasoning.encrypted_content"], "prompt_cache_key": "x",
            "input": [
                { "type": "message", "role": "developer", "content": [{ "type": "input_text", "text": "Você é o Codex." }] },
                { "type": "message", "role": "developer", "content": [{ "type": "input_text", "text": "Skills." }] },
                { "type": "message", "role": "user", "content": [{ "type": "input_text", "text": "liste os arquivos" }] },
                { "type": "reasoning", "id": "rs_1", "summary": [], "encrypted_content": "zzz" },
                { "type": "message", "role": "assistant", "content": [{ "type": "output_text", "text": "Vou listar." }] },
                { "type": "function_call", "call_id": "call_1", "name": "exec_command", "arguments": "{\"cmd\":\"ls\"}" },
                { "type": "function_call", "call_id": "call_2", "name": "exec_command", "arguments": "{\"cmd\":\"pwd\"}" },
                { "type": "function_call_output", "call_id": "call_1", "output": "a.txt" },
                { "type": "function_call_output", "call_id": "call_2", "output": [{ "type": "input_text", "text": "C:/x" }] }
            ],
            "tools": [
                { "type": "function", "name": "exec_command", "description": "Roda um comando",
                  "strict": false, "parameters": { "type": "object", "properties": { "cmd": { "type": "string" } } } },
                { "type": "namespace", "name": "mcp__github", "tools": [{ "type": "function", "name": "x" }] },
                { "type": "web_search" }
            ]
        })
    }

    #[test]
    fn codex_requests_become_chat_requests() {
        let t = request(&codex_like()).unwrap();
        assert!(t.stream);
        let b = &t.body;
        let m = b["messages"].as_array().unwrap();
        // The two developer messages are one system message, first.
        assert_eq!(
            m[0],
            json!({ "role": "system", "content": "Você é o Codex.\n\nSkills." })
        );
        assert_eq!(
            m[1],
            json!({ "role": "user", "content": "liste os arquivos" })
        );
        assert_eq!(m[2]["content"], "Vou listar.");
        assert_eq!(m[2]["tool_calls"].as_array().map(Vec::len), Some(2));
        assert_eq!(
            m[2]["tool_calls"][1]["function"]["arguments"],
            "{\"cmd\":\"pwd\"}"
        );
        assert_eq!(
            m[3],
            json!({ "role": "tool", "tool_call_id": "call_1", "content": "a.txt" })
        );
        assert_eq!(m[4]["content"], "C:/x");
        assert_eq!(m.len(), 5);
        // Only the function tool: namespaces and hosted tools are left out.
        assert_eq!(b["tools"].as_array().map(Vec::len), Some(1));
        assert_eq!(b["tools"][0]["function"]["name"], "exec_command");
        assert_eq!(b["tool_choice"], "auto");
        assert_eq!(b["stream_options"]["include_usage"], true);
    }

    #[test]
    fn instructions_text_formats_and_limits() {
        let t = request(
            &json!({ "model": "m", "instructions": "seja breve", "input": "oi",
            "max_output_tokens": 50, "temperature": 0.1,
            "text": { "format": { "type": "json_schema", "name": "pessoa",
                "schema": { "type": "object", "properties": { "nome": { "type": "string" } } } } },
            "reasoning": { "effort": "minimal" } }),
        )
        .unwrap();
        let b = &t.body;
        assert_eq!(
            b["messages"][0],
            json!({ "role": "system", "content": "seja breve" })
        );
        assert_eq!(b["messages"][1], json!({ "role": "user", "content": "oi" }));
        assert_eq!(b["max_tokens"], 50);
        assert_eq!(b["response_format"]["json_schema"]["name"], "pessoa");
        assert_eq!(b["chat_template_kwargs"]["enable_thinking"], false);
        assert!(!t.stream);
        for bad in [
            json!({ "input": "oi" }),
            json!({ "model": "m", "input": [] }),
            json!({ "model": "m", "input": 5 }),
            json!({ "model": "m", "input": "oi", "max_output_tokens": 0 }),
            json!({ "model": "m", "input": [{ "type": "message", "role": "user",
                "content": [{ "type": "input_image", "image_url": "https://x/y.png" }] }] }),
        ] {
            assert!(request(&bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn whole_answers_are_response_objects() {
        let r = whole(
            "m",
            "abc",
            &json!({ "choices": [{ "finish_reason": "tool_calls", "message": {
            "content": "Vou ver.", "tool_calls": [{ "id": "call_9", "type": "function",
                "function": { "name": "exec_command", "arguments": "{\"cmd\":\"ls\"}" } }] } }],
            "usage": { "prompt_tokens": 10, "completion_tokens": 5 } }),
        );
        assert_eq!(r["object"], "response");
        assert_eq!(r["status"], "completed");
        assert_eq!(r["output"][0]["content"][0]["text"], "Vou ver.");
        assert_eq!(r["output"][1]["type"], "function_call");
        assert_eq!(r["output"][1]["call_id"], "call_9");
        assert_eq!(r["usage"]["total_tokens"], 15);
        let cut = whole(
            "m",
            "x",
            &json!({ "choices": [{ "finish_reason": "length", "message": { "content": "a" } }] }),
        );
        assert_eq!(cut["status"], "incomplete");
        assert_eq!(cut["incomplete_details"]["reason"], "max_output_tokens");
        assert_eq!(cut["output"][0]["status"], "incomplete");
    }

    #[test]
    fn a_call_the_limit_cut_is_incomplete() {
        let call = |i: u64, args: &str| {
            json!({ "index": i, "id": format!("c{i}"),
                "function": { "name": "exec_command", "arguments": args } })
        };
        let calls = [call(0, "{\"cmd\":\"ls\"}"), call(1, "{\"cmd\":\"rm ")];
        let mut s = StreamTranslator::new("m", "abc");
        let mut ev = s.chunk(&json!({ "choices": [{ "delta": { "tool_calls": calls } }] }));
        ev.extend(s.chunk(&json!({ "choices": [{ "delta": {}, "finish_reason": "length" }] })));
        ev.extend(s.finish());
        let done: Vec<&Value> = ev
            .iter()
            .filter(|e| e.0 == "response.output_item.done")
            .map(|e| &e.1["item"]["status"])
            .collect();
        assert_eq!(done, ["completed", "incomplete"]);
        assert_eq!(ev.last().unwrap().0, "response.incomplete");
        let r = whole(
            "m",
            "x",
            &json!({ "choices": [{ "finish_reason": "length",
            "message": { "content": null, "tool_calls": calls } }] }),
        );
        assert_eq!(r["output"][0]["status"], "completed");
        assert_eq!(r["output"][1]["status"], "incomplete");
    }

    #[test]
    fn streams_follow_the_responses_event_order() {
        let mut s = StreamTranslator::new("m", "abc");
        let mut ev = s.start();
        ev.extend(s.chunk(&json!({ "choices": [{ "delta": { "content": "Vou " } }] })));
        ev.extend(s.chunk(&json!({ "choices": [{ "delta": { "content": "ver." } }] })));
        ev.extend(s.chunk(
            &json!({ "choices": [{ "delta": { "tool_calls": [{ "index": 0, "id": "call_1",
            "function": { "name": "exec_command", "arguments": "{\"cmd\":" } }] } }] }),
        ));
        ev.extend(s.chunk(
            &json!({ "choices": [{ "delta": { "tool_calls": [{ "index": 0,
            "function": { "arguments": "\"ls\"}" } }] } }] }),
        ));
        ev.extend(s.chunk(
            &json!({ "choices": [{ "delta": {}, "finish_reason": "tool_calls" }],
            "usage": { "prompt_tokens": 7, "completion_tokens": 3 } }),
        ));
        ev.extend(s.finish());
        let names: Vec<&str> = ev.iter().map(|e| e.0).collect();
        assert_eq!(
            names,
            [
                "response.created",
                "response.in_progress",
                "response.output_item.added",
                "response.content_part.added",
                "response.output_text.delta",
                "response.output_text.delta",
                "response.output_text.done",
                "response.content_part.done",
                "response.output_item.done",
                "response.output_item.added",
                "response.function_call_arguments.delta",
                "response.function_call_arguments.delta",
                "response.function_call_arguments.done",
                "response.output_item.done",
                "response.completed"
            ]
        );
        for (i, (name, data)) in ev.iter().enumerate() {
            assert_eq!(&data["type"], name);
            assert_eq!(data["sequence_number"], i);
        }
        assert_eq!(ev[6].1["text"], "Vou ver.");
        assert_eq!(ev[9].1["output_index"], 1);
        assert_eq!(ev[13].1["item"]["arguments"], "{\"cmd\":\"ls\"}");
        assert_eq!(ev[13].1["item"]["call_id"], "call_1");
        let done = &ev[14].1["response"];
        assert_eq!(done["status"], "completed");
        assert_eq!(done["output"].as_array().map(Vec::len), Some(2));
        assert_eq!(done["usage"]["output_tokens"], 3);
        assert!(sse(&ev[14]).starts_with("event: response.completed\ndata: {"));

        // An empty answer still has one message.
        let mut s = StreamTranslator::new("m", "e");
        let names: Vec<&str> = s.finish().iter().map(|e| e.0).collect();
        assert_eq!(names.last(), Some(&"response.completed"));
        assert!(names.contains(&"response.output_item.done"));
    }

    #[test]
    fn reasoning_is_an_item_of_its_own() {
        let delta = |d: Value| json!({ "choices": [{ "delta": d }] });
        let mut s = StreamTranslator::new("m", "abc");
        let mut ev = s.chunk(&delta(json!({ "reasoning_content": "Hmm, " })));
        ev.extend(s.chunk(&delta(json!({ "reasoning_content": "17*23." }))));
        ev.extend(s.chunk(&delta(json!({ "content": "391" }))));
        ev.extend(
            s.chunk(&json!({ "choices": [], "usage": { "prompt_tokens": 9,
            "completion_tokens": 8, "prompt_tokens_details": { "cached_tokens": 6 } } })),
        );
        ev.extend(s.finish());
        let names: Vec<&str> = ev.iter().map(|e| e.0).collect();
        assert_eq!(
            names[..8],
            [
                "response.output_item.added",
                "response.content_part.added",
                "response.reasoning_text.delta",
                "response.reasoning_text.delta",
                "response.reasoning_text.done",
                "response.content_part.done",
                "response.output_item.done",
                "response.output_item.added",
            ]
        );
        assert_eq!(ev[0].1["item"]["type"], "reasoning");
        assert_eq!(ev[1].1["content_index"], 0);
        assert_eq!(
            ev[1].1["part"],
            json!({ "type": "reasoning_text", "text": "" })
        );
        assert_eq!(ev[7].1["output_index"], 1);
        let done = &ev.last().unwrap().1["response"];
        assert_eq!(done["output"][0]["content"][0]["text"], "Hmm, 17*23.");
        assert_eq!(done["output"][1]["content"][0]["text"], "391");
        assert_eq!(done["usage"]["input_tokens_details"]["cached_tokens"], 6);

        // Only reasoning (cut by the limit): the message is there, empty.
        let mut s = StreamTranslator::new("m", "abc");
        s.chunk(&delta(json!({ "reasoning_content": "Hmm" })));
        let end = s.finish();
        let output = &end.last().unwrap().1["response"]["output"];
        assert_eq!(output[0]["type"], "reasoning");
        assert_eq!(output[1]["type"], "message");

        let r = whole(
            "m",
            "x",
            &json!({ "choices": [{ "finish_reason": "stop",
            "message": { "content": "391", "reasoning_content": "17*23" } }] }),
        );
        assert_eq!(r["output"][0]["content"][0]["text"], "17*23");
        assert_eq!(r["output"][1]["type"], "message");
    }

    #[test]
    fn effort_reaches_the_template() {
        let kwargs = |level: &str| {
            let req = json!({ "model": "m", "input": "oi", "reasoning": { "effort": level } });
            request(&req).unwrap().body["chat_template_kwargs"].clone()
        };
        assert_eq!(kwargs("minimal"), json!({ "enable_thinking": false }));
        for (level, sent) in [("low", "low"), ("xhigh", "high")] {
            assert_eq!(
                kwargs(level),
                json!({ "enable_thinking": true, "reasoning_effort": sent })
            );
        }
    }
}
