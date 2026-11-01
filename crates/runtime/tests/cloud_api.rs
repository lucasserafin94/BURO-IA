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
