//! Integration tests for the cloud adapter against a mock HTTP server that
//! speaks the OpenAI chat-completions API (as OpenRouter and Ollama Cloud
//! do). No real provider and no real key are used here.

use buro_runtime::*;
use std::sync::{Arc, Mutex};
use tokio_util::sync::CancellationToken;
use wiremock::matchers::{body_partial_json, header, method, path};
use wiremock::{Mock, MockServer, Request, ResponseTemplate};

const KEY: &str = "sk-test-not-a-real-key";

fn sse(chunks: &[serde_json::Value]) -> String {
    let mut s: String = chunks.iter().map(|c| format!("data: {c}\n\n")).collect();
    s.push_str("data: [DONE]\n\n");
    s
}

fn stream_response(body: String) -> ResponseTemplate {
    ResponseTemplate::new(200)
        .insert_header("content-type", "text/event-stream")
        .set_body_string(body)
}

fn delta(text: &str) -> serde_json::Value {
    serde_json::json!({"choices":[{"delta":{"content":text},"finish_reason":null}]})
}

fn adapter(s: &MockServer) -> CloudAdapter {
    CloudAdapter::new(CloudProvider::OpenRouter, s.uri(), Some(KEY.into()))
}

fn chat(model: &str, text: &str) -> ChatRequest {
    ChatRequest {
        model: model.into(),
        messages: vec![
            ChatMessage {
                role: ChatRole::System,
                content: "Seja breve.".into(),
            },
            ChatMessage {
                role: ChatRole::User,
                content: text.into(),
            },
        ],
        temperature: None,
        num_ctx: Some(8192),
        think: None,
        images: Vec::new(),
        num_gpu: None,
        effort: None,
        sampling: Default::default(),
    }
}

fn collector() -> (Arc<Mutex<String>>, impl Fn(&str) + Send + Sync) {
    let got = Arc::new(Mutex::new(String::new()));
    let g = got.clone();
    (got, move |t: &str| {
        if let Ok(mut s) = g.lock() {
            s.push_str(t)
        }
    })
}

#[tokio::test]
async fn free_router_offers_only_free_fallbacks_and_keeps_rate_limit_metadata() {
    let s = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/chat/completions"))
        .respond_with(|req: &Request| {
            let body: serde_json::Value = serde_json::from_slice(&req.body).unwrap();
            assert!(body.get("model").is_none());
            assert_eq!(body["models"], serde_json::json!([
                "openrouter/free", "nvidia/nemotron:free", "other/assistant:free"
            ]));
            ResponseTemplate::new(429)
                .insert_header("x-ratelimit-reset", "1795824000000")
                .set_body_string(r#"{"error":{"message":"Free tier quota reached","metadata":{"limit_source":"openrouter_free_tier_per_minute"}}}"#)
        })
        .expect(1)
        .mount(&s)
        .await;
    let error = adapter(&s)
        .with_free_fallbacks(vec![
            "nvidia/nemotron:free".into(),
            "paid/model".into(),
            "other/assistant:free".into(),
        ])
        .chat_tools(
            tool_request("cloud:openrouter/openrouter/free", serde_json::json!({})),
            &|_| {},
            CancellationToken::new(),
        )
        .await
        .unwrap_err();
    let RuntimeError::RateLimited(message) = error else {
        panic!("{error:?}")
    };
    assert!(message.contains("limit_source=openrouter_free_tier_per_minute"));
    assert!(message.contains("reset_ms=1795824000000"));
}

#[tokio::test]
async fn streams_text_reasoning_and_cost() {
    let s = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/chat/completions"))
        .and(header("authorization", format!("Bearer {KEY}").as_str()))
        // The provider's own id, not BURO's `cloud:` reference; exact cost asked.
        .and(body_partial_json(serde_json::json!({
            "model": "deepseek/deepseek-v4-pro",
            "stream": true,
            "usage": {"include": true}
        })))
        .respond_with(stream_response(sse(&[
            serde_json::json!({"choices":[{"delta":{"reasoning":"pensando"}}]}),
            delta("Olá"),
            delta(", mundo"),
            serde_json::json!({"choices":[{"delta":{},"finish_reason":"stop"}]}),
            serde_json::json!({"choices":[],"usage":{"prompt_tokens":20,"completion_tokens":5,"cost":0.00042}}),
        ])))
        .expect(1)
        .mount(&s)
        .await;
    let a = adapter(&s).with_pricing(Some(Pricing {
        input_per_million: 1.6,
        output_per_million: 3.2,
    }));
    let (got, on_delta) = collector();
    let out = a
        .chat_stream(
            chat("cloud:openrouter/deepseek/deepseek-v4-pro", "oi"),
            &on_delta,
            CancellationToken::new(),
        )
        .await
        .unwrap();
    assert_eq!(out.content, "<think>pensando</think>Olá, mundo");
    assert_eq!(*got.lock().unwrap(), out.content);
    assert_eq!(out.prompt_tokens, Some(20));
    assert_eq!(out.completion_tokens, Some(5));
    assert_eq!(out.done_reason.as_deref(), Some("stop"));
    assert!(!out.cancelled);
    let m = a.meter();
    assert_eq!(m.requests, 1);
    assert!((m.cost_usd - 0.00042).abs() < 1e-12, "provider charge wins");
    assert!(m.cost_known && !m.estimated && !m.limited);
}

#[tokio::test]
async fn cost_is_estimated_when_the_provider_sends_no_usage() {
    let s = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/chat/completions"))
        .respond_with(stream_response(sse(&[delta("abcdefg")])))
        .mount(&s)
        .await;
    let a = CloudAdapter::new(CloudProvider::Custom, s.uri(), None).with_pricing(Some(Pricing {
        input_per_million: 1.0,
        output_per_million: 1.0,
    }));
    a.chat_stream(chat("m", "oi"), &|_| {}, CancellationToken::new())
        .await
        .unwrap();
    let m = a.meter();
    assert!(m.estimated && m.cost_known && m.cost_usd > 0.0);
    assert_eq!(m.completion_tokens, 2, "7 characters ≈ 2 tokens");
}

#[tokio::test]
async fn images_go_as_data_urls() {
    let s = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/chat/completions"))
        .and(body_partial_json(serde_json::json!({
            "messages": [{"role":"system"},{"role":"user","content":[
                {"type":"text","text":"o que é isto?"},
                {"type":"image_url","image_url":{"url":"data:image/png;base64,iVBORw0KGgo"}}
            ]}]
        })))
        .respond_with(stream_response(sse(&[delta("um gato")])))
        .expect(1)
        .mount(&s)
        .await;
    let mut req = chat("cloud:openrouter/moonshotai/kimi-k2.6", "o que é isto?");
    req.images = vec!["iVBORw0KGgo".into()];
    let out = adapter(&s)
        .chat_stream(req, &|_| {}, CancellationToken::new())
        .await
        .unwrap();
    assert_eq!(out.content, "um gato");
}

#[tokio::test]
async fn tool_calls_arrive_in_fragments() {
    let s = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/chat/completions"))
        .and(body_partial_json(serde_json::json!({
            "model": "kimi-k2.6",
            "tools": [{"type":"function","function":{"name":"list_dir"}}],
            "messages": [
                {"role":"user","content":"liste"},
                {"role":"assistant","tool_calls":[{"id":"call_1_0","type":"function"}]},
                {"role":"tool","tool_call_id":"call_1_0","name":"list_dir"}
            ]
        })))
        .respond_with(stream_response(sse(&[
            serde_json::json!({"choices":[{"delta":{"content":"Vou ler."}}]}),
            serde_json::json!({"choices":[{"delta":{"tool_calls":[{"index":0,"id":"x","function":{"name":"read_file","arguments":"{\"pa"}}]}}]}),
            serde_json::json!({"choices":[{"delta":{"tool_calls":[{"index":0,"function":{"arguments":"th\":\"a.txt\"}"}}]}}]}),
            serde_json::json!({"choices":[{"delta":{},"finish_reason":"tool_calls"}],"usage":{"prompt_tokens":50,"completion_tokens":12}}),
        ])))
        .expect(1)
        .mount(&s)
        .await;
    let a = CloudAdapter::new(CloudProvider::Ollama, s.uri(), Some(KEY.into()));
    let mut assistant = AgentMessage::new("assistant", "");
    assistant.tool_calls = vec![ToolCall {
        name: "list_dir".into(),
        arguments: serde_json::json!({"path": "."}),
    }];
    let (got, on_delta) = collector();
    let out = a
        .chat_tools(
            ToolChatRequest {
                model: "cloud:ollama/kimi-k2.6".into(),
                messages: vec![
                    AgentMessage::new("user", "liste"),
                    assistant,
                    AgentMessage::tool_result("list_dir", "a.txt"),
                ],
                tools: vec![ToolSpec {
                    name: "list_dir".into(),
                    description: "Lista uma pasta".into(),
                    parameters: serde_json::json!({"type":"object"}),
                }],
                num_ctx: None,
                num_gpu: None,
                ..Default::default()
            },
            &on_delta,
            CancellationToken::new(),
        )
        .await
        .unwrap();
    assert_eq!(*got.lock().unwrap(), "Vou ler.");
    assert_eq!(out.tool_calls.len(), 1);
    assert_eq!(out.tool_calls[0].name, "read_file");
    assert_eq!(out.tool_calls[0].arguments["path"], "a.txt");
    assert_eq!(out.finish_reason.as_deref(), Some("tool_calls"));
    assert_eq!(out.prompt_tokens, Some(50));
    // Ollama Cloud is paid by plan: tokens counted, cost unknown.
    let m = a.meter();
    assert_eq!(m.prompt_tokens, 50);
    assert!(!m.cost_known);
}

#[tokio::test]
async fn missing_key_never_calls_the_provider() {
    let s = MockServer::start().await;
    Mock::given(method("POST"))
        .respond_with(ResponseTemplate::new(200))
        .expect(0)
        .mount(&s)
        .await;
    for key in [None, Some("  ".to_string())] {
        let a = CloudAdapter::new(CloudProvider::OpenRouter, s.uri(), key);
        let e = a
            .chat_stream(chat("m", "oi"), &|_| {}, CancellationToken::new())
            .await
            .unwrap_err();
        assert!(matches!(e, RuntimeError::MissingKey), "{e:?}");
        assert!(matches!(
            a.fetch_catalog().await.unwrap_err(),
            RuntimeError::MissingKey
        ));
        assert!(!a.health_check().await);
    }
}

#[tokio::test]
async fn provider_errors_are_typed() {
    let cases: [(u16, &str); 6] = [
        (
            401,
            r#"{"error":{"message":"No auth credentials found","code":401}}"#,
        ),
        (
            402,
            r#"{"error":{"message":"Insufficient credits","code":402}}"#,
        ),
        (
            404,
            r#"{"error":{"message":"No endpoints found","code":404}}"#,
        ),
        (
            429,
            r#"{"error":{"message":"Rate limit exceeded","code":429}}"#,
        ),
        (500, r#"{"error":{"message":"upstream failed"}}"#),
        (403, r#"{"error":{"message":"input was flagged"}}"#),
    ];
    for (status, body) in cases {
        let s = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/chat/completions"))
            .respond_with(ResponseTemplate::new(status).set_body_string(body))
            .mount(&s)
            .await;
        let e = adapter(&s)
            .chat_stream(
                chat("cloud:openrouter/x/y", "oi"),
                &|_| {},
                CancellationToken::new(),
            )
            .await
            .unwrap_err();
        let ok = match status {
            401 => matches!(e, RuntimeError::KeyRejected),
            402 => matches!(&e, RuntimeError::NoCredit(m) if m == "Insufficient credits"),
            404 => matches!(&e, RuntimeError::ModelNotFound(m) if m == "x/y"),
            429 => matches!(e, RuntimeError::RateLimited(_)),
            _ => matches!(&e, RuntimeError::Remote(m) if m.starts_with(&status.to_string())),
        };
        assert!(ok, "{status}: {e:?}");
        // The key never shows up in an error.
        assert!(!format!("{e} {e:?}").contains(KEY));
    }
}

#[tokio::test]
async fn error_inside_the_stream() {
    let s = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/chat/completions"))
        .respond_with(stream_response(
            "data: {\"choices\":[{\"delta\":{\"content\":\"Oi\"}}]}\n\n\
             data: {\"error\":{\"message\":\"provider overloaded\"}}\n\n"
                .into(),
        ))
        .mount(&s)
        .await;
    let e = adapter(&s)
        .chat_stream(chat("m", "oi"), &|_| {}, CancellationToken::new())
        .await
        .unwrap_err();
    assert!(matches!(&e, RuntimeError::Remote(m) if m == "provider overloaded"));
}

#[tokio::test]
async fn the_budget_caps_the_answer_and_says_so() {
    let s = MockServer::start().await;
    // $0.01 at $10 per million output tokens buys ~1000 tokens, minus the
    // prompt; the provider stops at max_tokens with "length".
    Mock::given(method("POST"))
        .and(path("/chat/completions"))
        .respond_with(|req: &Request| {
            let body: serde_json::Value = serde_json::from_slice(&req.body).unwrap();
            let max = body["max_tokens"].as_u64().unwrap();
            assert!((900..=1000).contains(&max), "max_tokens = {max}");
            stream_response(sse(&[
                delta("Uma resposta longa"),
                serde_json::json!({"choices":[{"delta":{},"finish_reason":"length"}],
                    "usage":{"prompt_tokens":10,"completion_tokens":max}}),
            ]))
        })
        .expect(1)
        .mount(&s)
        .await;
    let a = adapter(&s)
        .with_pricing(Some(Pricing {
            input_per_million: 0.0,
            output_per_million: 10.0,
        }))
        .with_budget(Some(0.01));
    let out = a
        .chat_stream(
            chat("m", "conte uma história"),
            &|_| {},
            CancellationToken::new(),
        )
        .await
        .unwrap();
    assert_eq!(out.done_reason.as_deref(), Some("spend_limit"));
    assert_eq!(out.content, "Uma resposta longa");
    assert!(!out.cancelled);
    assert!(a.meter().limited);
    assert!(a.meter().cost_usd <= 0.01);
}

#[tokio::test]
async fn the_budget_stops_a_provider_that_ignores_max_tokens() {
    let s = MockServer::start().await;
    let long: Vec<serde_json::Value> = (0..200).map(|_| delta(&"x".repeat(100))).collect();
    Mock::given(method("POST"))
        .and(path("/chat/completions"))
        .respond_with(stream_response(sse(&long)))
        .mount(&s)
        .await;
    let a = CloudAdapter::new(CloudProvider::Custom, s.uri(), None)
        .with_pricing(Some(Pricing {
            input_per_million: 0.0,
            output_per_million: 1000.0,
        }))
        // $0.1 at $1000/M buys 100 tokens ≈ 350 characters.
        .with_budget(Some(0.1));
    let out = a
        .chat_stream(chat("m", "oi"), &|_| {}, CancellationToken::new())
        .await
        .unwrap();
    assert_eq!(out.done_reason.as_deref(), Some("spend_limit"));
    assert!(
        out.content.len() < 1000,
        "stopped early: {}",
        out.content.len()
    );
}

#[tokio::test]
async fn an_exhausted_budget_refuses_before_sending() {
    let s = MockServer::start().await;
    Mock::given(method("POST"))
        .respond_with(ResponseTemplate::new(200))
        .expect(0)
        .mount(&s)
        .await;
    let a = adapter(&s)
        .with_pricing(Some(Pricing {
            input_per_million: 1.0,
            output_per_million: 1.0,
        }))
        .with_budget(Some(0.0));
    let e = a
        .chat_stream(chat("m", "oi"), &|_| {}, CancellationToken::new())
        .await
        .unwrap_err();
    assert!(matches!(e, RuntimeError::SpendLimit));
    let e = a
        .chat_tools(
            ToolChatRequest {
                model: "m".into(),
                messages: vec![AgentMessage::new("user", "oi")],
                tools: Vec::new(),
                num_ctx: None,
                num_gpu: None,
                ..Default::default()
            },
            &|_| {},
            CancellationToken::new(),
        )
        .await
        .unwrap_err();
    assert!(matches!(e, RuntimeError::SpendLimit));
}

#[tokio::test]
async fn the_budget_spans_every_agent_step() {
    let s = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/chat/completions"))
        .respond_with(stream_response(sse(&[
            serde_json::json!({"choices":[{"delta":{"tool_calls":[{"index":0,"function":{"name":"ls","arguments":"{}"}}]}}]}),
            serde_json::json!({"choices":[{"delta":{},"finish_reason":"tool_calls"}],
                "usage":{"prompt_tokens":1000,"completion_tokens":100,"cost":0.006}}),
        ])))
        .expect(1)
        .mount(&s)
        .await;
    let a = adapter(&s)
        .with_pricing(Some(Pricing {
            input_per_million: 5.0,
            output_per_million: 10.0,
        }))
        .with_budget(Some(0.0065));
    let step = || ToolChatRequest {
        model: "m".into(),
        messages: vec![AgentMessage::new("user", "organize")],
        tools: Vec::new(),
        num_ctx: None,
        num_gpu: None,
        ..Default::default()
    };
    assert_eq!(
        a.chat_tools(step(), &|_| {}, CancellationToken::new())
            .await
            .unwrap()
            .tool_calls
            .len(),
        1
    );
    // $0.006 spent: the $0.0005 left does not buy an answer, so the second
    // step is refused without calling the provider.
    let e = a
        .chat_tools(step(), &|_| {}, CancellationToken::new())
        .await
        .unwrap_err();
    assert!(matches!(e, RuntimeError::SpendLimit));
    assert!(a.meter().limited);
}

#[tokio::test]
async fn cancel_keeps_the_partial_answer() {
    let s = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/chat/completions"))
        .respond_with(
            stream_response(sse(&[delta("parcial")]))
                .set_delay(std::time::Duration::from_millis(300)),
        )
        .mount(&s)
        .await;
    let token = CancellationToken::new();
    token.cancel();
    let out = adapter(&s)
        .chat_stream(chat("m", "oi"), &|_| {}, token)
        .await
        .unwrap();
    assert!(out.cancelled);
}

#[tokio::test]
async fn openrouter_catalog() {
    let s = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/models"))
        .respond_with(ResponseTemplate::new(200).set_body_string(
            r#"{"data":[{"id":"z-ai/glm-5.3","name":"Z.ai: GLM 5.3","context_length":1048576,
               "architecture":{"input_modalities":["text"],"output_modalities":["text"]},
               "pricing":{"prompt":"0.00000008","completion":"0.0000036"},
               "supported_parameters":["tools","reasoning"],"hugging_face_id":"zai-org/GLM-5.3"}]}"#,
        ))
        .mount(&s)
        .await;
    let cards = adapter(&s).fetch_catalog().await.unwrap();
    assert_eq!(cards.len(), 1);
    let c = &cards[0];
    assert_eq!(c.reference, "cloud:openrouter/z-ai/glm-5.3");
    assert_eq!(c.display_name(), "GLM-5.3");
    assert!(c.has_role(ModelRole::Coding));
    assert!((c.pricing.unwrap().output_per_million - 3.6).abs() < 1e-9);
}

#[tokio::test]
async fn ollama_catalog_reads_tags_and_show() {
    let s = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/api/tags"))
        .and(header("authorization", format!("Bearer {KEY}").as_str()))
        .respond_with(ResponseTemplate::new(200).set_body_string(
            r#"{"models":[{"name":"deepseek-v4-pro:0813","capabilities":["completion","tools","thinking"]},
                          {"name":"gpt-oss:120b","capabilities":["completion","tools","thinking"]}]}"#,
        ))
        .mount(&s)
        .await;
    Mock::given(method("POST"))
        .and(path("/api/show"))
        .and(body_partial_json(serde_json::json!({"model":"deepseek-v4-pro:0813"})))
        .respond_with(ResponseTemplate::new(200).set_body_string(
            r#"{"model_info":{"general.parameter_count":1650497936906,"deepseek4.context_length":1048576}}"#,
        ))
        .mount(&s)
        .await;
    Mock::given(method("POST"))
        .and(path("/api/show"))
        .respond_with(ResponseTemplate::new(500))
        .mount(&s)
        .await;
    let a = CloudAdapter::new(
        CloudProvider::Ollama,
        format!("{}/v1", s.uri()),
        Some(KEY.into()),
    );
    let cards = a.fetch_catalog().await.unwrap();
    assert_eq!(cards.len(), 2);
    assert_eq!(cards[0].reference, "cloud:ollama/deepseek-v4-pro:0813");
    assert_eq!(cards[0].context_length, Some(1_048_576));
    assert_eq!(cards[0].parameters_b, Some(1650.5));
    assert_eq!(cards[0].curated.as_ref().unwrap().family, "deepseek-v4-pro");
    // `/api/show` failed: curated size, no context.
    assert_eq!(cards[1].parameters_b, Some(117.0));
    assert_eq!(cards[1].context_length, None);
}

#[tokio::test]
async fn catalog_with_a_refused_key() {
    let s = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/models"))
        .respond_with(
            ResponseTemplate::new(401).set_body_string(r#"{"error":{"message":"bad key"}}"#),
        )
        .mount(&s)
        .await;
    assert!(matches!(
        adapter(&s).fetch_catalog().await.unwrap_err(),
        RuntimeError::KeyRejected
    ));
}

#[tokio::test]
async fn effort_and_fast_mode_in_each_dialect() {
    let s = MockServer::start().await;
    // OpenRouter: `reasoning.effort` and the fastest provider.
    Mock::given(method("POST"))
        .and(path("/chat/completions"))
        .and(body_partial_json(serde_json::json!({
            "model": "z-ai/glm-5.3",
            "reasoning": {"effort": "high"},
            "provider": {"sort": "throughput"}
        })))
        .respond_with(stream_response(sse(&[delta("ok")])))
        .expect(1)
        .mount(&s)
        .await;
    let a = adapter(&s).with_effort(Some(Effort::High)).with_fast(true);
    a.chat_stream(
        chat("cloud:openrouter/z-ai/glm-5.3", "oi"),
        &|_| {},
        CancellationToken::new(),
    )
    .await
    .unwrap();

    // Ollama: `reasoning_effort`, "none" turns thinking off; no fast mode.
    let o = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/chat/completions"))
        .respond_with(|req: &Request| {
            let body: serde_json::Value = serde_json::from_slice(&req.body).unwrap();
            assert_eq!(body["reasoning_effort"], "none");
            assert!(body.get("provider").is_none());
            assert!(body.get("reasoning").is_none());
            stream_response(sse(&[delta("ok")]))
        })
        .expect(1)
        .mount(&o)
        .await;
    let mut req = chat("cloud:ollama/deepseek-v4-pro:0813", "oi");
    req.effort = Some(Effort::Off);
    CloudAdapter::new(CloudProvider::Ollama, o.uri(), Some(KEY.into()))
        .with_fast(true)
        .chat_stream(req, &|_| {}, CancellationToken::new())
        .await
        .unwrap();
}

#[tokio::test]
async fn local_effort_goes_to_the_chat_template() {
    let s = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/v1/chat/completions"))
        .and(body_partial_json(serde_json::json!({
            "chat_template_kwargs": {"reasoning_effort": "low"}
        })))
        .respond_with(stream_response(sse(&[delta("ok")])))
        .expect(1)
        .mount(&s)
        .await;
    Mock::given(method("POST"))
        .and(path("/v1/chat/completions"))
        .and(body_partial_json(serde_json::json!({
            "chat_template_kwargs": {"enable_thinking": false}
        })))
        .respond_with(stream_response(sse(&[delta("ok")])))
        .expect(1)
        .mount(&s)
        .await;
    let a = LlamaCppAdapter::new(s.uri());
    let mut req = chat("gpt-oss-20b", "oi");
    req.effort = Some(Effort::Low);
    a.chat_stream(req, &|_| {}, CancellationToken::new())
        .await
        .unwrap();
    let mut req = chat("qwen3-8b", "oi");
    req.effort = Some(Effort::Off);
    req.think = Some(true);
    a.chat_stream(req, &|_| {}, CancellationToken::new())
        .await
        .unwrap();
}

#[tokio::test]
async fn openrouter_usage_from_the_key() {
    let s = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/key"))
        .and(header("authorization", format!("Bearer {KEY}").as_str()))
        .respond_with(ResponseTemplate::new(200).set_body_string(
            r#"{"data":{"limit":10,"limit_remaining":7.5,"limit_reset":"daily","usage":40,
                "usage_daily":2.5,"usage_weekly":6,"usage_monthly":40,"is_free_tier":false}}"#,
        ))
        .expect(1)
        .mount(&s)
        .await;
    let u = adapter(&s).fetch_usage().await.unwrap();
    assert_eq!(u.bars[0].label, "Limite da chave (por dia)");
    assert_eq!(u.bars[0].used, 2.5);
    assert_eq!(u.bars[0].limit, Some(10.0));
    assert!(u.bars[0].resets_at.is_some());
}

#[tokio::test]
async fn ollama_usage_from_balance_and_usage() {
    let s = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/api/balance"))
        .respond_with(ResponseTemplate::new(200).set_body_string(
            r#"{"included":{"balance_usd":90,"allowance_usd":100,"period":{"from":"2026-10-15T09:30:00Z","until":"2026-11-15T09:30:00Z"}}}"#,
        ))
        .mount(&s)
        .await;
    Mock::given(method("GET"))
        .and(path("/api/usage"))
        .respond_with(
            ResponseTemplate::new(200)
                .set_body_string(r#"{"range":"24h","totals":{"usage_usd":0.42}}"#),
        )
        .mount(&s)
        .await;
    let a = CloudAdapter::new(
        CloudProvider::Ollama,
        format!("{}/v1", s.uri()),
        Some(KEY.into()),
    );
    let u = a.fetch_usage().await.unwrap();
    assert_eq!(u.bars.len(), 2);
    assert_eq!(u.bars[0].used, 10.0);
    assert_eq!(u.bars[1].used, 0.42);
    assert_eq!(u.bars[1].limit, None);
    // A compatible provider has no usage API: nothing invented.
    let c = CloudAdapter::new(CloudProvider::Custom, s.uri(), None);
    assert!(matches!(
        c.fetch_usage().await,
        Err(RuntimeError::Unsupported(_))
    ));
}

// ------------------------------------------------------------ Anthropic (Claude)

fn named(event: &str, data: serde_json::Value) -> String {
    format!("event: {event}\ndata: {data}\n\n")
}

fn tool_request(model: &str, extra_args: serde_json::Value) -> ToolChatRequest {
    let mut assistant = AgentMessage::new("assistant", "");
    assistant.tool_calls = vec![ToolCall {
        name: "list_dir".into(),
        arguments: extra_args,
    }];
    ToolChatRequest {
        model: model.into(),
        messages: vec![
            AgentMessage::new("user", "liste"),
            assistant,
            AgentMessage::tool_result("list_dir", "a.txt"),
        ],
        tools: vec![ToolSpec {
            name: "list_dir".into(),
            description: "Lista uma pasta".into(),
            parameters: serde_json::json!({"type":"object"}),
        }],
        num_ctx: None,
        num_gpu: None,
        ..Default::default()
    }
}

#[tokio::test]
async fn claude_streams_thinking_text_and_cost() {
    let s = MockServer::start().await;
    let body = [
        named("message_start", serde_json::json!({"type":"message_start","message":{"usage":{"input_tokens":100,"cache_read_input_tokens":20}}})),
        named("content_block_start", serde_json::json!({"type":"content_block_start","index":0,"content_block":{"type":"thinking","thinking":""}})),
        named("content_block_delta", serde_json::json!({"type":"content_block_delta","index":0,"delta":{"type":"thinking_delta","thinking":"pensando"}})),
        named("content_block_start", serde_json::json!({"type":"content_block_start","index":1,"content_block":{"type":"text","text":""}})),
        named("content_block_delta", serde_json::json!({"type":"content_block_delta","index":1,"delta":{"type":"text_delta","text":"Olá!"}})),
        named("ping", serde_json::json!({"type":"ping"})),
        named("message_delta", serde_json::json!({"type":"message_delta","delta":{"stop_reason":"end_turn"},"usage":{"output_tokens":30}})),
        named("message_stop", serde_json::json!({"type":"message_stop"})),
    ]
    .concat();
    Mock::given(method("POST"))
        .and(path("/messages"))
        .and(header("x-api-key", KEY))
        .and(header("anthropic-version", "2026-10-21"))
        .and(body_partial_json(serde_json::json!({
            "model": "claude-opus-5-5",
            "system": [{"type": "text", "text": "Seja breve.", "cache_control": {"type": "ephemeral"}}],
            "stream": true,
            "output_config": {"effort": "low"},
            "thinking": {"type": "adaptive"}
        })))
        .respond_with(move |req: &Request| {
            let b: serde_json::Value = serde_json::from_slice(&req.body).unwrap();
            assert!(
                b.get("temperature").is_none(),
                "2026-10-21 rejects sampling"
            );
            assert!(b["max_tokens"].as_u64().unwrap() > 0);
            assert_eq!(b["messages"][0]["role"], "user");
            stream_response(body.clone())
        })
        .expect(1)
        .mount(&s)
        .await;
    let a = CloudAdapter::new(CloudProvider::Anthropic, s.uri(), Some(KEY.into())).with_pricing(
        Some(Pricing {
            input_per_million: 4.0,
            output_per_million: 20.0,
        }),
    );
    let mut req = chat("cloud:anthropic/claude-opus-5-5", "oi");
    req.effort = Some(Effort::Low);
    let (got, on_delta) = collector();
    let out = a
        .chat_stream(req, &on_delta, CancellationToken::new())
        .await
        .unwrap();
    assert_eq!(out.content, "<think>pensando</think>Olá!");
    assert_eq!(*got.lock().unwrap(), out.content);
    assert_eq!(out.prompt_tokens, Some(120));
    assert_eq!(out.completion_tokens, Some(30));
    assert_eq!(out.done_reason.as_deref(), Some("stop"));
    let m = a.meter();
    // The 20 tokens read from the prompt cache cost a tenth.
    assert_eq!(m.cache.read, 20);
    assert!((m.cost_usd - (100.0 * 4.0 + 20.0 * 0.4 + 30.0 * 20.0) / 1e6).abs() < 1e-12);
}

#[tokio::test]
async fn claude_marks_the_stable_prefix_for_the_prompt_cache() {
    let s = MockServer::start().await;
    let body = [
        named("message_start", serde_json::json!({"type":"message_start","message":{"usage":{
            "input_tokens":50,"cache_read_input_tokens":9000,"cache_creation_input_tokens":1000}}})),
        named("content_block_start", serde_json::json!({"type":"content_block_start","index":0,"content_block":{"type":"text","text":""}})),
        named("content_block_delta", serde_json::json!({"type":"content_block_delta","index":0,"delta":{"type":"text_delta","text":"Certo."}})),
        named("message_delta", serde_json::json!({"type":"message_delta","delta":{"stop_reason":"end_turn"},"usage":{"output_tokens":10}})),
    ]
    .concat();
    let seen: Arc<Mutex<Option<serde_json::Value>>> = Arc::new(Mutex::new(None));
    let keep = seen.clone();
    Mock::given(method("POST"))
        .and(path("/messages"))
        .respond_with(move |req: &Request| {
            let b: serde_json::Value = serde_json::from_slice(&req.body).unwrap();
            *keep.lock().unwrap() = Some(b);
            stream_response(body.clone())
        })
        .expect(1)
        .mount(&s)
        .await;
    let a = CloudAdapter::new(CloudProvider::Anthropic, s.uri(), Some(KEY.into())).with_pricing(
        Some(Pricing {
            input_per_million: 3.0,
            output_per_million: 15.0,
        }),
    );
    let mut req = chat("cloud:anthropic/claude-sonnet-5-5", "e agora?");
    req.messages[0].content =
        format!("Regras estáveis.\n\n{TURN_CONTEXT_LABEL} (posto pelo app):\n(Relógio: 14:32.)");
    req.messages.insert(
        1,
        ChatMessage {
            role: ChatRole::User,
            content: "primeira pergunta".into(),
        },
    );
    req.messages.insert(
        2,
        ChatMessage {
            role: ChatRole::Assistant,
            content: "primeira resposta".into(),
        },
    );
    let tools = vec![ToolSpec {
        name: "list_dir".into(),
        description: "Lista uma pasta".into(),
        parameters: serde_json::json!({"type":"object"}),
    }];
    let (_, on_delta) = collector();
    let out = a
        .chat_tools(
            ToolChatRequest::from_chat(&req, tools),
            &on_delta,
            CancellationToken::new(),
        )
        .await
        .unwrap();
    assert_eq!(out.content, "Certo.");
    let b = seen.lock().unwrap().clone().unwrap();
    let mark = serde_json::json!({"type": "ephemeral"});
    // The stable system prompt is cached; the turn's clock comes after it.
    assert_eq!(b["system"][0]["text"], "Regras estáveis.");
    assert_eq!(b["system"][0]["cache_control"], mark);
    assert!(b["system"][1]["text"]
        .as_str()
        .unwrap()
        .starts_with(TURN_CONTEXT_LABEL));
    assert!(b["system"][1].get("cache_control").is_none());
    // The history before the latest question is cached; the question not.
    let msgs = b["messages"].as_array().unwrap();
    assert_eq!(msgs.len(), 3);
    assert_eq!(msgs[1]["role"], "assistant");
    assert_eq!(msgs[1]["content"][0]["cache_control"], mark);
    assert!(msgs[2]["content"][0].get("cache_control").is_none());
    // Tools come before the system prompt: its mark covers them.
    assert!(b["tools"][0].get("cache_control").is_none());
    // At most 4 breakpoints.
    assert!(b.to_string().matches("cache_control").count() <= 4);
    // Usage: the prompt is what was sent plus what the cache served and
    // stored, each at its own price.
    assert_eq!(out.prompt_tokens, Some(10_050));
    let m = a.meter();
    assert_eq!(m.cache.read, 9000);
    assert_eq!(m.cache.written, 1000);
    let want = (50.0 * 3.0 + 9000.0 * 0.3 + 1000.0 * 3.75 + 10.0 * 15.0) / 1e6;
    assert!(
        (m.cost_usd - want).abs() < 1e-12,
        "{} vs {want}",
        m.cost_usd
    );
}

#[tokio::test]
async fn claude_with_tools_and_no_system_caches_the_tools() {
    let s = MockServer::start().await;
    let body = [
        named("message_start", serde_json::json!({"type":"message_start","message":{"usage":{"input_tokens":5}}})),
        named("message_delta", serde_json::json!({"type":"message_delta","delta":{"stop_reason":"end_turn"},"usage":{"output_tokens":1}})),
    ]
    .concat();
    Mock::given(method("POST"))
        .and(path("/messages"))
        .and(body_partial_json(serde_json::json!({
            "tools": [{"name": "list_dir", "cache_control": {"type": "ephemeral"}}]
        })))
        .respond_with(move |req: &Request| {
            let b: serde_json::Value = serde_json::from_slice(&req.body).unwrap();
            assert!(b.get("system").is_none());
            // A single user turn: nothing before it to cache.
            assert!(!b["messages"].to_string().contains("cache_control"));
            stream_response(body.clone())
        })
        .expect(1)
        .mount(&s)
        .await;
    let a = CloudAdapter::new(CloudProvider::Anthropic, s.uri(), Some(KEY.into()));
    let mut req = tool_request("cloud:anthropic/claude-haiku-5-5", serde_json::json!({}));
    req.messages.truncate(1);
    let (_, on_delta) = collector();
    a.chat_tools(req, &on_delta, CancellationToken::new())
        .await
        .unwrap();
}

#[tokio::test]
async fn claude_tool_use_and_results() {
    let s = MockServer::start().await;
    let body = [
        named("message_start", serde_json::json!({"type":"message_start","message":{"usage":{"input_tokens":50}}})),
        named("content_block_start", serde_json::json!({"type":"content_block_start","index":0,"content_block":{"type":"tool_use","id":"toolu_x","name":"read_file","input":{}}})),
        named("content_block_delta", serde_json::json!({"type":"content_block_delta","index":0,"delta":{"type":"input_json_delta","partial_json":"{\"path\":"}})),
        named("content_block_delta", serde_json::json!({"type":"content_block_delta","index":0,"delta":{"type":"input_json_delta","partial_json":"\"a.txt\"}"}})),
        named("message_delta", serde_json::json!({"type":"message_delta","delta":{"stop_reason":"tool_use"},"usage":{"output_tokens":9}})),
    ]
    .concat();
    Mock::given(method("POST"))
        .and(path("/messages"))
        .and(body_partial_json(serde_json::json!({
            "tools": [{"name": "list_dir", "input_schema": {"type": "object"}}],
            "messages": [
                {"role": "user"},
                {"role": "assistant", "content": [{"type": "tool_use", "id": "toolu_1_0", "name": "list_dir"}]},
                {"role": "user", "content": [{"type": "tool_result", "tool_use_id": "toolu_1_0", "content": "a.txt"}]}
            ]
        })))
        .respond_with(stream_response(body))
        .expect(1)
        .mount(&s)
        .await;
    let out = CloudAdapter::new(CloudProvider::Anthropic, s.uri(), Some(KEY.into()))
        .chat_tools(
            tool_request(
                "cloud:anthropic/claude-sonnet-5-5",
                serde_json::json!({"path": "."}),
            ),
            &|_| {},
            CancellationToken::new(),
        )
        .await
        .unwrap();
    assert_eq!(out.tool_calls.len(), 1);
    assert_eq!(out.tool_calls[0].name, "read_file");
    assert_eq!(out.tool_calls[0].arguments["path"], "a.txt");
}

#[tokio::test]
async fn claude_errors() {
    let cases: [(u16, &str, &str); 3] = [
        (
            401,
            r#"{"type":"error","error":{"type":"authentication_error","message":"invalid x-api-key"}}"#,
            "key",
        ),
        (
            400,
            r#"{"type":"error","error":{"type":"invalid_request_error","message":"Your credit balance is too low to access the Anthropic API."}}"#,
            "credit",
        ),
        (
            529,
            r#"{"type":"error","error":{"type":"overloaded_error","message":"Overloaded"}}"#,
            "busy",
        ),
    ];
    for (status, body, check) in cases {
        let s = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/messages"))
            .respond_with(ResponseTemplate::new(status).set_body_string(body))
            .mount(&s)
            .await;
        let e = CloudAdapter::new(CloudProvider::Anthropic, s.uri(), Some(KEY.into()))
            .chat_stream(
                chat("cloud:anthropic/claude-haiku-5-5", "oi"),
                &|_| {},
                CancellationToken::new(),
            )
            .await
            .unwrap_err();
        let ok = match check {
            "key" => matches!(e, RuntimeError::KeyRejected),
            "credit" => matches!(e, RuntimeError::NoCredit(_)),
            _ => matches!(e, RuntimeError::RateLimited(_)),
        };
        assert!(ok, "{status}: {e:?}");
    }
    // An error event in the middle of the stream.
    let s = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/messages"))
        .respond_with(stream_response(named(
            "error",
            serde_json::json!({"type":"error","error":{"type":"overloaded_error","message":"Overloaded"}}),
        )))
        .mount(&s)
        .await;
    let e = CloudAdapter::new(CloudProvider::Anthropic, s.uri(), Some(KEY.into()))
        .chat_stream(chat("m", "oi"), &|_| {}, CancellationToken::new())
        .await
        .unwrap_err();
    assert!(matches!(e, RuntimeError::RateLimited(_)));
}

#[tokio::test]
async fn claude_budget_and_fast_mode() {
    let s = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/messages"))
        .and(header("anthropic-beta", "fast-mode-2026-02-01"))
        .and(body_partial_json(serde_json::json!({"speed": "fast"})))
        .respond_with(|req: &Request| {
            let b: serde_json::Value = serde_json::from_slice(&req.body).unwrap();
            // Fast mode doubles the price: $0.01 at $40/M output buys 250 tokens.
            assert!(b["max_tokens"].as_u64().unwrap() <= 250, "{}", b["max_tokens"]);
            stream_response(
                named("content_block_delta", serde_json::json!({"type":"content_block_delta","index":0,"delta":{"type":"text_delta","text":"..."}}))
                    + &named("message_delta", serde_json::json!({"type":"message_delta","delta":{"stop_reason":"max_tokens"},"usage":{"output_tokens":240}})),
            )
        })
        .expect(1)
        .mount(&s)
        .await;
    let a = CloudAdapter::new(CloudProvider::Anthropic, s.uri(), Some(KEY.into()))
        .with_pricing(Some(Pricing {
            input_per_million: 0.0,
            output_per_million: 20.0,
        }))
        .with_budget(Some(0.01))
        .with_fast(true);
    let out = a
        .chat_stream(
            chat("cloud:anthropic/claude-opus-5-5", "oi"),
            &|_| {},
            CancellationToken::new(),
        )
        .await
        .unwrap();
    assert_eq!(out.done_reason.as_deref(), Some("spend_limit"));
}

#[tokio::test]
async fn claude_catalog_reads_capabilities_and_known_prices() {
    let s = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/models"))
        .and(header("x-api-key", KEY))
        .respond_with(ResponseTemplate::new(200).set_body_string(
            r#"{"data":[
              {"id":"claude-opus-5-5","display_name":"Claude Opus 5.5","max_input_tokens":1000000,"max_tokens":128000,
               "capabilities":{"image_input":{"supported":true},
                 "thinking":{"supported":true,"types":{"enabled":{"supported":false},"adaptive":{"supported":true}}},
                 "effort":{"supported":true,"low":{"supported":true},"medium":{"supported":true},"high":{"supported":true},"xhigh":{"supported":true},"max":{"supported":true}}}},
              {"id":"claude-haiku-4-5","display_name":"Claude Haiku 4.5","max_input_tokens":200000,"max_tokens":64000,
               "capabilities":{"image_input":{"supported":true},
                 "thinking":{"supported":true,"types":{"enabled":{"supported":true},"adaptive":{"supported":false}}},
                 "effort":{"supported":false}}}],
              "has_more":false,"last_id":"claude-haiku-4-5"}"#,
        ))
        .expect(1)
        .mount(&s)
        .await;
    let cards = CloudAdapter::new(CloudProvider::Anthropic, s.uri(), Some(KEY.into()))
        .fetch_catalog()
        .await
        .unwrap();
    let opus = &cards[0];
    assert_eq!(opus.reference, "cloud:anthropic/claude-opus-5-5");
    assert_eq!(opus.context_length, Some(1_000_000));
    assert!(opus.input.image && opus.tools && opus.fast_mode);
    let p = opus.pricing.unwrap();
    assert_eq!((p.input_per_million, p.output_per_million), (4.0, 20.0));
    let e = opus.effort.as_ref().unwrap();
    assert_eq!(e.levels.len(), 5);
    assert!(!e.accepts(Effort::Off), "Opus 5.5 cannot turn thinking off");
    assert_eq!(opus.curated.as_ref().unwrap().family, "claude-opus-5-5");
    let haiku = &cards[1];
    assert_eq!(
        haiku.effort.as_ref().unwrap().levels,
        vec![Effort::Off, Effort::On]
    );
    assert!(!haiku.fast_mode);
}

// ------------------------------------------------------------ OpenAI (Responses API)

fn events(evs: &[serde_json::Value]) -> String {
    evs.iter()
        .map(|e| {
            format!(
                "event: {}\ndata: {e}\n\n",
                e["type"].as_str().unwrap_or_default()
            )
        })
        .collect()
}

#[tokio::test]
async fn openai_responses_stream_text() {
    let s = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/responses"))
        .and(header("authorization", format!("Bearer {KEY}").as_str()))
        .and(body_partial_json(serde_json::json!({
            "model": "gpt-6-luna",
            "store": false,
            "instructions": "Seja breve.",
            "reasoning": {"effort": "high"},
            "input": [{"role": "user", "content": "oi"}]
        })))
        .respond_with(stream_response(events(&[
            serde_json::json!({"type":"response.created","response":{}}),
            serde_json::json!({"type":"response.reasoning_summary_text.delta","delta":"plano"}),
            serde_json::json!({"type":"response.output_text.delta","delta":"Oi"}),
            serde_json::json!({"type":"response.output_text.delta","delta":"!"}),
            serde_json::json!({"type":"response.completed","response":{"usage":{"input_tokens":12,"output_tokens":4}}}),
        ])))
        .expect(1)
        .mount(&s)
        .await;
    let a = CloudAdapter::new(CloudProvider::OpenAi, s.uri(), Some(KEY.into()))
        .with_effort(Some(Effort::High));
    let out = a
        .chat_stream(
            chat("cloud:openai/gpt-6-luna", "oi"),
            &|_| {},
            CancellationToken::new(),
        )
        .await
        .unwrap();
    assert_eq!(out.content, "<think>plano</think>Oi!");
    assert_eq!(out.prompt_tokens, Some(12));
}

#[tokio::test]
async fn openai_responses_tool_calls() {
    let s = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/responses"))
        .and(body_partial_json(serde_json::json!({
            "tools": [{"type": "function", "name": "list_dir"}],
            "input": [
                {"role": "user"},
                {"type": "function_call", "call_id": "call_1_0", "name": "list_dir"},
                {"type": "function_call_output", "call_id": "call_1_0", "output": "a.txt"}
            ]
        })))
        .respond_with(stream_response(events(&[
            serde_json::json!({"type":"response.output_item.added","output_index":1,
                "item":{"type":"function_call","call_id":"call_abc","name":"read_file","arguments":""}}),
            serde_json::json!({"type":"response.function_call_arguments.delta","output_index":1,"delta":"{\"path\":"}),
            serde_json::json!({"type":"response.function_call_arguments.delta","output_index":1,"delta":"\"b.txt\"}"}),
            serde_json::json!({"type":"response.completed","response":{"usage":{"input_tokens":30,"output_tokens":8}}}),
        ])))
        .expect(1)
        .mount(&s)
        .await;
    let out = CloudAdapter::new(CloudProvider::OpenAi, s.uri(), Some(KEY.into()))
        .chat_tools(
            tool_request("cloud:openai/gpt-6.1-sol", serde_json::json!({"path": "."})),
            &|_| {},
            CancellationToken::new(),
        )
        .await
        .unwrap();
    assert_eq!(out.tool_calls[0].name, "read_file");
    assert_eq!(out.tool_calls[0].arguments["path"], "b.txt");
}

#[tokio::test]
async fn openai_no_quota_and_catalog_filter() {
    let s = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/responses"))
        .respond_with(ResponseTemplate::new(429).set_body_string(
            r#"{"error":{"message":"You exceeded your current quota, please check your plan and billing details.","type":"insufficient_quota"}}"#,
        ))
        .mount(&s)
        .await;
    Mock::given(method("GET"))
        .and(path("/models"))
        .respond_with(ResponseTemplate::new(200).set_body_string(
            r#"{"object":"list","data":[{"id":"gpt-6.1-sol","object":"model"},{"id":"gpt-image-2","object":"model"},
               {"id":"whisper-1","object":"model"},{"id":"text-embedding-3-large","object":"model"},{"id":"gpt-6-luna","object":"model"}]}"#,
        ))
        .mount(&s)
        .await;
    let a = CloudAdapter::new(CloudProvider::OpenAi, s.uri(), Some(KEY.into()));
    let e = a
        .chat_stream(
            chat("cloud:openai/gpt-6-luna", "oi"),
            &|_| {},
            CancellationToken::new(),
        )
        .await
        .unwrap_err();
    assert!(matches!(e, RuntimeError::NoCredit(_)), "{e:?}");
    let cards = a.fetch_catalog().await.unwrap();
    let ids: Vec<&str> = cards.iter().map(|c| c.id.as_str()).collect();
    assert_eq!(ids, vec!["gpt-6.1-sol", "gpt-6-luna"]);
    assert_eq!(cards[0].display_name(), "GPT-6.1 Sol");
    let p = cards[0].pricing.unwrap();
    assert_eq!((p.input_per_million, p.output_per_million), (2.0, 10.0));
    assert!(cards[1].effort.as_ref().unwrap().accepts(Effort::Off));
}

// ------------------------------------------------------------ Google (Gemini)

#[tokio::test]
async fn gemini_echoes_thought_signatures_between_agent_steps() {
    let s = MockServer::start().await;
    let first = sse(&[
        serde_json::json!({"choices":[{"delta":{"tool_calls":[{"index":0,"id":"c1","type":"function",
        "function":{"name":"list_dir","arguments":"{\"path\":\".\"}"},
        "extra_content":{"google":{"thought_signature":"SIG123"}}}]},"finish_reason":"tool_calls"}]}),
    ]);
    let second = sse(&[delta("Pronto.")]);
    let calls = Arc::new(Mutex::new(0));
    let c = calls.clone();
    Mock::given(method("POST"))
        .and(path("/chat/completions"))
        .and(header("authorization", format!("Bearer {KEY}").as_str()))
        .respond_with(move |req: &Request| {
            let b: serde_json::Value = serde_json::from_slice(&req.body).unwrap();
            let mut n = c.lock().unwrap();
            *n += 1;
            if *n == 1 {
                assert_eq!(b["model"], "gemini-3.8-flash");
                stream_response(first.clone())
            } else {
                // The assistant turn carries the signature back.
                assert_eq!(
                    b["messages"][1]["tool_calls"][0]["extra_content"]["google"]
                        ["thought_signature"],
                    "SIG123"
                );
                stream_response(second.clone())
            }
        })
        .expect(2)
        .mount(&s)
        .await;
    let a = CloudAdapter::new(CloudProvider::Google, s.uri(), Some(KEY.into()));
    let tool = ToolSpec {
        name: "list_dir".into(),
        description: "Lista".into(),
        parameters: serde_json::json!({"type":"object"}),
    };
    let step = |messages: Vec<AgentMessage>| ToolChatRequest {
        model: "cloud:google/gemini-3.8-flash".into(),
        messages,
        tools: vec![tool.clone()],
        num_ctx: None,
        num_gpu: None,
        ..Default::default()
    };
    let mut history = vec![AgentMessage::new("user", "liste")];
    let out = a
        .chat_tools(step(history.clone()), &|_| {}, CancellationToken::new())
        .await
        .unwrap();
    let mut assistant = AgentMessage::new("assistant", "");
    assistant.tool_calls = out.tool_calls;
    history.push(assistant);
    history.push(AgentMessage::tool_result("list_dir", "a.txt"));
    let out = a
        .chat_tools(step(history), &|_| {}, CancellationToken::new())
        .await
        .unwrap();
    assert_eq!(out.content, "Pronto.");
}

#[tokio::test]
async fn gemini_catalog_strips_the_models_prefix() {
    let s = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/models"))
        .respond_with(ResponseTemplate::new(200).set_body_string(
            r#"{"object":"list","data":[{"id":"models/gemini-3.8-flash","object":"model","owned_by":"google"},
               {"id":"models/gemini-embedding-001","object":"model"},{"id":"models/imagen-4.0-generate-001","object":"model"}]}"#,
        ))
        .mount(&s)
        .await;
    let cards = CloudAdapter::new(CloudProvider::Google, s.uri(), Some(KEY.into()))
        .fetch_catalog()
        .await
        .unwrap();
    assert_eq!(cards.len(), 1);
    assert_eq!(cards[0].reference, "cloud:google/gemini-3.8-flash");
    assert!(cards[0].pricing.is_some() && cards[0].input.image);
    assert_eq!(
        cards[0].curated.as_ref().unwrap().family,
        "gemini-3.8-flash"
    );
}

/// A chat turn with tools on offer keeps what plain chat sends: effort,
/// temperature, the answer cap, the image on the last user turn, the web
/// context folded into it; and the reasoning is shown.
#[tokio::test]
async fn a_chat_turn_with_tools_keeps_the_chat_settings() {
    let s = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/chat/completions"))
        .respond_with(|req: &Request| {
            let b: serde_json::Value = serde_json::from_slice(&req.body).unwrap();
            assert_eq!(b["reasoning"]["effort"], "high", "{b}");
            assert!((b["temperature"].as_f64().unwrap() - 0.3).abs() < 1e-6);
            assert_eq!(b["max_tokens"], 500);
            assert_eq!(b["tools"][0]["function"]["name"], "app_open");
            let msgs = b["messages"].as_array().unwrap();
            assert_eq!(msgs[0]["role"], "system");
            // The web context in the middle went into the user turn.
            assert_eq!(msgs.len(), 2, "{b}");
            let parts = msgs[1]["content"].as_array().unwrap();
            assert!(parts[0]["text"].as_str().unwrap().contains("Fonte: web"));
            assert!(parts[1]["image_url"]["url"]
                .as_str()
                .unwrap()
                .starts_with("data:image/png;base64,"));
            stream_response(sse(&[
                serde_json::json!({"choices":[{"delta":{"reasoning":"pensando"}}]}),
                delta("Olá"),
            ]))
        })
        .expect(1)
        .mount(&s)
        .await;
    let mut chat_req = chat("cloud:openrouter/m", "o que tem na foto?");
    chat_req.messages.insert(
        1,
        ChatMessage {
            role: ChatRole::System,
            content: "Fonte: web".into(),
        },
    );
    chat_req.images = vec!["iVBORw0KGgo=".into()];
    chat_req.effort = Some(Effort::High);
    chat_req.temperature = Some(0.3);
    chat_req.sampling.max_tokens = Some(500);
    let tool = ToolSpec {
        name: "app_open".into(),
        description: "Abre um programa".into(),
        parameters: serde_json::json!({"type":"object"}),
    };
    let req = ToolChatRequest::from_chat(&chat_req, vec![tool]);
    assert!(req.show_reasoning);
    let (got, on_delta) = collector();
    let out = adapter(&s)
        .chat_tools(req, &on_delta, CancellationToken::new())
        .await
        .unwrap();
    assert!(out.tool_calls.is_empty());
    assert_eq!(out.content, "<think>pensando</think>Olá");
    assert_eq!(*got.lock().unwrap(), out.content);
}

#[tokio::test]
async fn claude_chat_turn_with_tools_keeps_effort_and_image() {
    let s = MockServer::start().await;
    let body = [
        named("message_start", serde_json::json!({"type":"message_start","message":{"usage":{"input_tokens":10}}})),
        named("content_block_delta", serde_json::json!({"type":"content_block_delta","index":0,"delta":{"type":"thinking_delta","thinking":"hum"}})),
        named("content_block_delta", serde_json::json!({"type":"content_block_delta","index":1,"delta":{"type":"text_delta","text":"Oi!"}})),
        named("message_delta", serde_json::json!({"type":"message_delta","delta":{"stop_reason":"end_turn"},"usage":{"output_tokens":3}})),
    ]
    .concat();
    Mock::given(method("POST"))
        .and(path("/messages"))
        .and(body_partial_json(serde_json::json!({
            "output_config": {"effort": "low"},
            "max_tokens": 700
        })))
        .respond_with(move |req: &Request| {
            let b: serde_json::Value = serde_json::from_slice(&req.body).unwrap();
            assert_eq!(b["tools"][0]["name"], "app_open");
            assert_eq!(b["messages"][0]["content"][0]["type"], "image");
            stream_response(body.clone())
        })
        .expect(1)
        .mount(&s)
        .await;
    let a = CloudAdapter::new(CloudProvider::Anthropic, s.uri(), Some(KEY.into()));
    let mut chat_req = chat("cloud:anthropic/claude-opus-5-5", "veja");
    chat_req.images = vec!["iVBORw0KGgo=".into()];
    chat_req.effort = Some(Effort::Low);
    chat_req.sampling.max_tokens = Some(700);
    let tool = ToolSpec {
        name: "app_open".into(),
        description: "Abre um programa".into(),
        parameters: serde_json::json!({"type":"object"}),
    };
    let out = a
        .chat_tools(
            ToolChatRequest::from_chat(&chat_req, vec![tool]),
            &|_| {},
            CancellationToken::new(),
        )
        .await
        .unwrap();
    assert_eq!(out.content, "<think>hum</think>Oi!");
}

/// The answer limit and the model's own window both cut an answer; in both
/// kinds of request.
#[tokio::test]
async fn claude_says_when_an_answer_was_cut() {
    for reason in ["max_tokens", "model_context_window_exceeded"] {
        let s = MockServer::start().await;
        let body = [
            named("content_block_delta", serde_json::json!({"type":"content_block_delta","index":0,"delta":{"type":"text_delta","text":"Era uma"}})),
            named("message_delta", serde_json::json!({"type":"message_delta","delta":{"stop_reason":reason},"usage":{"output_tokens":3}})),
        ]
        .concat();
        Mock::given(method("POST"))
            .and(path("/messages"))
            .respond_with(stream_response(body))
            .mount(&s)
            .await;
        let a = CloudAdapter::new(CloudProvider::Anthropic, s.uri(), Some(KEY.into()));
        let request = chat("cloud:anthropic/claude-opus-5-5", "x");
        let out = a
            .chat_stream(request.clone(), &|_| {}, CancellationToken::new())
            .await
            .unwrap();
        assert_eq!(out.done_reason.as_deref(), Some("length"), "{reason}");
        let step = a
            .chat_tools(
                ToolChatRequest::from_chat(&request, Vec::new()),
                &|_| {},
                CancellationToken::new(),
            )
            .await
            .unwrap();
        assert_eq!(step.finish_reason.as_deref(), Some("length"), "{reason}");
    }
}

#[tokio::test]
async fn claude_refusal_with_tools_says_so_as_plain_chat() {
    let s = MockServer::start().await;
    let body = [
        named("message_start", serde_json::json!({"type":"message_start","message":{"usage":{"input_tokens":10}}})),
        named("content_block_delta", serde_json::json!({"type":"content_block_delta","index":0,"delta":{"type":"text_delta","text":"Não posso."}})),
        named("message_delta", serde_json::json!({"type":"message_delta","delta":{"stop_reason":"refusal"},"usage":{"output_tokens":3}})),
    ]
    .concat();
    Mock::given(method("POST"))
        .and(path("/messages"))
        .respond_with(stream_response(body))
        .mount(&s)
        .await;
    let a = CloudAdapter::new(CloudProvider::Anthropic, s.uri(), Some(KEY.into()));
    let (got, on_delta) = collector();
    let out = a
        .chat_tools(
            ToolChatRequest::from_chat(&chat("cloud:anthropic/claude-opus-5-5", "x"), Vec::new()),
            &on_delta,
            CancellationToken::new(),
        )
        .await
        .unwrap();
    assert_eq!(
        out.content,
        "Não posso.\n\n_(O modelo recusou este pedido.)_"
    );
    assert_eq!(*got.lock().unwrap(), out.content);
}

/// A call cut in the middle: reported with its raw text, never run with
/// `{}`; `tool_choice` goes out only when a call is required.
#[tokio::test]
async fn openai_dialect_reports_a_cut_call_and_can_require_one() {
    let s = MockServer::start().await;
    let cut = r#"{"path":"a.txt","content":"meta"#;
    Mock::given(method("POST"))
        .and(path("/chat/completions"))
        .respond_with(stream_response(sse(&[
            serde_json::json!({"choices":[{"delta":{"tool_calls":[
                {"index":0,"id":"x","function":{"name":"fs_write","arguments":cut}},
                {"index":1,"id":"y","function":{"name":"list_dir","arguments":""}}
            ]},"finish_reason":"length"}]}),
        ])))
        .mount(&s)
        .await;
    let mut request = tool_request("cloud:openrouter/m", serde_json::json!({}));
    for required in [false, true] {
        request.require_tool = required;
        let out = adapter(&s)
            .chat_tools(request.clone(), &|_| {}, CancellationToken::new())
            .await
            .unwrap();
        assert_eq!(out.tool_calls.len(), 2);
        assert_eq!(out.tool_calls[0].arguments, serde_json::Value::Null);
        assert_eq!(out.tool_calls[1].arguments, serde_json::json!({}));
        assert_eq!(out.call_errors, vec![(0, cut.to_string())]);
        assert_eq!(out.finish_reason.as_deref(), Some("length"));
    }
    let sent = s.received_requests().await.unwrap();
    let body = |i: usize| -> serde_json::Value { serde_json::from_slice(&sent[i].body).unwrap() };
    assert!(body(0).get("tool_choice").is_none());
    assert_eq!(body(1)["tool_choice"], "required");
}

#[tokio::test]
async fn claude_reports_a_cut_call_and_replays_it_as_an_object() {
    let s = MockServer::start().await;
    let cut = r#"{"path":"a.t"#;
    let body = [
        named("content_block_start", serde_json::json!({"type":"content_block_start","index":0,"content_block":{"type":"tool_use","id":"t","name":"list_dir","input":{}}})),
        named("content_block_delta", serde_json::json!({"type":"content_block_delta","index":0,"delta":{"type":"input_json_delta","partial_json":cut}})),
        named("message_delta", serde_json::json!({"type":"message_delta","delta":{"stop_reason":"max_tokens"},"usage":{"output_tokens":5}})),
        named("message_stop", serde_json::json!({"type":"message_stop"})),
    ]
    .concat();
    Mock::given(method("POST"))
        .respond_with(stream_response(body))
        .mount(&s)
        .await;
    let a = CloudAdapter::new(CloudProvider::Anthropic, s.uri(), Some(KEY.into()));
    // The previous step's broken call is in the history.
    let request = tool_request("cloud:anthropic/claude-x", serde_json::Value::Null);
    let out = a
        .chat_tools(request, &|_| {}, CancellationToken::new())
        .await
        .unwrap();
    assert_eq!(out.call_errors, vec![(0, cut.to_string())]);
    assert_eq!(out.tool_calls[0].arguments, serde_json::Value::Null);
    assert_eq!(out.finish_reason.as_deref(), Some("length"));
    let sent = s.received_requests().await.unwrap();
    let sent: serde_json::Value = serde_json::from_slice(&sent[0].body).unwrap();
    assert_eq!(
        sent["messages"][1]["content"][0]["input"],
        serde_json::json!({})
    );
}
