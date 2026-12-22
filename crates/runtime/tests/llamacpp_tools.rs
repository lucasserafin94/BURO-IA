//! One function-calling step against a mock `llama-server`: what BURO asks
//! for and how it reads the answer.
#![allow(clippy::unwrap_used)] // The helpers here are test code too.

use buro_runtime::{
    AgentMessage, Effort, LlamaCppAdapter, Sampling, ToolChatOutcome, ToolChatRequest, ToolSpec,
};
use serde_json::{json, Value};
use std::sync::Mutex;
use tokio_util::sync::CancellationToken;
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

fn sse(chunks: &[Value]) -> ResponseTemplate {
    let mut s: String = chunks.iter().map(|c| format!("data: {c}\n\n")).collect();
    s.push_str("data: [DONE]\n\n");
    ResponseTemplate::new(200)
        .insert_header("content-type", "text/event-stream")
        .set_body_string(s)
}

fn request() -> ToolChatRequest {
    ToolChatRequest {
        model: "m".into(),
        messages: vec![AgentMessage::new("user", "crie a.txt")],
        tools: vec![ToolSpec {
            name: "fs_write".into(),
            description: "Cria um arquivo.".into(),
            parameters: json!({"type": "object"}),
        }],
        ..Default::default()
    }
}

/// Runs the step; returns the outcome, the body sent and the streamed text.
async fn step(request: ToolChatRequest, chunks: &[Value]) -> (ToolChatOutcome, Value, String) {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/v1/chat/completions"))
        .respond_with(sse(chunks))
        .expect(1)
        .mount(&server)
        .await;
    let shown = Mutex::new(String::new());
    let out = LlamaCppAdapter::new(server.uri())
        .stream_tools(
            request,
            &|t| shown.lock().unwrap().push_str(t),
            CancellationToken::new(),
        )
        .await
        .unwrap();
    let sent = server.received_requests().await.unwrap();
    let body = serde_json::from_slice(&sent[0].body).unwrap();
    let shown = shown.into_inner().unwrap();
    (out, body, shown)
}

fn done() -> Vec<Value> {
    vec![json!({"choices":[{"delta":{"content":"Pronto."},"finish_reason":"stop"}]})]
}

#[tokio::test]
async fn the_persons_settings_reach_the_step_but_not_their_answer_length() {
    let (out, body, _) = step(
        ToolChatRequest {
            temperature: Some(0.75),
            sampling: Sampling {
                top_p: Some(0.5),
                top_k: Some(20),
                repeat_penalty: Some(1.25),
                max_tokens: Some(64),
                seed: Some(7),
                ..Default::default()
            },
            ..request()
        },
        &done(),
    )
    .await;
    assert_eq!(body["temperature"], 0.75);
    assert_eq!(body["top_p"], 0.5);
    assert_eq!(body["top_k"], 20);
    assert_eq!(body["repeat_penalty"], 1.25);
    assert_eq!(body["seed"], 7);
    assert!(
        body.get("max_tokens").is_none(),
        "it would cut a call: {body}"
    );
    assert!(body.get("tool_choice").is_none());
    assert_eq!(out.finish_reason.as_deref(), Some("stop"));
    assert_eq!(out.content, "Pronto.");
}

#[tokio::test]
async fn without_settings_a_step_is_precise_and_does_not_think() {
    let (_, body, _) = step(request(), &done()).await;
    let t = body["temperature"].as_f64().unwrap();
    assert!((t - 0.2).abs() < 1e-6, "{t}");
    assert_eq!(
        body["chat_template_kwargs"],
        json!({"enable_thinking": false})
    );
}

#[tokio::test]
async fn the_effort_chosen_reaches_the_chat_template() {
    for (effort, kwargs) in [
        (Effort::Off, json!({"enable_thinking": false})),
        (Effort::On, json!({"enable_thinking": true})),
        (
            Effort::High,
            json!({"enable_thinking": true, "reasoning_effort": "high"}),
        ),
    ] {
        let (_, body, _) = step(
            ToolChatRequest {
                effort: Some(effort),
                ..request()
            },
            &done(),
        )
        .await;
        assert_eq!(body["chat_template_kwargs"], kwargs, "{effort:?}");
    }
}

#[tokio::test]
async fn a_step_that_must_be_a_call_says_so_and_does_not_think() {
    let (_, body, _) = step(
        ToolChatRequest {
            require_tool: true,
            effort: Some(Effort::On),
            ..request()
        },
        &done(),
    )
    .await;
    assert_eq!(body["tool_choice"], "required");
    assert_eq!(
        body["chat_template_kwargs"],
        json!({"enable_thinking": false})
    );
    // Nothing to choose from: the field would be refused.
    let (_, body, _) = step(
        ToolChatRequest {
            require_tool: true,
            tools: Vec::new(),
            ..request()
        },
        &done(),
    )
    .await;
    assert!(body.get("tool_choice").is_none());
}

fn reasoning_then_call() -> Vec<Value> {
    vec![
        json!({"choices":[{"delta":{"reasoning_content":"Preciso de "}}]}),
        json!({"choices":[{"delta":{"reasoning_content":"{\"path\""}}]}),
        json!({"choices":[{"delta":{"tool_calls":[
            {"index":0,"function":{"name":"fs_write","arguments":"{\"path\":"}}]}}]}),
        json!({"choices":[{"delta":{"tool_calls":[
            {"index":0,"function":{"arguments":"\"a.txt\"}"}}]},"finish_reason":"tool_calls"}]}),
    ]
}

#[tokio::test]
async fn reasoning_before_a_call_leaves_one_clean_call() {
    let (out, _, shown) = step(
        ToolChatRequest {
            effort: Some(Effort::On),
            ..request()
        },
        &reasoning_then_call(),
    )
    .await;
    assert_eq!(out.tool_calls.len(), 1);
    assert_eq!(out.tool_calls[0].arguments, json!({"path": "a.txt"}));
    assert!(out.call_errors.is_empty());
    assert_eq!((out.content.as_str(), shown.as_str()), ("", ""), "hidden");
    assert_eq!(out.finish_reason.as_deref(), Some("tool_calls"));
    // A chat turn with tools shows it, closed before the call.
    let (out, _, shown) = step(
        ToolChatRequest {
            show_reasoning: true,
            ..request()
        },
        &reasoning_then_call(),
    )
    .await;
    assert_eq!(out.content, "<think>Preciso de {\"path\"</think>");
    assert_eq!(shown, out.content);
}

#[tokio::test]
async fn a_call_cut_by_length_is_reported_not_emptied() {
    let cut = r#"{"path":"a.txt","content":"metade do arqui"#;
    let (out, _, _) = step(
        request(),
        &[json!({"choices":[{"delta":{"tool_calls":[
            {"index":0,"function":{"name":"fs_write","arguments":cut}}]},
            "finish_reason":"length"}]})],
    )
    .await;
    assert_eq!(out.tool_calls[0].name, "fs_write");
    assert_eq!(out.tool_calls[0].arguments, Value::Null);
    assert_eq!(out.call_errors, vec![(0, cut.to_string())]);
    assert_eq!(out.finish_reason.as_deref(), Some("length"));
    // Sent back in the history, the call is an object: templates iterate it.
    let mut turn = AgentMessage::new("assistant", "");
    turn.tool_calls = out.tool_calls;
    let sent = buro_runtime::openai_messages(&[turn]);
    assert_eq!(sent[0]["tool_calls"][0]["function"]["arguments"], "{}");
}
