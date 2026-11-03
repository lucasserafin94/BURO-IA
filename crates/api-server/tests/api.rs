#![allow(clippy::unwrap_used)]
//! The API against a fake llama-server: what editors and Ollama clients see.

use async_trait::async_trait;
use buro_api_server::{Backend, BackendError, Config, ModelInfo, Upstream};
use serde_json::{json, Value};
use std::sync::{Arc, Mutex};
use tokio_util::sync::CancellationToken;
use wiremock::matchers::{body_partial_json, header, method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

struct Fake {
    upstream: String,
    loaded: Mutex<Vec<String>>,
    unloaded: Mutex<Vec<String>>,
}

#[async_trait]
impl Backend for Fake {
    async fn models(&self) -> Vec<ModelInfo> {
        vec![
            ModelInfo {
                id: "gemma3-12b/q4_k_m".into(),
                size: 7_300_000_000,
                family: "gemma3".into(),
                quantization: "Q4_K_M".into(),
                parameter_size: "12B".into(),
                context_length: 131_072,
                vision: true,
                tools: false,
                embedding: false,
                modified_at: None,
            },
            ModelInfo {
                id: "nomic-embed-text/f16".into(),
                size: 274_290_560,
                family: "nomic-embed".into(),
                quantization: "F16".into(),
                parameter_size: "137M".into(),
                context_length: 8192,
                vision: false,
                tools: false,
                embedding: true,
                modified_at: None,
            },
        ]
    }
    async fn load(&self, id: &str) -> Result<Upstream, BackendError> {
        self.loaded.lock().unwrap().push(id.to_string());
        Ok(Upstream {
            endpoint: self.upstream.clone(),
            api_key: Some("k-upstream".into()),
            model: format!("llamacpp:{id}"),
            hold: None,
        })
    }
    async fn unload(&self, id: &str) -> Result<(), BackendError> {
        self.unloaded.lock().unwrap().push(id.to_string());
        Ok(())
    }
}

async fn start(cfg: Config) -> (String, MockServer, Arc<Fake>, CancellationToken) {
    let mock = MockServer::start().await;
    let fake = Arc::new(Fake {
        upstream: mock.uri(),
        loaded: Mutex::new(Vec::new()),
        unloaded: Mutex::new(Vec::new()),
    });
    let listener = buro_api_server::bind(0).await.unwrap();
    let addr = listener.local_addr().unwrap();
    let stop = CancellationToken::new();
    tokio::spawn(buro_api_server::serve(
        listener,
        fake.clone(),
        cfg,
        stop.clone(),
    ));
    (format!("http://{addr}"), mock, fake, stop)
}

const SSE: &str = "data: {\"choices\":[{\"delta\":{\"content\":\"Ol\"}}]}\n\n\
data: {\"choices\":[{\"delta\":{\"content\":\"á!\"},\"finish_reason\":\"stop\"}]}\n\n\
data: {\"choices\":[],\"usage\":{\"prompt_tokens\":7,\"completion_tokens\":2}}\n\n\
data: [DONE]\n\n";

#[tokio::test]
async fn ollama_clients_list_and_chat() {
    let (base, mock, fake, _stop) = start(Config::default()).await;
    Mock::given(method("POST"))
        .and(path("/v1/chat/completions"))
        .and(header("authorization", "Bearer k-upstream"))
        .and(body_partial_json(
            json!({ "model": "llamacpp:gemma3-12b/q4_k_m", "stream": true, "temperature": 0.1 }),
        ))
        .respond_with(ResponseTemplate::new(200).set_body_raw(SSE, "text/event-stream"))
        .mount(&mock)
        .await;
    let http = reqwest::Client::new();

    let tags: Value = http
        .get(format!("{base}/api/tags"))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(tags["models"][0]["name"], "gemma3-12b:q4_k_m");
    assert_eq!(tags["models"][0]["digest"].as_str().unwrap().len(), 64);
    assert_eq!(tags["models"][0]["details"]["quantization_level"], "Q4_K_M");

    let resp = http
        .post(format!("{base}/api/chat"))
        .json(&json!({
            "model": "gemma3-12b:latest",
            "messages": [{ "role": "user", "content": "oi" }],
            "options": { "temperature": 0.1 }
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status(), 200);
    assert_eq!(resp.headers()["content-type"], "application/x-ndjson");
    let text = resp.text().await.unwrap();
    let lines: Vec<Value> = text
        .lines()
        .map(|l| serde_json::from_str(l).unwrap())
        .collect();
    let said: String = lines
        .iter()
        .filter_map(|l| l.pointer("/message/content").and_then(Value::as_str))
        .collect();
    assert_eq!(said, "Olá!");
    let last = lines.last().unwrap();
    assert_eq!(last["done"], true);
    assert_eq!(last["eval_count"], 2);
    assert_eq!(
        fake.loaded.lock().unwrap().as_slice(),
        ["gemma3-12b/q4_k_m"]
    );

    let show: Value = http
        .post(format!("{base}/api/show"))
        .json(&json!({ "model": "gemma3-12b" }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(show["model_info"]["gemma3.context_length"], 131_072);
    assert!(show["capabilities"]
        .as_array()
        .unwrap()
        .contains(&json!("vision")));
}

#[tokio::test]
async fn openai_clients_pass_through() {
    let (base, mock, _fake, _stop) = start(Config::default()).await;
    Mock::given(method("POST"))
        .and(path("/v1/chat/completions"))
        .and(body_partial_json(json!({ "model": "llamacpp:gemma3-12b/q4_k_m", "max_tokens": 5 })))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "choices": [{ "message": { "role": "assistant", "content": "391" }, "finish_reason": "stop" }]
        })))
        .mount(&mock)
        .await;
    let http = reqwest::Client::new();
    let models: Value = http
        .get(format!("{base}/v1/models"))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(models["data"][0]["id"], "gemma3-12b/q4_k_m");
    let r: Value = http
        .post(format!("{base}/v1/chat/completions"))
        .json(&json!({ "model": "gemma3-12b/q4_k_m", "max_tokens": 5, "messages": [{ "role": "user", "content": "17*23" }] }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(r["choices"][0]["message"]["content"], "391");

    // Non-streamed Ollama answer from the same upstream.
    let o: Value = http
        .post(format!("{base}/api/generate"))
        .json(&json!({ "model": "gemma3-12b", "prompt": "17*23", "stream": false, "options": { "num_predict": 5 } }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(o["response"], "391");
    assert_eq!(o["done"], true);
}

#[tokio::test]
async fn web_pages_unknown_models_and_missing_keys_are_refused() {
    let (base, _mock, fake, _stop) = start(Config::default()).await;
    let http = reqwest::Client::new();
    let r = http
        .post(format!("{base}/api/chat"))
        .header("origin", "https://evil.example")
        .json(&json!({ "model": "gemma3-12b", "messages": [] }))
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), 403);
    let r = http
        .post(format!("{base}/v1/chat/completions"))
        .header("host", "attacker.example:11434")
        .json(&json!({ "model": "gemma3-12b", "messages": [] }))
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), 403);
    let r = http
        .post(format!("{base}/api/chat"))
        .json(&json!({ "model": "llama3", "messages": [] }))
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), 404);
    let body: Value = r.json().await.unwrap();
    assert!(body["error"]
        .as_str()
        .unwrap()
        .contains("gemma3-12b/q4_k_m"));
    let r = http
        .post(format!("{base}/api/pull"))
        .json(&json!({ "model": "x" }))
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), 501);
    assert!(
        fake.loaded.lock().unwrap().is_empty(),
        "nothing loaded for refused requests"
    );

    let (base, _mock, _fake, _stop) = start(Config {
        api_key: Some("segredo".into()),
    })
    .await;
    let r = http.get(format!("{base}/v1/models")).send().await.unwrap();
    assert_eq!(r.status(), 401);
    let r = http
        .get(format!("{base}/v1/models"))
        .bearer_auth("segredo")
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), 200);
}

#[tokio::test]
async fn embeddings_in_both_formats_and_wrong_kinds_explained() {
    let (base, mock, fake, _stop) = start(Config::default()).await;
    Mock::given(method("POST"))
        .and(path("/v1/embeddings"))
        .and(body_partial_json(
            json!({ "model": "llamacpp:nomic-embed-text/f16" }),
        ))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "object": "list",
            "data": [
                { "object": "embedding", "index": 1, "embedding": [0.3, 0.4] },
                { "object": "embedding", "index": 0, "embedding": [0.1, 0.2] }
            ],
            "usage": { "prompt_tokens": 6, "total_tokens": 6 }
        })))
        .mount(&mock)
        .await;
    let http = reqwest::Client::new();
    let post = |path: &str, body: Value| {
        let http = http.clone();
        let url = format!("{base}{path}");
        async move { http.post(url).json(&body).send().await.unwrap() }
    };

    let o: Value = post(
        "/v1/embeddings",
        json!({ "model": "nomic-embed-text", "input": ["a", "b"] }),
    )
    .await
    .json()
    .await
    .unwrap();
    assert_eq!(o["data"].as_array().unwrap().len(), 2);
    assert_eq!(o["model"], "nomic-embed-text/f16");

    let e: Value = post(
        "/api/embed",
        json!({ "model": "nomic-embed-text:latest", "input": ["a", "b"] }),
    )
    .await
    .json()
    .await
    .unwrap();
    // In input order, whatever order the engine answered in.
    assert_eq!(e["embeddings"], json!([[0.1, 0.2], [0.3, 0.4]]));
    assert_eq!(e["prompt_eval_count"], 6);

    let l: Value = post(
        "/api/embeddings",
        json!({ "model": "nomic-embed-text", "prompt": "a" }),
    )
    .await
    .json()
    .await
    .unwrap();
    assert_eq!(l["embedding"], json!([0.1, 0.2]));

    // A chat model asked for embeddings, and the other way around.
    let r = post("/api/embed", json!({ "model": "gemma3-12b", "input": "a" })).await;
    assert_eq!(r.status(), 400);
    assert!(r.text().await.unwrap().contains("modelo de conversa"));
    let r = post(
        "/api/chat",
        json!({ "model": "nomic-embed-text", "messages": [] }),
    )
    .await;
    assert_eq!(r.status(), 400);
    assert!(r.text().await.unwrap().contains("embeddings"));

    let show: Value = post("/api/show", json!({ "model": "nomic-embed-text" }))
        .await
        .json()
        .await
        .unwrap();
    assert_eq!(show["capabilities"], json!(["embedding"]));
    assert_eq!(
        fake.loaded.lock().unwrap().as_slice(),
        [
            "nomic-embed-text/f16",
            "nomic-embed-text/f16",
            "nomic-embed-text/f16"
        ]
    );
}

#[tokio::test]
async fn editors_autocomplete_with_raw_prompts_and_suffixes() {
    let (base, mock, _fake, _stop) = start(Config::default()).await;
    let fim = "<|fim_prefix|>def f(<|fim_suffix|>)<|fim_middle|>";
    Mock::given(method("POST"))
        .and(path("/v1/completions"))
        .and(body_partial_json(json!({ "prompt": fim, "stream": false })))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "choices": [{ "text": "a, b", "index": 0, "finish_reason": "stop" }],
            "usage": { "prompt_tokens": 9, "completion_tokens": 3 }
        })))
        .mount(&mock)
        .await;
    Mock::given(method("POST"))
        .and(path("/infill"))
        .and(body_partial_json(
            json!({ "input_prefix": "def f(", "input_suffix": "):\n", "stream": true }),
        ))
        .respond_with(ResponseTemplate::new(200).set_body_raw(
            "data: {\"content\":\"a, \",\"stop\":false}\n\n\
data: {\"content\":\"b\",\"stop\":false}\n\n\
data: {\"content\":\"\",\"stop\":true,\"tokens_predicted\":2,\"tokens_evaluated\":8,\
\"timings\":{\"prompt_ms\":4.0,\"predicted_ms\":10.0}}\n\n",
            "text/event-stream",
        ))
        .mount(&mock)
        .await;
    let http = reqwest::Client::new();

    let o: Value = http
        .post(format!("{base}/api/generate"))
        .json(&json!({ "model": "gemma3-12b", "prompt": fim, "raw": true, "stream": false }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(o["response"], "a, b");
    assert_eq!(o["eval_count"], 3);

    let text = http
        .post(format!("{base}/api/generate"))
        .json(&json!({ "model": "gemma3-12b", "prompt": "def f(", "suffix": "):\n" }))
        .send()
        .await
        .unwrap()
        .text()
        .await
        .unwrap();
    let lines: Vec<Value> = text
        .lines()
        .map(|l| serde_json::from_str(l).unwrap())
        .collect();
    let said: String = lines
        .iter()
        .filter_map(|l| l.get("response").and_then(Value::as_str))
        .collect();
    assert_eq!(said, "a, b");
    let last = lines.last().unwrap();
    assert_eq!(last["done"], true);
    assert_eq!(last["eval_count"], 2);
    assert_eq!(last["eval_duration"], 10_000_000);
    assert_eq!(last["prompt_eval_duration"], 4_000_000);
    assert!(last["load_duration"].is_u64());
}

#[tokio::test]
async fn keep_alive_zero_unloads_without_loading() {
    let (base, _mock, fake, _stop) = start(Config::default()).await;
    let http = reqwest::Client::new();
    let r: Value = http
        .post(format!("{base}/api/generate"))
        .json(&json!({ "model": "gemma3-12b", "keep_alive": 0 }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(r["done"], true);
    assert_eq!(r["done_reason"], "unload");
    // Embedding models can be stopped too.
    let r: Value = http
        .post(format!("{base}/api/chat"))
        .json(&json!({ "model": "nomic-embed-text", "messages": [], "keep_alive": "0s" }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(r["done_reason"], "unload");
    assert!(fake.loaded.lock().unwrap().is_empty(), "nothing loaded");
    assert_eq!(
        fake.unloaded.lock().unwrap().as_slice(),
        ["gemma3-12b/q4_k_m", "nomic-embed-text/f16"]
    );
    let r = http
        .post(format!("{base}/api/generate"))
        .json(&json!({ "model": "llama3", "keep_alive": 0 }))
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), 404);

    // An empty chat only loads, as in Ollama.
    let r: Value = http
        .post(format!("{base}/api/chat"))
        .json(&json!({ "model": "gemma3-12b", "messages": [] }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(r["done_reason"], "load");
    assert_eq!(
        fake.loaded.lock().unwrap().as_slice(),
        ["gemma3-12b/q4_k_m"]
    );
}

#[tokio::test]
async fn allowed_apps_get_cors_and_containers_get_in() {
    let (base, _mock, _fake, _stop) = start(Config {
        api_key: Some("segredo".into()),
    })
    .await;
    let http = reqwest::Client::new();
    // Preflight: no key, as browsers send it.
    let r = http
        .request(reqwest::Method::OPTIONS, format!("{base}/api/chat"))
        .header("origin", "app://obsidian.md")
        .header("access-control-request-method", "POST")
        .header(
            "access-control-request-headers",
            "content-type, x-stainless-os",
        )
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), 204);
    assert_eq!(
        r.headers()["access-control-allow-origin"],
        "app://obsidian.md"
    );
    assert_eq!(
        r.headers()["access-control-allow-headers"],
        "content-type, x-stainless-os"
    );
    assert!(r.headers()["access-control-allow-methods"]
        .to_str()
        .unwrap()
        .contains("POST"));
    let r = http
        .get(format!("{base}/api/tags"))
        .header("origin", "app://obsidian.md")
        .bearer_auth("segredo")
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), 200);
    assert_eq!(
        r.headers()["access-control-allow-origin"],
        "app://obsidian.md"
    );
    // Errors are readable by the app too.
    let r = http
        .get(format!("{base}/api/tags"))
        .header("origin", "http://localhost:3000")
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), 401);
    assert_eq!(
        r.headers()["access-control-allow-origin"],
        "http://localhost:3000"
    );
    // Web sites: refused, and no CORS headers.
    let r = http
        .request(reqwest::Method::OPTIONS, format!("{base}/api/chat"))
        .header("origin", "https://evil.example")
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), 403);
    assert!(r.headers().get("access-control-allow-origin").is_none());

    // Open WebUI in Docker reaches the PC as host.docker.internal.
    let r = http
        .get(format!("{base}/api/tags"))
        .header("host", "host.docker.internal:11434")
        .bearer_auth("segredo")
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), 200);
}
