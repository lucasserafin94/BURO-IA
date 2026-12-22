//! Integration tests for the Ollama adapter against a mock HTTP server that
//! speaks the documented Ollama API. A test against a real local Ollama is
//! at the bottom and runs only when `BURO_OLLAMA_IT=1` and `BURO_OLLAMA_MODEL`
//! are set.

use buro_runtime::*;
use std::sync::{Arc, Mutex};
use tokio_util::sync::CancellationToken;
use wiremock::matchers::{body_partial_json, method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

async fn server_with_version() -> MockServer {
    let s = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/api/version"))
        .respond_with(ResponseTemplate::new(200).set_body_string(r#"{"version":"0.12.6"}"#))
        .mount(&s)
        .await;
    s
}

#[tokio::test]
async fn discovery_reports_running_and_version() {
    let s = server_with_version().await;
    let a = OllamaAdapter::new(s.uri());
    let st = a.detect().await;
    assert!(st.running);
    assert!(st.installed);
    assert_eq!(st.version.as_deref(), Some("0.12.6"));
    assert!(a.health_check().await);
}

#[tokio::test]
async fn discovery_when_server_down() {
    // Port 9 (discard) on loopback: nothing listens.
    let a = OllamaAdapter::new("http://127.0.0.1:9");
    let st = a.detect().await;
    assert!(!st.running);
    assert!(matches!(
        a.list_models().await,
        Err(RuntimeError::NotRunning)
    ));
}

#[tokio::test]
async fn lists_models() {
    let s = server_with_version().await;
    Mock::given(method("GET")).and(path("/api/tags")).respond_with(
        ResponseTemplate::new(200).set_body_string(
            r#"{"models":[{"name":"qwen3:8b","model":"qwen3:8b","modified_at":"2026-10-01T00:00:00Z","size":5200000000,"digest":"abc",
            "details":{"format":"gguf","family":"qwen3","families":["qwen3"],"parameter_size":"8.2B","quantization_level":"Q4_K_M"}}]}"#,
        ),
    )
    .mount(&s)
    .await;
    let models = OllamaAdapter::new(s.uri()).list_models().await.unwrap();
    assert_eq!(models.len(), 1);
    assert_eq!(models[0].name, "qwen3:8b");
    assert_eq!(models[0].quantization.as_deref(), Some("Q4_K_M"));
}

#[tokio::test]
async fn reports_loaded_models_memory() {
    let s = server_with_version().await;
    Mock::given(method("GET")).and(path("/api/ps")).respond_with(
        ResponseTemplate::new(200).set_body_string(
            r#"{"models":[{"name":"qwen3:8b","model":"qwen3:8b","size":6900000000,"digest":"abc","details":{},"expires_at":"2026-10-28T12:00:00Z","size_vram":6900000000}]}"#,
        ),
    )
    .mount(&s)
    .await;
    let loaded = OllamaAdapter::new(s.uri()).loaded_models().await.unwrap();
    assert_eq!(loaded[0].size_vram, 6_900_000_000);
}

#[tokio::test]
async fn pull_streams_progress_until_success() {
    let s = server_with_version().await;
    let body = [
        r#"{"status":"pulling manifest"}"#,
        r#"{"status":"pulling abc","digest":"sha256:abc","total":1000,"completed":0}"#,
        r#"{"status":"pulling abc","digest":"sha256:abc","total":1000,"completed":500}"#,
        r#"{"status":"pulling abc","digest":"sha256:abc","total":1000,"completed":1000}"#,
        r#"{"status":"verifying sha256 digest"}"#,
        r#"{"status":"writing manifest"}"#,
        r#"{"status":"success"}"#,
    ]
    .join("\n")
        + "\n";
    Mock::given(method("POST"))
        .and(path("/api/pull"))
        .and(body_partial_json(serde_json::json!({"model":"qwen3:8b"})))
        .respond_with(ResponseTemplate::new(200).set_body_string(body))
        .mount(&s)
        .await;
    let seen = Arc::new(Mutex::new(Vec::<PullProgress>::new()));
    let seen2 = seen.clone();
    OllamaAdapter::new(s.uri())
        .pull_model(
            "qwen3:8b",
            &move |p| seen2.lock().unwrap().push(p),
            CancellationToken::new(),
        )
        .await
        .unwrap();
    let seen = seen.lock().unwrap();
    assert_eq!(seen.len(), 7);
    assert_eq!(seen[2].completed, Some(500));
    assert_eq!(seen.last().unwrap().status, "success");
}

#[tokio::test]
async fn pull_unknown_model_is_typed_error() {
    let s = server_with_version().await;
    Mock::given(method("POST"))
        .and(path("/api/pull"))
        .respond_with(ResponseTemplate::new(200).set_body_string(
            "{\"status\":\"pulling manifest\"}\n{\"error\":\"pull model manifest: file does not exist\"}\n",
        ))
        .mount(&s)
        .await;
    let err = OllamaAdapter::new(s.uri())
        .pull_model("nope:1b", &|_| {}, CancellationToken::new())
        .await
        .unwrap_err();
    assert!(matches!(err, RuntimeError::ModelNotFound(_)), "{err:?}");
}

#[tokio::test]
async fn pull_can_be_cancelled() {
    let s = server_with_version().await;
    Mock::given(method("POST"))
        .and(path("/api/pull"))
        .respond_with(
            ResponseTemplate::new(200)
                .set_body_string("{\"status\":\"pulling manifest\"}\n")
                .set_delay(std::time::Duration::from_secs(10)),
        )
        .mount(&s)
        .await;
    let token = CancellationToken::new();
    let t2 = token.clone();
    tokio::spawn(async move {
        tokio::time::sleep(std::time::Duration::from_millis(200)).await;
        t2.cancel();
    });
    let a = OllamaAdapter::new(s.uri());
    // The mock delays the response headers, so this exercises cancellation
    // while the request itself is in flight.
    let res = tokio::time::timeout(
        std::time::Duration::from_secs(5),
        a.pull_model("qwen3:8b", &|_| {}, token),
    )
    .await
    .expect("cancel must not hang");
    assert!(matches!(res, Err(RuntimeError::Cancelled)));
}

#[tokio::test]
async fn chat_streams_deltas_and_metrics() {
    let s = server_with_version().await;
    let body = [
        r#"{"model":"qwen3:8b","created_at":"x","message":{"role":"assistant","content":"","thinking":"Hmm"},"done":false}"#,
        r#"{"model":"qwen3:8b","created_at":"x","message":{"role":"assistant","content":"Olá"},"done":false}"#,
        r#"{"model":"qwen3:8b","created_at":"x","message":{"role":"assistant","content":"!"},"done":false}"#,
        r#"{"model":"qwen3:8b","created_at":"x","message":{"role":"assistant","content":""},"done":true,"done_reason":"stop","total_duration":2000000000,"load_duration":1000000,"prompt_eval_count":12,"prompt_eval_duration":6000000,"eval_count":3,"eval_duration":150000000}"#,
    ]
    .join("\n");
    Mock::given(method("POST"))
        .and(path("/api/chat"))
        .and(body_partial_json(
            serde_json::json!({"model":"qwen3:8b","stream":true}),
        ))
        .respond_with(ResponseTemplate::new(200).set_body_string(body))
        .mount(&s)
        .await;
    let deltas = Arc::new(Mutex::new(String::new()));
    let d2 = deltas.clone();
    let out = OllamaAdapter::new(s.uri())
        .chat_stream(
            ChatRequest {
                model: "qwen3:8b".into(),
                messages: vec![ChatMessage {
                    role: ChatRole::User,
                    content: "Olá".into(),
                }],
                temperature: None,
                num_ctx: None,
                think: None,
                images: Vec::new(),
                num_gpu: None,
                effort: None,
                sampling: Default::default(),
            },
            &move |t| d2.lock().unwrap().push_str(t),
            CancellationToken::new(),
        )
        .await
        .unwrap();
    assert_eq!(out.content, "<think>Hmm</think>Olá!");
    assert_eq!(*deltas.lock().unwrap(), out.content);
    assert_eq!(out.completion_tokens, Some(3));
    assert_eq!(out.prompt_tokens, Some(12));
    assert_eq!(out.total_duration_ms, Some(2000));
    assert!(!out.cancelled);
    assert_eq!(
        out.timings,
        Some(EngineTimings {
            prompt_tokens: 12,
            // The counter includes what its cache had: no reading speed.
            prompt_us: 0,
            generated_tokens: 3,
            generation_us: 150_000,
            cached_tokens: 0,
        })
    );
}

#[tokio::test]
async fn chat_missing_model_is_typed() {
    let s = server_with_version().await;
    Mock::given(method("POST"))
        .and(path("/api/chat"))
        .respond_with(
            ResponseTemplate::new(404)
                .set_body_string(r#"{"error":"model \"x\" not found, try pulling it first"}"#),
        )
        .mount(&s)
        .await;
    let err = OllamaAdapter::new(s.uri())
        .chat_stream(
            ChatRequest {
                model: "x".into(),
                messages: vec![],
                temperature: None,
                num_ctx: None,
                think: None,
                images: Vec::new(),
                num_gpu: None,
                effort: None,
                sampling: Default::default(),
            },
            &|_| {},
            CancellationToken::new(),
        )
        .await
        .unwrap_err();
    assert!(matches!(err, RuntimeError::ModelNotFound(_)));
}

#[tokio::test]
async fn chat_error_mid_stream() {
    let s = server_with_version().await;
    Mock::given(method("POST"))
        .and(path("/api/chat"))
        .respond_with(ResponseTemplate::new(200).set_body_string(
            "{\"message\":{\"role\":\"assistant\",\"content\":\"a\"},\"done\":false}\n{\"error\":\"out of memory\"}\n",
        ))
        .mount(&s)
        .await;
    let err = OllamaAdapter::new(s.uri())
        .chat_stream(
            ChatRequest {
                model: "m".into(),
                messages: vec![],
                temperature: None,
                num_ctx: None,
                think: None,
                images: Vec::new(),
                num_gpu: None,
                effort: None,
                sampling: Default::default(),
            },
            &|_| {},
            CancellationToken::new(),
        )
        .await
        .unwrap_err();
    assert!(matches!(err, RuntimeError::Remote(ref m) if m.contains("out of memory")));
}

#[tokio::test]
async fn runtime_failure_recovery() {
    // Server first fails with 500, then recovers: a retrying caller succeeds.
    let s = server_with_version().await;
    Mock::given(method("GET"))
        .and(path("/api/tags"))
        .respond_with(ResponseTemplate::new(500))
        .up_to_n_times(1)
        .mount(&s)
        .await;
    Mock::given(method("GET"))
        .and(path("/api/tags"))
        .respond_with(ResponseTemplate::new(200).set_body_string(r#"{"models":[]}"#))
        .mount(&s)
        .await;
    let a = OllamaAdapter::new(s.uri());
    let first = a.list_models().await.unwrap_err();
    assert!(first.is_transient(), "{first:?}");
    assert!(a.list_models().await.unwrap().is_empty());
}

#[tokio::test]
async fn delete_model_and_missing() {
    let s = server_with_version().await;
    Mock::given(method("DELETE"))
        .and(path("/api/delete"))
        .and(body_partial_json(serde_json::json!({"model":"qwen3:8b"})))
        .respond_with(ResponseTemplate::new(200))
        .mount(&s)
        .await;
    Mock::given(method("DELETE"))
        .and(path("/api/delete"))
        .respond_with(ResponseTemplate::new(404))
        .mount(&s)
        .await;
    let a = OllamaAdapter::new(s.uri());
    a.delete_model("qwen3:8b").await.unwrap();
    assert!(matches!(
        a.delete_model("other:1b").await,
        Err(RuntimeError::ModelNotFound(_))
    ));
}

#[tokio::test]
async fn remote_size_from_manifest() {
    let s = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/v2/library/qwen3/manifests/8b"))
        .respond_with(ResponseTemplate::new(200).set_body_string(
            r#"{"schemaVersion":2,"config":{"size":500},"layers":[{"size":5000000000},{"size":1500}]}"#,
        ))
        .mount(&s)
        .await;
    let a = OllamaAdapter::new("http://127.0.0.1:9").with_registry(s.uri());
    assert_eq!(
        a.remote_model_size("qwen3:8b").await.unwrap(),
        Some(5_000_002_000)
    );
    assert!(matches!(
        a.remote_model_size("qwen3:999b").await,
        Err(RuntimeError::ModelNotFound(_)) | Err(RuntimeError::Network(_))
    ));
    assert_eq!(
        a.remote_model_size("hf.co/org/repo:Q4_K_M").await.unwrap(),
        None
    );
}

#[tokio::test]
async fn llamacpp_streams_sse() {
    let s = MockServer::start().await;
    let body = "data: {\"choices\":[{\"delta\":{\"content\":\"Oi\"}}]}\n\n\
                data: {\"choices\":[{\"delta\":{\"content\":\"!\"},\"finish_reason\":\"stop\"}]}\n\n\
                data: {\"choices\":[],\"usage\":{\"prompt_tokens\":5,\"completion_tokens\":2}}\n\n\
                data: [DONE]\n\n";
    Mock::given(method("POST"))
        .and(path("/v1/chat/completions"))
        .respond_with(ResponseTemplate::new(200).set_body_string(body))
        .mount(&s)
        .await;
    let out = LlamaCppAdapter::new(s.uri())
        .chat_stream(
            ChatRequest {
                model: "local".into(),
                messages: vec![],
                temperature: None,
                num_ctx: None,
                think: None,
                images: Vec::new(),
                num_gpu: None,
                effort: None,
                sampling: Default::default(),
            },
            &|_| {},
            CancellationToken::new(),
        )
        .await
        .unwrap();
    assert_eq!(out.content, "Oi!");
    assert_eq!(out.completion_tokens, Some(2));
    assert_eq!(out.done_reason.as_deref(), Some("stop"));
}

fn plain_request() -> ChatRequest {
    ChatRequest {
        model: "local".into(),
        messages: vec![],
        temperature: None,
        num_ctx: None,
        think: None,
        images: Vec::new(),
        num_gpu: None,
        effort: None,
        sampling: Default::default(),
    }
}

async fn llamacpp_answering(body: &str) -> (MockServer, LlamaCppAdapter) {
    let s = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/v1/chat/completions"))
        .respond_with(ResponseTemplate::new(200).set_body_string(body))
        .mount(&s)
        .await;
    let a = LlamaCppAdapter::new(s.uri());
    (s, a)
}

/// The chunks of a real llama-server answer that hit the size limit:
/// prompt progress (the counts include the cached start), text, the reason
/// it stopped and the engine's own timings.
const CUT_ANSWER: &str = r#"data: {"choices":[{"finish_reason":null,"index":0,"delta":{"role":"assistant","content":null}}],"object":"chat.completion.chunk","prompt_progress":{"total":4000,"cache":2000,"processed":2000,"time_ms":1}}

data: {"choices":[{"finish_reason":null,"index":0,"delta":{"role":"assistant","content":null}}],"object":"chat.completion.chunk","prompt_progress":{"total":4000,"cache":2000,"processed":3000,"time_ms":410}}

data: {"choices":[{"finish_reason":null,"index":0,"delta":{"content":"Era uma"}}]}

data: {"choices":[{"finish_reason":"length","index":0,"delta":{}}]}

data: {"choices":[],"usage":{"completion_tokens":100,"prompt_tokens":4000,"total_tokens":4100},"timings":{"cache_n":2000,"prompt_n":2000,"prompt_ms":812.5,"prompt_per_token_ms":0.4,"prompt_per_second":2461.5,"predicted_n":100,"predicted_ms":2500.25,"predicted_per_token_ms":25.0,"predicted_per_second":39.99}}

data: [DONE]

"#;

#[tokio::test]
async fn llamacpp_tells_the_cut_the_speed_and_how_much_was_read() {
    let (server, a) = llamacpp_answering(CUT_ANSWER).await;
    let read = Mutex::new(Vec::new());
    let out = a
        .chat_stream_with_progress(
            plain_request(),
            &|_| {},
            &|p| read.lock().unwrap().push((p.read, p.total)),
            CancellationToken::new(),
        )
        .await
        .unwrap();
    assert_eq!(out.content, "Era uma");
    assert_eq!(out.done_reason.as_deref(), Some("length"));
    // Only what the engine had to read, not what its cache already held.
    assert_eq!(*read.lock().unwrap(), [(0, 2000), (1000, 2000)]);
    let expected = EngineTimings {
        prompt_tokens: 2000,
        prompt_us: 812_500,
        generated_tokens: 100,
        generation_us: 2_500_250,
        cached_tokens: 2000,
    };
    assert_eq!(out.timings, Some(expected));
    let sent: serde_json::Value =
        serde_json::from_slice(&server.received_requests().await.unwrap()[0].body).unwrap();
    assert_eq!(sent["return_progress"], true);

    // An agent step says the same.
    let step = a
        .chat_tools(
            ToolChatRequest {
                model: "local".into(),
                ..Default::default()
            },
            &|_| {},
            CancellationToken::new(),
        )
        .await
        .unwrap();
    assert_eq!(step.finish_reason.as_deref(), Some("length"));
    assert_eq!(step.timings, Some(expected));
}

/// Another OpenAI-compatible server may use these names for something else:
/// the answer is what matters.
#[tokio::test]
async fn llamacpp_ignores_timings_it_does_not_know() {
    let (_server, a) = llamacpp_answering(
        "data: {\"choices\":[{\"delta\":{\"content\":\"Oi\"},\"finish_reason\":\"stop\"}],\
         \"timings\":\"fast\",\"prompt_progress\":[1,2]}\n\ndata: [DONE]\n\n",
    )
    .await;
    let out = a
        .chat_stream_with_progress(
            plain_request(),
            &|_| {},
            &|_| panic!("no progress to tell"),
            CancellationToken::new(),
        )
        .await
        .unwrap();
    assert_eq!(out.content, "Oi");
    assert_eq!(out.timings, None);
}

/// Real Ollama: `BURO_OLLAMA_IT=1 BURO_OLLAMA_MODEL=qwen3:0.6b cargo test -p buro-runtime -- --ignored`
#[tokio::test]
#[ignore = "requires a local Ollama with a model installed"]
async fn real_ollama_chat() {
    if std::env::var("BURO_OLLAMA_IT").ok().as_deref() != Some("1") {
        return;
    }
    let model = std::env::var("BURO_OLLAMA_MODEL").unwrap_or_else(|_| "qwen3:0.6b".into());
    let a = OllamaAdapter::from_env();
    a.start().await.unwrap();
    let models = a.list_models().await.unwrap();
    assert!(
        models.iter().any(|m| m.name == model),
        "model {model} not installed"
    );
    let out = a
        .chat_stream(
            ChatRequest {
                model,
                messages: vec![ChatMessage {
                    role: ChatRole::User,
                    content: "Responda apenas: ok".into(),
                }],
                temperature: Some(0.0),
                num_ctx: Some(2048),
                think: None,
                images: Vec::new(),
                num_gpu: None,
                effort: None,
                sampling: Default::default(),
            },
            &|_| {},
            CancellationToken::new(),
        )
        .await
        .unwrap();
    assert!(!out.content.is_empty());
    assert!(out.completion_tokens.unwrap_or(0) > 0);
}

#[tokio::test]
async fn images_go_on_the_last_user_message() {
    let s = server_with_version().await;
    Mock::given(method("POST"))
        .and(path("/api/chat"))
        .and(body_partial_json(serde_json::json!({
            "messages": [
                {"role": "system", "content": "s"},
                {"role": "user", "content": "o que é isto?", "images": ["aGVsbG8="]}
            ]
        })))
        .respond_with(ResponseTemplate::new(200).set_body_string(
            "{\"message\":{\"role\":\"assistant\",\"content\":\"um teste\"},\"done\":true}\n",
        ))
        .mount(&s)
        .await;
    let out = OllamaAdapter::new(s.uri())
        .chat_stream(
            ChatRequest {
                model: "gemma3:4b".into(),
                messages: vec![
                    ChatMessage {
                        role: ChatRole::System,
                        content: "s".into(),
                    },
                    ChatMessage {
                        role: ChatRole::User,
                        content: "o que é isto?".into(),
                    },
                ],
                temperature: None,
                num_ctx: None,
                think: None,
                images: vec!["aGVsbG8=".into()],
                num_gpu: None,
                effort: None,
                sampling: Default::default(),
            },
            &|_| {},
            CancellationToken::new(),
        )
        .await
        .unwrap();
    assert_eq!(out.content, "um teste");
}

#[tokio::test]
async fn num_gpu_is_sent_as_option_and_layers_are_read() {
    let s = server_with_version().await;
    Mock::given(method("POST"))
        .and(path("/api/chat"))
        .and(body_partial_json(
            serde_json::json!({"options": {"num_gpu": 20}}),
        ))
        .respond_with(ResponseTemplate::new(200).set_body_string(
            "{\"message\":{\"role\":\"assistant\",\"content\":\"ok\"},\"done\":true}\n",
        ))
        .mount(&s)
        .await;
    Mock::given(method("POST"))
        .and(path("/api/show"))
        .respond_with(ResponseTemplate::new(200).set_body_string(
            r#"{"model_info":{"general.architecture":"llama","llama.block_count":32}}"#,
        ))
        .expect(1)
        .mount(&s)
        .await;
    let a = OllamaAdapter::new(s.uri());
    let out = a
        .chat_stream(
            ChatRequest {
                model: "m".into(),
                messages: vec![],
                temperature: None,
                num_ctx: None,
                think: None,
                images: Vec::new(),
                num_gpu: Some(20),
                effort: None,
                sampling: Default::default(),
            },
            &|_| {},
            CancellationToken::new(),
        )
        .await
        .unwrap();
    assert_eq!(out.content, "ok");
    assert_eq!(a.layer_count("m").await.unwrap(), Some(33));
    // Cached: the mock expects a single /api/show call.
    assert_eq!(a.layer_count("m").await.unwrap(), Some(33));
}

#[tokio::test]
async fn tool_calls_are_parsed_and_sent() {
    let s = server_with_version().await;
    let body = [
        r#"{"message":{"role":"assistant","content":"","tool_calls":[{"function":{"name":"fs_list","arguments":{"path":"C:/Users/x"}}}]},"done":false}"#,
        r#"{"message":{"role":"assistant","content":""},"done":true,"eval_count":7}"#,
    ]
    .join("\n");
    Mock::given(method("POST"))
        .and(path("/api/chat"))
        .and(body_partial_json(serde_json::json!({
            "tools": [{"type": "function", "function": {"name": "fs_list"}}],
            "messages": [{"role": "tool", "content": "ok", "tool_name": "fs_list"}]
        })))
        .respond_with(ResponseTemplate::new(200).set_body_string(body))
        .mount(&s)
        .await;
    Mock::given(method("POST"))
        .and(path("/api/show"))
        .respond_with(ResponseTemplate::new(200).set_body_string(
            r#"{"capabilities":["completion","tools"],"model_info":{"x.block_count":10}}"#,
        ))
        .mount(&s)
        .await;
    let a = OllamaAdapter::new(s.uri());
    let out = a
        .chat_tools(
            ToolChatRequest {
                model: "m".into(),
                messages: vec![AgentMessage::tool_result("fs_list", "ok")],
                tools: vec![ToolSpec {
                    name: "fs_list".into(),
                    description: "list".into(),
                    parameters: serde_json::json!({"type": "object"}),
                }],
                num_ctx: None,
                num_gpu: None,
                ..Default::default()
            },
            &|_| {},
            CancellationToken::new(),
        )
        .await
        .unwrap();
    assert_eq!(out.tool_calls.len(), 1);
    assert_eq!(out.tool_calls[0].name, "fs_list");
    assert_eq!(out.tool_calls[0].arguments["path"], "C:/Users/x");
    assert_eq!(out.completion_tokens, Some(7));
    assert_eq!(
        a.model_capabilities("m").await.unwrap(),
        vec!["completion", "tools"]
    );
}
