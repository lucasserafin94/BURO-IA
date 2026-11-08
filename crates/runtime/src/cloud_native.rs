//! The two cloud formats that are not OpenAI chat completions:
//!
//! - Anthropic's Messages API (Claude): `system` apart, content blocks,
//!   `tool_use` / `tool_result`, adaptive thinking and `output_config.effort`,
//!   its own SSE events (`content_block_delta`, `message_delta`…).
//! - OpenAI's Responses API: input items, `function_call` /
//!   `function_call_output` paired by `call_id`, `reasoning.effort`, events
//!   such as `response.output_text.delta`. The newest OpenAI models only
//!   call tools through it. Sent with `store: false`, so OpenAI does not
//!   keep the conversation.
//!
//! Both share the spending guard, the meter and the outcome types of the
//! chat-completions path in `cloud.rs`.
//!
//! Claude requests mark their stable prefix for Anthropic's prompt cache
//! (`cache_control`): with a 1M-token window a long conversation is sent
//! again every turn, and the part read from the cache costs a tenth.

use crate::adapter::*;
use crate::cloud::{api_model, estimate_tokens_of, Cache, CloudAdapter, Dialect, IMAGE_TOKENS};
use crate::controls::Effort;
use crate::llamacpp::image_mime;
use crate::ndjson::NdjsonDecoder;
use futures_util::StreamExt;
use serde_json::{json, Value};
use std::collections::{HashMap, VecDeque};
use tokio_util::sync::CancellationToken;

/// Answer cap when neither the budget nor the model sets one (Anthropic
/// requires `max_tokens`).
const DEFAULT_MAX_TOKENS: u64 = 16_384;
/// Thinking budget for Claude models that only take a token budget.
const THINKING_BUDGET: u64 = 4096;

/// What one streamed step produced.
#[derive(Default)]
pub(crate) struct Acc {
    pub(crate) content: String,
    in_thinking: bool,
    streamed: usize,
    /// (id, name, JSON arguments) in call order.
    pub(crate) calls: Vec<(String, String, String)>,
    /// Provider block / output index → position in `calls`.
    index: HashMap<u64, usize>,
    prompt: Option<u64>,
    completion: Option<u64>,
    /// Prompt tokens read from / written to the provider's cache.
    cache: Cache,
    /// Normalized: `stop`, `length`, `tool_calls` or `refusal`.
    pub(crate) finish: Option<String>,
}

/// Turns one provider event into text pieces (and fills `Acc`).
type EventHandler = fn(&mut Acc, &Value) -> RuntimeResult<Vec<Piece>>;

enum Piece {
    Text(String),
    Thought(String),
}

/// Added to an answer the provider ended as a refusal.
const REFUSAL_NOTE: &str = "\n\n_(O modelo recusou este pedido.)_";

/// Turns a plain chat request into the agent message list both formats
/// are built from (system turns kept, images on the last user turn).
fn chat_messages(request: &ChatRequest) -> Vec<AgentMessage> {
    request.agent_messages()
}

fn prompt_estimate(messages: &[AgentMessage], tools: &[ToolSpec]) -> u64 {
    let chars: usize = messages
        .iter()
        .map(|m| {
            m.content.chars().count()
                + m.tool_calls
                    .iter()
                    .map(|c| c.arguments.to_string().len() + c.name.len())
                    .sum::<usize>()
        })
        .sum();
    let images: usize = messages.iter().map(|m| m.images.len()).sum();
    estimate_tokens_of(chars + json!(tools).to_string().len())
        + 4 * messages.len() as u64
        + IMAGE_TOKENS * images as u64
}

fn system_text(messages: &[AgentMessage]) -> String {
    messages
        .iter()
        .filter(|m| m.role == "system")
        .map(|m| m.content.as_str())
        .collect::<Vec<_>>()
        .join("\n\n")
}

// ------------------------------------------------------------------ Anthropic

/// Label of the app's per-turn context (clock, BURO's help) when it closes
/// a system prompt (`"\n\n{label} (posto pelo app):\n…"`). Everything
/// before it is the stable part of the system prompt.
pub const TURN_CONTEXT_LABEL: &str = "Contexto desta mensagem";

/// Marks a block for Anthropic's prompt cache: the prefix up to and
/// including it is cached for 5 minutes.
fn cache_mark(block: &mut Value) {
    block["cache_control"] = json!({ "type": "ephemeral" });
}

/// The system prompt as text blocks: the stable part first, marked for the
/// cache, then the turn's own context (which changes every turn), unmarked.
fn anthropic_system(system: &str) -> Vec<Value> {
    let marker = format!("\n\n{TURN_CONTEXT_LABEL} (posto pelo app):");
    let (stable, turn) = match system.rfind(&marker) {
        Some(i) if i > 0 => (&system[..i], &system[i..]),
        _ => (system, ""),
    };
    let mut blocks = vec![json!({ "type": "text", "text": stable })];
    cache_mark(&mut blocks[0]);
    let turn = turn.trim_start();
    if !turn.is_empty() {
        blocks.push(json!({ "type": "text", "text": turn }));
    }
    blocks
}

/// Cache breakpoint on the conversation: the last message before the
/// latest user turn. That turn carries what changes every turn (the new
/// question, the app's context), so the history before it is the same next
/// turn and is read from the cache then; in a run of tool steps, every step
/// after the first reads the prefix too.
fn mark_history(messages: &mut [Value]) {
    let Some(last_user) = messages.iter().rposition(|m| m["role"] == "user") else {
        return;
    };
    let Some(prev) = last_user.checked_sub(1) else {
        return;
    };
    if let Some(block) = messages[prev]["content"]
        .as_array_mut()
        .and_then(|c| c.last_mut())
    {
        cache_mark(block);
    }
}

fn push_block(out: &mut Vec<Value>, role: &str, blocks: Vec<Value>) {
    if blocks.is_empty() {
        return;
    }
    if let Some(last) = out.last_mut().filter(|m| m["role"] == role) {
        if let Some(c) = last["content"].as_array_mut() {
            c.extend(blocks);
            return;
        }
    }
    out.push(json!({ "role": role, "content": blocks }));
}

/// Claude messages: images before the text, `tool_use` blocks on the
/// assistant turn and every `tool_result` of a step in one user turn.
pub(crate) fn anthropic_messages(messages: &[AgentMessage]) -> Vec<Value> {
    let mut out = Vec::new();
    let mut pending: VecDeque<String> = VecDeque::new();
    for (i, m) in messages.iter().enumerate() {
        match m.role.as_str() {
            "system" => {}
            "assistant" => {
                let mut blocks = Vec::new();
                if !m.content.trim().is_empty() {
                    blocks.push(json!({ "type": "text", "text": m.content }));
                }
                for (k, c) in m.tool_calls.iter().enumerate() {
                    let id = format!("toolu_{i}_{k}");
                    pending.push_back(id.clone());
                    let input = if c.arguments.is_object() {
                        c.arguments.clone()
                    } else {
                        json!({})
                    };
                    blocks.push(
                        json!({ "type": "tool_use", "id": id, "name": c.name, "input": input }),
                    );
                }
                push_block(&mut out, "assistant", blocks);
            }
            "tool" => {
                let id = pending.pop_front().unwrap_or_else(|| format!("toolu_{i}"));
                push_block(
                    &mut out,
                    "user",
                    vec![json!({ "type": "tool_result", "tool_use_id": id, "content": m.content })],
                );
            }
            _ => {
                let mut blocks: Vec<Value> = m
                    .images
                    .iter()
                    .map(|b| {
                        json!({ "type": "image", "source": {
                            "type": "base64", "media_type": image_mime(b), "data": b } })
                    })
                    .collect();
                if !m.content.trim().is_empty() {
                    blocks.push(json!({ "type": "text", "text": m.content }));
                }
                push_block(&mut out, "user", blocks);
            }
        }
    }
    out
}

fn anthropic_body(
    a: &CloudAdapter,
    model: &str,
    messages: &[AgentMessage],
    tools: &[ToolSpec],
    max_tokens: u64,
    effort: Option<Effort>,
) -> Value {
    // Prompt cache, at most 4 breakpoints (two here): the tools and the
    // stable system prompt (cached together: tools come first), and the
    // history before the latest user turn.
    let mut history = anthropic_messages(messages);
    mark_history(&mut history);
    let mut body = json!({
        "model": api_model(model),
        "max_tokens": max_tokens,
        "messages": history,
        "stream": true,
    });
    let system = system_text(messages);
    if !tools.is_empty() {
        let mut specs: Vec<Value> = tools
            .iter()
            .map(|t| json!({ "name": t.name, "description": t.description, "input_schema": t.parameters }))
            .collect();
        if system.is_empty() {
            if let Some(last) = specs.last_mut() {
                cache_mark(last);
            }
        }
        body["tools"] = json!(specs);
    }
    if !system.is_empty() {
        body["system"] = json!(anthropic_system(&system));
    }
    match effort {
        Some(Effort::Off) => body["thinking"] = json!({ "type": "disabled" }),
        // Models that only take a thinking budget (Claude Haiku 4.5).
        Some(Effort::On) if max_tokens > THINKING_BUDGET + 1024 => {
            body["thinking"] = json!({ "type": "enabled", "budget_tokens": THINKING_BUDGET });
        }
        Some(Effort::On) => {}
        Some(level) => {
            body["thinking"] = json!({ "type": "adaptive", "display": "summarized" });
            body["output_config"] = json!({ "effort": level.level_name() });
        }
        None => {}
    }
    if a.fast {
        body["speed"] = json!("fast");
    }
    body
}

/// Prompt size and cache use from Anthropic's `usage`: `input_tokens` is
/// only the part after the last cache breakpoint; the prompt is that plus
/// what the cache served and what it stored.
fn anthropic_usage(acc: &mut Acc, u: &Value) {
    let n = |k: &str| u[k].as_u64().unwrap_or(0);
    acc.cache = Cache {
        read: n("cache_read_input_tokens"),
        written: n("cache_creation_input_tokens"),
    };
    acc.prompt = Some(n("input_tokens") + acc.cache.read + acc.cache.written);
}

fn anthropic_event(acc: &mut Acc, ev: &Value) -> RuntimeResult<Vec<Piece>> {
    let mut out = Vec::new();
    match ev["type"].as_str().unwrap_or_default() {
        "message_start" => {
            anthropic_usage(acc, &ev["message"]["usage"]);
        }
        "content_block_start" => {
            let b = &ev["content_block"];
            match b["type"].as_str() {
                Some("tool_use") => {
                    acc.calls.push((
                        b["id"].as_str().unwrap_or_default().to_string(),
                        b["name"].as_str().unwrap_or_default().to_string(),
                        String::new(),
                    ));
                    if let Some(i) = ev["index"].as_u64() {
                        acc.index.insert(i, acc.calls.len() - 1);
                    }
                }
                Some("text") => {
                    if let Some(t) = b["text"].as_str().filter(|t| !t.is_empty()) {
                        out.push(Piece::Text(t.to_string()));
                    }
                }
                _ => {}
            }
        }
        "content_block_delta" => {
            let d = &ev["delta"];
            match d["type"].as_str() {
                Some("text_delta") => {
                    out.push(Piece::Text(d["text"].as_str().unwrap_or_default().into()))
                }
                Some("thinking_delta") => out.push(Piece::Thought(
                    d["thinking"].as_str().unwrap_or_default().into(),
                )),
                Some("input_json_delta") => {
                    let part = d["partial_json"].as_str().unwrap_or_default();
                    acc.streamed += part.len();
                    if let Some(&k) = ev["index"].as_u64().and_then(|i| acc.index.get(&i)) {
                        acc.calls[k].2.push_str(part);
                    }
                }
                _ => {}
            }
        }
        "message_delta" => {
            if let Some(r) = ev["delta"]["stop_reason"].as_str() {
                acc.finish = Some(
                    match r {
                        "max_tokens" => "length",
                        "tool_use" => "tool_calls",
                        "refusal" => "refusal",
                        _ => "stop",
                    }
                    .into(),
                );
            }
            if let Some(o) = ev["usage"]["output_tokens"].as_u64() {
                acc.completion = Some(o);
            }
            // The final counts, when the delta carries them.
            if ev["usage"]["input_tokens"].is_u64() {
                anthropic_usage(acc, &ev["usage"]);
            }
        }
        "error" => {
            let e = &ev["error"];
            let msg = e["message"]
                .as_str()
                .unwrap_or("erro do provedor")
                .to_string();
            return Err(if e["type"] == "overloaded_error" {
                RuntimeError::RateLimited(msg)
            } else {
                RuntimeError::Remote(msg)
            });
        }
        _ => {}
    }
    Ok(out)
}

// ------------------------------------------------------------------ Responses

/// OpenAI Responses input items. Tool calls get synthetic `call_id`s and
/// each tool result answers the oldest open call.
pub(crate) fn responses_input(messages: &[AgentMessage]) -> Vec<Value> {
    let mut out = Vec::new();
    let mut pending: VecDeque<String> = VecDeque::new();
    for (i, m) in messages.iter().enumerate() {
        match m.role.as_str() {
            "system" => {}
            "assistant" => {
                if !m.content.trim().is_empty() {
                    out.push(json!({ "role": "assistant", "content": m.content }));
                }
                for (k, c) in m.tool_calls.iter().enumerate() {
                    let id = format!("call_{i}_{k}");
                    pending.push_back(id.clone());
                    out.push(
                        json!({ "type": "function_call", "call_id": id, "name": c.name,
                                     "arguments": c.arguments.to_string() }),
                    );
                }
            }
            "tool" => {
                let id = pending.pop_front().unwrap_or_else(|| format!("call_{i}"));
                out.push(
                    json!({ "type": "function_call_output", "call_id": id, "output": m.content }),
                );
            }
            _ => {
                if m.images.is_empty() {
                    out.push(json!({ "role": "user", "content": m.content }));
                } else {
                    let mut parts = vec![json!({ "type": "input_text", "text": m.content })];
                    parts.extend(m.images.iter().map(|b| {
                        json!({ "type": "input_image",
                                "image_url": format!("data:{};base64,{b}", image_mime(b)) })
                    }));
                    out.push(json!({ "role": "user", "content": parts }));
                }
            }
        }
    }
    out
}

fn responses_body(
    model: &str,
    messages: &[AgentMessage],
    tools: &[ToolSpec],
    max_tokens: Option<u64>,
    effort: Option<Effort>,
) -> Value {
    let mut body = json!({
        "model": api_model(model),
        "input": responses_input(messages),
        "stream": true,
        // OpenAI does not keep the conversation.
        "store": false,
    });
    let system = system_text(messages);
    if !system.is_empty() {
        body["instructions"] = json!(system);
    }
    if let Some(t) = max_tokens {
        body["max_output_tokens"] = json!(t);
    }
    if !tools.is_empty() {
        body["tools"] = json!(tools
            .iter()
            .map(|t| json!({ "type": "function", "name": t.name,
                             "description": t.description, "parameters": t.parameters }))
            .collect::<Vec<_>>());
    }
    match effort {
        Some(Effort::Off) => body["reasoning"] = json!({ "effort": "none" }),
        Some(Effort::On) => body["reasoning"] = json!({ "effort": "medium", "summary": "auto" }),
        Some(level) => {
            body["reasoning"] = json!({ "effort": level.level_name(), "summary": "auto" })
        }
        None => {}
    }
    body
}

fn responses_event(acc: &mut Acc, ev: &Value) -> RuntimeResult<Vec<Piece>> {
    let mut out = Vec::new();
    let usage = |acc: &mut Acc, r: &Value| {
        if let Some(i) = r["usage"]["input_tokens"].as_u64() {
            acc.prompt = Some(i);
        }
        if let Some(o) = r["usage"]["output_tokens"].as_u64() {
            acc.completion = Some(o);
        }
    };
    match ev["type"].as_str().unwrap_or_default() {
        "response.output_text.delta" => {
            out.push(Piece::Text(ev["delta"].as_str().unwrap_or_default().into()))
        }
        "response.reasoning_summary_text.delta" | "response.reasoning_text.delta" => out.push(
            Piece::Thought(ev["delta"].as_str().unwrap_or_default().into()),
        ),
        "response.output_item.added" => {
            let item = &ev["item"];
            if item["type"] == "function_call" {
                acc.calls.push((
                    item["call_id"].as_str().unwrap_or_default().to_string(),
                    item["name"].as_str().unwrap_or_default().to_string(),
                    item["arguments"].as_str().unwrap_or_default().to_string(),
                ));
                if let Some(i) = ev["output_index"].as_u64() {
                    acc.index.insert(i, acc.calls.len() - 1);
                }
            }
        }
        "response.function_call_arguments.delta" => {
            let part = ev["delta"].as_str().unwrap_or_default();
            acc.streamed += part.len();
            if let Some(&k) = ev["output_index"].as_u64().and_then(|i| acc.index.get(&i)) {
                acc.calls[k].2.push_str(part);
            }
        }
        "response.completed" => {
            usage(acc, &ev["response"]);
            acc.finish = Some(
                if acc.calls.is_empty() {
                    "stop"
                } else {
                    "tool_calls"
                }
                .into(),
            );
        }
        "response.incomplete" => {
            usage(acc, &ev["response"]);
            let reason = ev["response"]["incomplete_details"]["reason"]
                .as_str()
                .unwrap_or_default();
            acc.finish = Some(
                if reason.contains("max_output_tokens") {
                    "length"
                } else if reason.contains("content_filter") {
                    "refusal"
                } else {
                    "stop"
                }
                .into(),
            );
        }
        "response.failed" => {
            let msg = ev["response"]["error"]["message"]
                .as_str()
                .unwrap_or("a resposta falhou no provedor");
            return Err(RuntimeError::Remote(msg.into()));
        }
        "error" => {
            let msg = ev["message"]
                .as_str()
                .or(ev["error"]["message"].as_str())
                .unwrap_or("erro do provedor");
            return Err(RuntimeError::Remote(msg.into()));
        }
        _ => {}
    }
    Ok(out)
}

// ------------------------------------------------------------------ driver

/// Reads `data:` lines of an SSE stream as JSON values. `Ok(true)` at the
/// end of the stream, `Ok(false)` when cancelled.
async fn read_events(
    resp: reqwest::Response,
    cancel: &CancellationToken,
    mut on_event: impl FnMut(Value) -> RuntimeResult<()>,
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
            if cancel.is_cancelled() {
                return Ok(false);
            }
            let Some(data) = line.strip_prefix("data:").map(str::trim) else {
                continue;
            };
            if data.is_empty() || data == "[DONE]" {
                continue;
            }
            let v: Value = serde_json::from_str(data)
                .map_err(|e| RuntimeError::Protocol(format!("{e}: {data}")))?;
            on_event(v)?;
        }
        if eof {
            return Ok(true);
        }
    }
}

struct Step {
    acc: Acc,
    finished: bool,
    limited: bool,
}

impl CloudAdapter {
    #[allow(clippy::too_many_arguments)]
    async fn native_step(
        &self,
        model: &str,
        messages: &[AgentMessage],
        tools: &[ToolSpec],
        effort: Option<Effort>,
        show_reasoning: bool,
        limit: Option<u32>,
        on_delta: &(dyn for<'a> Fn(&'a str) + Send + Sync),
        cancel: &CancellationToken,
    ) -> RuntimeResult<Option<Step>> {
        let prompt_est = prompt_estimate(messages, tools);
        let cap = self.answer_cap(prompt_est)?.within(limit);
        let (path, body, handler): (&str, Value, EventHandler) = match self.provider.dialect() {
            Dialect::Messages => (
                "/messages",
                anthropic_body(
                    self,
                    model,
                    messages,
                    tools,
                    cap.max_tokens.unwrap_or(DEFAULT_MAX_TOKENS),
                    effort,
                ),
                anthropic_event,
            ),
            _ => (
                "/responses",
                responses_body(model, messages, tools, cap.max_tokens, effort),
                responses_event,
            ),
        };
        let resp = tokio::select! {
            _ = cancel.cancelled() => return Ok(None),
            r = self.post_to(path, model, body) => r?,
        };
        let stop = cancel.child_token();
        let mut acc = Acc::default();
        let mut limited = false;
        let finished = read_events(resp, &stop, |ev| {
            for piece in handler(&mut acc, &ev)? {
                match piece {
                    Piece::Thought(t) => {
                        acc.streamed += t.chars().count();
                        if show_reasoning && !t.is_empty() {
                            if !acc.in_thinking {
                                acc.content.push_str("<think>");
                                on_delta("<think>");
                                acc.in_thinking = true;
                            }
                            acc.content.push_str(&t);
                            on_delta(&t);
                        }
                    }
                    Piece::Text(t) => {
                        acc.streamed += t.chars().count();
                        if acc.in_thinking {
                            acc.content.push_str("</think>");
                            on_delta("</think>");
                            acc.in_thinking = false;
                        }
                        acc.content.push_str(&t);
                        on_delta(&t);
                    }
                }
            }
            if !limited && self.over_budget(prompt_est, acc.streamed) {
                limited = true;
                stop.cancel();
            }
            Ok(())
        })
        .await;
        let usage = (acc.prompt.is_some() || acc.completion.is_some()).then_some((
            acc.prompt,
            acc.completion,
            None,
        ));
        self.record_cached(
            usage,
            (prompt_est, estimate_tokens_of(acc.streamed)),
            acc.cache,
        );
        let finished = finished?;
        if acc.in_thinking {
            acc.content.push_str("</think>");
            on_delta("</think>");
            acc.in_thinking = false;
        }
        let limited = limited || (cap.by_budget && acc.finish.as_deref() == Some("length"));
        if limited {
            self.mark_limited();
        }
        Ok(Some(Step {
            acc,
            finished,
            limited,
        }))
    }

    pub(crate) async fn native_chat(
        &self,
        request: ChatRequest,
        on_delta: &(dyn for<'a> Fn(&'a str) + Send + Sync),
        cancel: CancellationToken,
    ) -> RuntimeResult<ChatOutcome> {
        let messages = chat_messages(&request);
        let effort = request.effort.or(self.effort).or(match request.think {
            Some(true) => Some(Effort::On),
            Some(false) => Some(Effort::Off),
            None => None,
        });
        let mut out = ChatOutcome::default();
        let Some(step) = self
            .native_step(
                &request.model,
                &messages,
                &[],
                effort,
                true,
                request.sampling.max_tokens,
                on_delta,
                &cancel,
            )
            .await?
        else {
            out.cancelled = true;
            return Ok(out);
        };
        out.content = step.acc.content;
        out.prompt_tokens = step.acc.prompt;
        out.completion_tokens = step.acc.completion;
        if step.acc.finish.as_deref() == Some("refusal") {
            out.content.push_str(REFUSAL_NOTE);
            on_delta(REFUSAL_NOTE);
        }
        out.done_reason = step.acc.finish;
        if step.limited {
            out.done_reason = Some("spend_limit".into());
        } else {
            out.cancelled = !step.finished;
        }
        Ok(out)
    }

    pub(crate) async fn native_tools(
        &self,
        request: ToolChatRequest,
        on_delta: &(dyn for<'a> Fn(&'a str) + Send + Sync),
        cancel: CancellationToken,
    ) -> RuntimeResult<ToolChatOutcome> {
        let mut out = ToolChatOutcome::default();
        let Some(step) = self
            .native_step(
                &request.model,
                &request.messages,
                &request.tools,
                request.effort.or(self.effort),
                request.show_reasoning,
                request.sampling.max_tokens,
                on_delta,
                &cancel,
            )
            .await?
        else {
            out.cancelled = true;
            return Ok(out);
        };
        if step.limited {
            return Err(RuntimeError::SpendLimit);
        }
        out.content = step.acc.content;
        // As in plain chat: a refusal says so, with or without tools.
        if step.acc.finish.as_deref() == Some("refusal") {
            out.content.push_str(REFUSAL_NOTE);
            on_delta(REFUSAL_NOTE);
        }
        out.prompt_tokens = step.acc.prompt;
        out.completion_tokens = step.acc.completion;
        out.cancelled = !step.finished;
        out.tool_calls = step
            .acc
            .calls
            .into_iter()
            .filter(|(_, name, _)| !name.is_empty())
            .map(|(_, name, args)| ToolCall {
                name,
                arguments: if args.trim().is_empty() {
                    json!({})
                } else {
                    serde_json::from_str(&args).unwrap_or(json!({}))
                },
            })
            .collect();
        Ok(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cloud::CloudProvider;

    fn agent_history() -> Vec<AgentMessage> {
        let mut a = AgentMessage::new("assistant", "Vou olhar.");
        a.tool_calls = vec![
            ToolCall {
                name: "list_dir".into(),
                arguments: json!({"path": "."}),
            },
            ToolCall {
                name: "read_file".into(),
                arguments: json!({"path": "a.txt"}),
            },
        ];
        let mut u = AgentMessage::new("user", "o que tem aqui?");
        u.images = vec!["iVBORw0KGgo".into()];
        vec![
            AgentMessage::new("system", "regras"),
            u,
            a,
            AgentMessage::tool_result("list_dir", "a.txt"),
            AgentMessage::tool_result("read_file", "oi"),
        ]
    }

    #[test]
    fn claude_messages_group_tool_results() {
        let m = anthropic_messages(&agent_history());
        assert_eq!(
            m.len(),
            3,
            "system goes apart; both results in one user turn"
        );
        assert_eq!(m[0]["content"][0]["type"], "image");
        assert_eq!(m[0]["content"][0]["source"]["media_type"], "image/png");
        assert_eq!(m[0]["content"][1]["text"], "o que tem aqui?");
        assert_eq!(m[1]["content"][1]["type"], "tool_use");
        assert_eq!(m[1]["content"][1]["id"], "toolu_2_0");
        assert_eq!(m[1]["content"][1]["input"]["path"], ".");
        assert_eq!(m[2]["role"], "user");
        assert_eq!(m[2]["content"][0]["tool_use_id"], "toolu_2_0");
        assert_eq!(m[2]["content"][1]["tool_use_id"], "toolu_2_1");
    }

    #[test]
    fn responses_items_pair_calls_and_outputs() {
        let items = responses_input(&agent_history());
        assert_eq!(items[0]["content"][1]["type"], "input_image");
        assert_eq!(items[1]["role"], "assistant");
        assert_eq!(items[2]["type"], "function_call");
        assert_eq!(items[2]["arguments"], "{\"path\":\".\"}");
        assert_eq!(items[4]["type"], "function_call_output");
        assert_eq!(items[4]["call_id"], items[2]["call_id"]);
        assert_eq!(items[5]["call_id"], items[3]["call_id"]);
    }

    #[test]
    fn effort_in_each_native_dialect() {
        let a = CloudAdapter::new(CloudProvider::Anthropic, "http://x", Some("k".into()));
        let msgs = vec![AgentMessage::new("user", "oi")];
        let b = anthropic_body(
            &a,
            "cloud:anthropic/claude-opus-5-5",
            &msgs,
            &[],
            2000,
            Some(Effort::High),
        );
        assert_eq!(b["model"], "claude-opus-5-5");
        assert_eq!(b["output_config"]["effort"], "high");
        assert_eq!(b["thinking"]["type"], "adaptive");
        assert!(b.get("temperature").is_none());
        let b = anthropic_body(&a, "m", &msgs, &[], 2000, Some(Effort::On));
        assert!(
            b.get("thinking").is_none(),
            "budget does not fit 2000 tokens"
        );
        let b = anthropic_body(&a, "m", &msgs, &[], 16_000, Some(Effort::On));
        assert_eq!(b["thinking"]["budget_tokens"], 4096);
        let r = responses_body(
            "cloud:openai/gpt-6-luna",
            &msgs,
            &[],
            Some(500),
            Some(Effort::Off),
        );
        assert_eq!(r["reasoning"]["effort"], "none");
        assert_eq!(r["store"], false);
        assert_eq!(r["max_output_tokens"], 500);
    }
}
