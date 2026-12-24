#![allow(clippy::unwrap_used)]
//! The API against a fake llama-server: what editors and Ollama clients see.

use async_trait::async_trait;
use buro_api_server::{
    Backend, BackendError, Config, LoadOptions, LoadedModel, ModelInfo, PullStep, SpeechFormat,
    SpeechRequest, TranscribeRequest, Upstream,
};
use serde_json::{json, Value};
use std::sync::{Arc, Mutex};
use tokio_util::sync::CancellationToken;
use wiremock::matchers::{body_partial_json, body_string_contains, header, method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

struct Fake {
    upstream: String,
    loaded: Mutex<Vec<String>>,
    unloaded: Mutex<Vec<String>>,
    /// The context each load asked for.
    contexts: Mutex<Vec<Option<u32>>>,
    /// Freeing a model takes this long (stopping llama-server).
    unload_delay: Mutex<std::time::Duration>,
    /// The audit log: route and whether it went well.
    records: Mutex<Vec<(String, bool)>>,
    /// Installations that ended before their end.
    abandoned: Arc<Mutex<u32>>,
    deleted: Mutex<Vec<String>>,
    heard: Mutex<Vec<TranscribeRequest>>,
    spoken: Mutex<Vec<SpeechRequest>>,
    /// How long each model was asked to stay.
    kept: Mutex<Vec<(String, u64)>>,
    /// The engine's slot given to requests.
    slot: Mutex<Option<u32>>,
    /// No voice engine installed.
    mute: Mutex<bool>,
}

/// Counts an installation dropped on the way.
struct Abandoned(Arc<Mutex<u32>>);

impl Drop for Abandoned {
    fn drop(&mut self) {
        *self.0.lock().unwrap() += 1;
    }
}

impl Fake {
    fn new(upstream: String) -> Arc<Self> {
        Arc::new(Self {
            upstream,
            loaded: Mutex::default(),
            unloaded: Mutex::default(),
            contexts: Mutex::default(),
            unload_delay: Mutex::default(),
            records: Mutex::default(),
            abandoned: Arc::default(),
            deleted: Mutex::default(),
            heard: Mutex::default(),
            spoken: Mutex::default(),
            kept: Mutex::default(),
            slot: Mutex::default(),
            mute: Mutex::default(),
        })
    }

    /// The audit records, once there are `n` (they are written after the
    /// client got the end of the answer).
    async fn records(&self, n: usize) -> Vec<(String, bool)> {
        for _ in 0..100 {
            if self.records.lock().unwrap().len() >= n {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        }
        self.records.lock().unwrap().clone()
    }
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
                thinking: true,
                insert: true,
                architecture: Some("gemma3_text".into()),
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
                thinking: false,
                insert: false,
                architecture: None,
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
            slot: *self.slot.lock().unwrap(),
            hold: None,
        })
    }
    fn keep_for(&self, id: &str, after: std::time::Duration) {
        self.kept.lock().unwrap().push((id.into(), after.as_secs()));
    }
    async fn load_with(&self, id: &str, opts: &LoadOptions) -> Result<Upstream, BackendError> {
        if opts.context == Some(4097) {
            return Err(BackendError::Busy("outro modelo está respondendo".into()));
        }
        self.contexts.lock().unwrap().push(opts.context);
        self.load(id).await
    }
    async fn unload(&self, id: &str) -> Result<(), BackendError> {
        let delay = *self.unload_delay.lock().unwrap();
        tokio::time::sleep(delay).await;
        self.unloaded.lock().unwrap().push(id.to_string());
        Ok(())
    }
    async fn installable(&self) -> Vec<String> {
        ["qwen3-8b/q4_k_m", "cheio/q4", "cai/q4", "eterno/q4"]
            .map(String::from)
            .to_vec()
    }
    async fn pull(
        &self,
        id: &str,
        on_step: &(dyn Fn(PullStep) + Send + Sync),
    ) -> Result<(), BackendError> {
        if id == "cheio/q4" {
            return Err(BackendError::Refused("a internet está desligada".into()));
        }
        on_step(PullStep::Preparing);
        for completed in [0, 400, 400, 1000] {
            on_step(PullStep::Downloading {
                total: 1000,
                completed,
            });
        }
        if id == "cai/q4" {
            return Err(BackendError::Unavailable("a conexão caiu".into()));
        }
        if id == "eterno/q4" {
            let _count = Abandoned(self.abandoned.clone());
            std::future::pending::<()>().await;
        }
        on_step(PullStep::Verifying);
        Ok(())
    }
    async fn delete(&self, id: &str) -> Result<(), BackendError> {
        if id == "nomic-embed-text/f16" {
            return Err(BackendError::Refused(
                "você não confirmou no BURO em 2 minutos".into(),
            ));
        }
        self.deleted.lock().unwrap().push(id.to_string());
        Ok(())
    }
    async fn transcribers(&self) -> Vec<String> {
        if *self.mute.lock().unwrap() {
            return Vec::new();
        }
        vec!["whisper-small/q5".into(), "whisper-large/q5".into()]
    }
    async fn transcribe(&self, req: TranscribeRequest) -> Result<String, BackendError> {
        self.heard.lock().unwrap().push(req);
        Ok("bom dia".into())
    }
    async fn voices(&self) -> Vec<String> {
        if *self.mute.lock().unwrap() {
            return Vec::new();
        }
        vec!["faber/medium".into(), "cadu/medium".into()]
    }
    async fn speak(&self, req: SpeechRequest) -> Result<Vec<u8>, BackendError> {
        if req.input == "falha" {
            return Err(BackendError::Unavailable("a voz falhou".into()));
        }
        self.spoken.lock().unwrap().push(req);
        Ok(b"RIFFaudio".to_vec())
    }
    fn record(&self, route: &str, _model: &str, ok: bool) {
        self.records.lock().unwrap().push((route.into(), ok));
    }
    async fn loaded(&self) -> Vec<LoadedModel> {
        vec![
            LoadedModel {
                id: "gemma3-12b/q4_k_m".into(),
                context_length: Some(16_384),
                size_vram: Some(7_000_000_000),
                expires_at: Some("2026-11-04T12:00:00Z".into()),
            },
            LoadedModel {
                id: "nomic-embed-text/f16".into(),
                context_length: None,
                size_vram: None,
                expires_at: None,
            },
            // Something no longer installed is not listed.
            LoadedModel {
                id: "apagado/q4".into(),
                context_length: None,
                size_vram: None,
                expires_at: None,
            },
        ]
    }
}

async fn start(cfg: Config) -> (String, MockServer, Arc<Fake>, CancellationToken) {
    let mock = MockServer::start().await;
    let (base, fake, stop) = start_on(mock.uri(), cfg).await;
    (base, mock, fake, stop)
}

/// The API over the engine at `upstream`.
async fn start_on(upstream: String, cfg: Config) -> (String, Arc<Fake>, CancellationToken) {
    let fake = Fake::new(upstream);
    let listener = buro_api_server::bind(0).await.unwrap();
    let addr = listener.local_addr().unwrap();
    let stop = CancellationToken::new();
    tokio::spawn(buro_api_server::serve(
        listener,
        fake.clone(),
        cfg,
        stop.clone(),
    ));
    (format!("http://{addr}"), fake, stop)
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
    // The key clients build from the architecture, not from the family.
    assert_eq!(show["model_info"]["general.architecture"], "gemma3_text");
    assert_eq!(show["model_info"]["gemma3_text.context_length"], 131_072);
    let caps = json!(["completion", "insert", "vision", "thinking"]);
    assert_eq!(show["capabilities"], caps);
    assert_eq!(tags["models"][0]["capabilities"], caps);
    assert_eq!(tags["models"][1]["capabilities"], json!(["embedding"]));
}

#[tokio::test]
async fn one_model_and_unknown_routes_answer_in_json() {
    let cfg = Config {
        api_key: Some("segredo".into()),
        ..Config::default()
    };
    let (base, _mock, fake, _stop) = start(cfg).await;
    let http = reqwest::Client::new();
    let ask = |method: reqwest::Method, path: &str, key: &str| {
        let req = http
            .request(method, format!("{base}{path}"))
            .bearer_auth(key);
        async move {
            let r = req.send().await.unwrap();
            let status = r.status().as_u16();
            (status, r.json::<Value>().await.unwrap())
        }
    };
    use reqwest::Method;
    for id in ["gemma3-12b/q4_k_m", "gemma3-12b%2Fq4_k_m", "gemma3-12b"] {
        let (s, v) = ask(Method::GET, &format!("/v1/models/{id}"), "segredo").await;
        assert_eq!((s, &v["id"]), (200, &json!("gemma3-12b/q4_k_m")), "{id}");
        assert_eq!(v["object"], "model");
    }
    let (s, v) = ask(Method::GET, "/v1/models/gpt-9", "segredo").await;
    assert_eq!((s, &v["error"]["code"]), (404, &json!("model_not_found")));
    assert!(fake.loaded.lock().unwrap().is_empty());

    let (s, v) = ask(Method::POST, "/v1/audio/translations", "segredo").await;
    assert_eq!((s, &v["error"]["code"]), (404, &json!("unknown_url")));
    let (s, v) = ask(Method::POST, "/v1/messages/batches", "segredo").await;
    assert_eq!((s, &v["error"]["type"]), (404, &json!("not_found_error")));
    let (s, v) = ask(Method::GET, "/api/blobs/x", "segredo").await;
    assert_eq!(s, 404);
    assert!(v["error"].as_str().unwrap().contains("/api/blobs/x"));
    let (s, v) = ask(Method::GET, "/v1/chat/completions", "segredo").await;
    assert_eq!(s, 405);
    assert_eq!(v["error"]["type"], "invalid_request_error");
    // Without the key, nothing about the routes is told.
    for path in ["/v1/models/gemma3-12b", "/v1/nada", "/v1/chat/completions"] {
        let (s, _) = ask(Method::GET, path, "errada").await;
        assert_eq!(s, 401, "{path}");
    }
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
        .json(&json!({ "model": "qwen3-8b" }))
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), 403);
    assert!(
        fake.loaded.lock().unwrap().is_empty(),
        "nothing loaded for refused requests"
    );

    let (base, _mock, _fake, _stop) = start(Config {
        api_key: Some("segredo".into()),
        ..Config::default()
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

/// The OpenAI Python SDK asks for base64 when nobody chose a format.
#[tokio::test]
async fn base64_embeddings_reach_openai_clients_only() {
    use base64::Engine;
    let (base, mock, _fake, _stop) = start(Config::default()).await;
    let numbers = [0.25f32, -1.5, 3.0];
    let bytes: Vec<u8> = numbers.iter().flat_map(|n| n.to_le_bytes()).collect();
    let base64 = base64::engine::general_purpose::STANDARD;
    let answer = |embedding: Value| {
        ResponseTemplate::new(200).set_body_json(json!({
            "data": [{ "object": "embedding", "index": 0, "embedding": embedding }],
            "usage": { "prompt_tokens": 1, "total_tokens": 1 }
        }))
    };
    // As llama-server: floats unless base64 was asked for.
    Mock::given(path("/v1/embeddings"))
        .and(body_partial_json(json!({ "encoding_format": "base64" })))
        .respond_with(answer(json!(base64.encode(&bytes))))
        .with_priority(1)
        .mount(&mock)
        .await;
    Mock::given(path("/v1/embeddings"))
        .respond_with(answer(json!(numbers)))
        .mount(&mock)
        .await;
    let post = |route: &str, body: Value| {
        let url = format!("{base}{route}");
        async move {
            let http = reqwest::Client::new();
            let r = http.post(url).json(&body).send().await.unwrap();
            r.json::<Value>().await.unwrap()
        }
    };
    let ask = json!({ "model": "nomic-embed-text", "input": "a", "prompt": "a", "encoding_format": "base64" });
    let v = post("/v1/embeddings", ask.clone()).await;
    let got = base64
        .decode(v["data"][0]["embedding"].as_str().unwrap())
        .unwrap();
    let got: Vec<f32> = got
        .as_chunks()
        .0
        .iter()
        .map(|b| f32::from_le_bytes(*b))
        .collect();
    assert_eq!(got, numbers);
    let v = post(
        "/v1/embeddings",
        json!({ "model": "nomic-embed-text", "input": "a" }),
    )
    .await;
    assert_eq!(v["data"][0]["embedding"], json!(numbers));
    // Ollama's routes keep lists of numbers whatever the client sends.
    assert_eq!(
        post("/api/embed", ask.clone()).await["embeddings"],
        json!([numbers])
    );
    assert_eq!(
        post("/api/embeddings", ask).await["embedding"],
        json!(numbers)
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

    // `/api/generate` too, with the answer's own field, whatever the
    // `keep_alive`.
    let r: Value = http
        .post(format!("{base}/api/generate"))
        .json(&json!({ "model": "gemma3-12b", "keep_alive": "10m" }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(
        (&r["done"], &r["done_reason"], &r["response"]),
        (&json!(true), &json!("load"), &json!(""))
    );
    assert_eq!(fake.loaded.lock().unwrap().len(), 2);
    assert_eq!(fake.records(4).await[3], ("/api/generate".into(), true));
}

fn managed() -> Config {
    Config {
        manage: true,
        ..Config::default()
    }
}

#[tokio::test]
async fn installing_and_deleting_are_refused_until_turned_on() {
    let (base, _mock, fake, _stop) = start(Config::default()).await;
    let http = reqwest::Client::new();
    for (method, path) in [
        (reqwest::Method::POST, "/api/pull"),
        (reqwest::Method::DELETE, "/api/delete"),
    ] {
        let r = http
            .request(method, format!("{base}{path}"))
            .json(&json!({ "model": "gemma3-12b" }))
            .send()
            .await
            .unwrap();
        assert_eq!(r.status(), 403, "{path}");
        let v: Value = r.json().await.unwrap();
        assert!(v["error"].as_str().unwrap().contains("Servidor local"));
    }
    assert!(fake.deleted.lock().unwrap().is_empty());

    // Turned on, the key and the web pages' refusal still stand.
    let cfg = Config {
        api_key: Some("segredo".into()),
        ..managed()
    };
    let (base, _mock, fake, _stop) = start(cfg).await;
    let ask = |key: &str, origin: &str| {
        http.delete(format!("{base}/api/delete"))
            .bearer_auth(key)
            .header("origin", origin)
            .json(&json!({ "model": "gemma3-12b" }))
            .send()
    };
    assert_eq!(ask("errada", "app://x").await.unwrap().status(), 401);
    let web = ask("segredo", "https://evil.example").await.unwrap();
    assert_eq!(web.status(), 403);
    assert!(fake.deleted.lock().unwrap().is_empty());
}

#[tokio::test]
async fn a_pull_speaks_ollamas_lines() {
    let (base, _mock, fake, _stop) = start(managed()).await;
    let http = reqwest::Client::new();
    let pull = |body: Value| http.post(format!("{base}/api/pull")).json(&body).send();

    let r = pull(json!({ "model": "qwen3-8b:q4_k_m" })).await.unwrap();
    assert_eq!(r.status(), 200);
    assert_eq!(r.headers()["content-type"], "application/x-ndjson");
    let text = r.text().await.unwrap();
    let digest = text
        .split("\"digest\":\"")
        .nth(1)
        .and_then(|s| s.split('"').next())
        .unwrap()
        .to_string();
    assert_eq!(digest.len(), "sha256:".len() + 64);
    let short = &digest[7..19];
    let bytes = format!("{{\"status\":\"pulling {short}\",\"digest\":\"{digest}\",\"total\":1000");
    assert_eq!(
        text,
        format!(
            "{{\"status\":\"pulling manifest\"}}\n\
             {bytes}}}\n\
             {bytes},\"completed\":400}}\n\
             {bytes},\"completed\":1000}}\n\
             {{\"status\":\"verifying sha256 digest\"}}\n\
             {{\"status\":\"writing manifest\"}}\n\
             {{\"status\":\"success\"}}\n"
        )
    );

    // Whole: only how it ended.
    let r = pull(json!({ "name": "qwen3-8b", "stream": false }))
        .await
        .unwrap();
    let v: Value = r.json().await.unwrap();
    assert_eq!(v, json!({ "status": "success" }));

    // Not in the catalog: nothing is fetched, whatever the name says.
    for name in ["llama3", "https://evil.example/x.gguf", "../qwen3-8b"] {
        let r = pull(json!({ "model": name })).await.unwrap();
        assert_eq!(r.status(), 404, "{name}");
        let v: Value = r.json().await.unwrap();
        assert!(v["error"].as_str().unwrap().contains(name));
    }
    // Refused before the first line: an HTTP error.
    let r = pull(json!({ "model": "cheio" })).await.unwrap();
    assert_eq!(r.status(), 403);
    let v: Value = r.json().await.unwrap();
    assert_eq!(v["error"], "a internet está desligada");
    // Broken on the way: an error line and no success.
    let text = pull(json!({ "model": "cai" }))
        .await
        .unwrap()
        .text()
        .await
        .unwrap();
    assert!(!text.contains("success"), "{text}");
    assert_eq!(
        text.lines().last().unwrap(),
        "{\"error\":\"a conexão caiu\"}"
    );
    let r = pull(json!({ "model": "cai", "stream": false }))
        .await
        .unwrap();
    assert_eq!(r.status(), 503);
    let ok: Vec<bool> = fake.records(5).await.iter().map(|(_, ok)| *ok).collect();
    assert_eq!(ok, [true, true, false, false, false]);
}

#[tokio::test]
async fn a_client_that_leaves_stops_the_download() {
    let (base, _mock, fake, _stop) = start(managed()).await;
    let http = reqwest::Client::new();
    for (i, stream) in [true, false].into_iter().enumerate() {
        let asked = http
            .post(format!("{base}/api/pull"))
            .json(&json!({ "model": "eterno", "stream": stream }))
            .timeout(std::time::Duration::from_millis(500))
            .send()
            .await;
        match asked {
            Ok(mut r) => {
                assert!(r.chunk().await.unwrap().is_some());
                drop(r);
            }
            Err(e) => assert!(!stream && e.is_timeout(), "{e}"),
        }
        for _ in 0..100 {
            if *fake.abandoned.lock().unwrap() > i as u32 {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        }
        assert_eq!(*fake.abandoned.lock().unwrap(), i as u32 + 1, "{stream}");
    }
}

#[tokio::test]
async fn deleting_answers_what_the_person_said() {
    let (base, _mock, fake, _stop) = start(managed()).await;
    let http = reqwest::Client::new();
    let delete = |name: &str| {
        http.delete(format!("{base}/api/delete"))
            .json(&json!({ "model": name }))
            .send()
    };
    let r = delete("gemma3-12b").await.unwrap();
    assert_eq!(r.status(), 200);
    assert_eq!(r.text().await.unwrap(), "");
    assert_eq!(
        fake.deleted.lock().unwrap().as_slice(),
        ["gemma3-12b/q4_k_m"]
    );
    let r = delete("nomic-embed-text").await.unwrap();
    assert_eq!(r.status(), 403);
    let v: Value = r.json().await.unwrap();
    assert!(v["error"].as_str().unwrap().contains("2 minutos"));
    assert_eq!(delete("llama3").await.unwrap().status(), 404);
    let ok: Vec<bool> = fake.records(2).await.iter().map(|(_, ok)| *ok).collect();
    assert_eq!(ok, [true, false]);
}

#[tokio::test]
async fn allowed_apps_get_cors_and_containers_get_in() {
    let (base, _mock, _fake, _stop) = start(Config {
        api_key: Some("segredo".into()),
        ..Config::default()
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

/// Parses `event:`/`data:` pairs of an Anthropic SSE answer.
fn anthropic_events(text: &str) -> Vec<(String, Value)> {
    text.split("\n\n")
        .filter(|b| !b.trim().is_empty())
        .map(|block| {
            let mut name = String::new();
            let mut data = Value::Null;
            for line in block.lines() {
                if let Some(n) = line.strip_prefix("event: ") {
                    name = n.to_string();
                } else if let Some(d) = line.strip_prefix("data: ") {
                    data = serde_json::from_str(d).unwrap();
                }
            }
            (name, data)
        })
        .collect()
}

#[tokio::test]
async fn anthropic_clients_get_messages_whole_and_streamed() {
    let (base, mock, fake, _stop) = start(Config {
        api_key: Some("segredo".into()),
        ..Config::default()
    })
    .await;
    Mock::given(method("POST"))
        .and(path("/v1/chat/completions"))
        .and(body_partial_json(json!({
            "model": "llamacpp:gemma3-12b/q4_k_m", "stream": false,
            "max_tokens": 32, "top_k": 40, "stop": ["FIM"]
        })))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "choices": [{ "message": { "role": "assistant", "content": "391" }, "finish_reason": "stop" }],
            "usage": { "prompt_tokens": 12, "completion_tokens": 1 }
        })))
        .mount(&mock)
        .await;
    Mock::given(method("POST"))
        .and(path("/v1/chat/completions"))
        .and(body_partial_json(
            json!({ "stream": true, "stream_options": { "include_usage": true } }),
        ))
        .respond_with(ResponseTemplate::new(200).set_body_raw(SSE, "text/event-stream"))
        .mount(&mock)
        .await;
    let http = reqwest::Client::new();
    let ask = json!({
        "model": "gemma3-12b",
        "max_tokens": 32,
        "top_k": 40,
        "stop_sequences": ["FIM"],
        "system": [{ "type": "text", "text": "seja breve" }],
        "messages": [{ "role": "user", "content": [{ "type": "text", "text": "17*23" }] }]
    });

    // Anthropic's SDKs send the key in x-api-key.
    let r = http
        .post(format!("{base}/v1/messages"))
        .header("x-api-key", "segredo")
        .header("anthropic-version", "2023-06-01")
        .json(&ask)
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), 200);
    let m: Value = r.json().await.unwrap();
    assert_eq!(m["type"], "message");
    assert_eq!(m["role"], "assistant");
    assert_eq!(m["model"], "gemma3-12b");
    assert!(m["id"].as_str().unwrap().starts_with("msg_"));
    assert_eq!(m["content"], json!([{ "type": "text", "text": "391" }]));
    assert_eq!(m["stop_reason"], "end_turn");
    assert_eq!(
        m["usage"],
        json!({ "input_tokens": 12, "output_tokens": 1 })
    );

    let mut streamed = ask.clone();
    streamed["stream"] = json!(true);
    let r = http
        .post(format!("{base}/v1/messages"))
        .header("x-api-key", "segredo")
        .json(&streamed)
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), 200);
    assert_eq!(r.headers()["content-type"], "text/event-stream");
    let events = anthropic_events(&r.text().await.unwrap());
    let names: Vec<&str> = events.iter().map(|e| e.0.as_str()).collect();
    assert_eq!(
        names,
        [
            "message_start",
            "ping",
            "content_block_start",
            "content_block_delta",
            "content_block_delta",
            "content_block_stop",
            "message_delta",
            "message_stop"
        ]
    );
    for (name, data) in &events {
        assert_eq!(&data["type"], name, "data.type is the event name");
    }
    let said: String = events
        .iter()
        .filter_map(|e| e.1.pointer("/delta/text").and_then(Value::as_str))
        .collect();
    assert_eq!(said, "Olá!");
    assert_eq!(events[3].1["delta"]["type"], "text_delta");
    assert_eq!(events[6].1["delta"]["stop_reason"], "end_turn");
    assert_eq!(events[6].1["usage"]["output_tokens"], 2);

    // Errors in Anthropic's shape.
    let r = http
        .post(format!("{base}/v1/messages"))
        .json(&ask)
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), 401);
    let e: Value = r.json().await.unwrap();
    assert_eq!(e["type"], "error");
    assert_eq!(e["error"]["type"], "authentication_error");
    let mut bad_choice = ask.clone();
    bad_choice["tools"] = json!([{ "name": "hora", "input_schema": { "type": "object" } }]);
    bad_choice["tool_choice"] = json!({ "type": "talvez" });
    let r = http
        .post(format!("{base}/v1/messages"))
        .bearer_auth("segredo")
        .json(&bad_choice)
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), 400);
    let e: Value = r.json().await.unwrap();
    assert_eq!(e["error"]["type"], "invalid_request_error");
    assert!(e["error"]["message"]
        .as_str()
        .unwrap()
        .contains("tool_choice"));
    let mut unknown = ask.clone();
    unknown["model"] = json!("claude-sonnet-4-5");
    let r = http
        .post(format!("{base}/v1/messages"))
        .bearer_auth("segredo")
        .json(&unknown)
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), 404);
    let e: Value = r.json().await.unwrap();
    assert_eq!(e["error"]["type"], "not_found_error");
    // Refused requests load nothing.
    assert_eq!(fake.loaded.lock().unwrap().len(), 2);
}

#[tokio::test]
async fn anthropic_token_count_uses_the_models_template() {
    let (base, mock, _fake, _stop) = start(Config::default()).await;
    Mock::given(method("POST"))
        .and(path("/apply-template"))
        .and(body_partial_json(json!({
            "messages": [{ "role": "system", "content": "s" }, { "role": "user", "content": "oi" }]
        })))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({ "prompt": "<s>s oi" })))
        .mount(&mock)
        .await;
    Mock::given(method("POST"))
        .and(path("/tokenize"))
        // The template wrote BOS already: not added a second time.
        .and(body_partial_json(
            json!({ "content": "<s>s oi", "add_special": false }),
        ))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({ "tokens": [1, 2, 3, 4] })))
        .mount(&mock)
        .await;
    let r: Value = reqwest::Client::new()
        .post(format!("{base}/v1/messages/count_tokens"))
        .json(&json!({ "model": "gemma3-12b", "system": "s", "messages": [{ "role": "user", "content": "oi" }] }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(r, json!({ "input_tokens": 4 }));
}

#[tokio::test]
async fn ps_lists_the_models_in_memory() {
    let (base, _mock, fake, _stop) = start(Config::default()).await;
    let ps: Value = reqwest::Client::new()
        .get(format!("{base}/api/ps"))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let models = ps["models"].as_array().unwrap();
    assert_eq!(models.len(), 2, "only installed models");
    let chat = &models[0];
    assert_eq!(chat["name"], "gemma3-12b:q4_k_m");
    assert_eq!(chat["model"], "gemma3-12b:q4_k_m");
    assert_eq!(chat["size"], 7_300_000_000u64);
    assert_eq!(chat["size_vram"], 7_000_000_000u64);
    assert_eq!(chat["context_length"], 16_384);
    assert_eq!(chat["expires_at"], "2026-11-04T12:00:00Z");
    assert_eq!(chat["details"]["family"], "gemma3");
    assert_eq!(chat["digest"].as_str().unwrap().len(), 64);
    let embed = &models[1];
    assert_eq!(embed["name"], "nomic-embed-text:f16");
    assert_eq!(embed["size_vram"], 274_290_560u64);
    assert_eq!(embed["context_length"], 8192);
    assert!(embed["expires_at"].as_str().unwrap().starts_with("2318"));
    assert!(fake.loaded.lock().unwrap().is_empty(), "nothing loaded");
}

#[tokio::test]
async fn num_ctx_reaches_the_load_and_keep_alive_zero_frees_after_the_answer() {
    let (base, mock, fake, _stop) = start(Config::default()).await;
    Mock::given(method("POST"))
        .and(path("/v1/chat/completions"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "choices": [{ "message": { "role": "assistant", "content": "ok" }, "finish_reason": "stop" }]
        })))
        .mount(&mock)
        .await;
    let http = reqwest::Client::new();
    let msgs = json!([{ "role": "user", "content": "oi" }]);
    for (body, route) in [
        (
            json!({ "model": "gemma3-12b", "messages": msgs, "stream": false, "options": { "num_ctx": 16384 } }),
            "/api/chat",
        ),
        // Larger than the model: its maximum.
        (
            json!({ "model": "gemma3-12b", "prompt": "oi", "stream": false, "options": { "num_ctx": 1_000_000 } }),
            "/api/generate",
        ),
        // OpenAI clients: as an extra field, removed before llama-server.
        (
            json!({ "model": "gemma3-12b", "messages": msgs, "num_ctx": 4096 }),
            "/v1/chat/completions",
        ),
        (
            json!({ "model": "gemma3-12b", "messages": msgs, "options": { "num_ctx": 8192 } }),
            "/v1/chat/completions",
        ),
        (
            json!({ "model": "gemma3-12b", "messages": msgs }),
            "/v1/chat/completions",
        ),
    ] {
        let r = http
            .post(format!("{base}{route}"))
            .json(&body)
            .send()
            .await
            .unwrap();
        assert_eq!(r.status(), 200, "{route}");
        r.bytes().await.unwrap();
    }
    assert_eq!(
        fake.contexts.lock().unwrap().as_slice(),
        [Some(16_384), Some(131_072), Some(4096), Some(8192), None]
    );
    for req in mock.received_requests().await.unwrap() {
        let b: Value = serde_json::from_slice(&req.body).unwrap();
        assert!(b.get("num_ctx").is_none(), "{b}");
        assert!(b.pointer("/options/num_ctx").is_none(), "{b}");
    }
    assert!(fake.unloaded.lock().unwrap().is_empty());

    // keep_alive 0 with a question: answered without waiting for the
    // engine to stop, then freed.
    *fake.unload_delay.lock().unwrap() = std::time::Duration::from_secs(3);
    let asked = std::time::Instant::now();
    let r: Value = http
        .post(format!("{base}/api/chat"))
        .json(&json!({ "model": "gemma3-12b", "messages": msgs, "stream": false, "keep_alive": 0 }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(r["message"]["content"], "ok");
    assert!(
        asked.elapsed() < std::time::Duration::from_secs(2),
        "the answer waited for the unload"
    );
    assert!(fake.unloaded.lock().unwrap().is_empty());
    for _ in 0..100 {
        if !fake.unloaded.lock().unwrap().is_empty() {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }
    assert_eq!(
        fake.unloaded.lock().unwrap().as_slice(),
        ["gemma3-12b/q4_k_m"]
    );
    *fake.unload_delay.lock().unwrap() = std::time::Duration::ZERO;
    // A duration or forever keeps it.
    for keep in [json!("5m"), json!(-1)] {
        http.post(format!("{base}/api/chat"))
            .json(&json!({ "model": "gemma3-12b", "messages": msgs, "stream": false, "keep_alive": keep }))
            .send()
            .await
            .unwrap()
            .bytes()
            .await
            .unwrap();
    }
    assert_eq!(fake.unloaded.lock().unwrap().len(), 1);
}

#[tokio::test]
async fn lan_mode_needs_a_key_and_accepts_lan_hosts() {
    // No key: the server does not start.
    let listener = buro_api_server::bind(0).await.unwrap();
    let fake = Fake::new("http://127.0.0.1:9".into());
    let res = buro_api_server::serve(
        listener,
        fake,
        Config {
            lan: true,
            ..Config::default()
        },
        CancellationToken::new(),
    )
    .await;
    assert!(matches!(
        res,
        Err(buro_api_server::ServeError::LanWithoutKey)
    ));

    let (base, _mock, _fake, _stop) = start(Config {
        api_key: Some("segredo".into()),
        lan: true,
        host_names: vec!["meu-pc".into(), "meu-pc.local".into()],
        manage: false,
    })
    .await;
    let http = reqwest::Client::new();
    let status = |host: &'static str, key: Option<&'static str>| {
        let mut r = http.get(format!("{base}/api/tags")).header("host", host);
        if let Some(k) = key {
            r = r.bearer_auth(k);
        }
        async move { r.send().await.unwrap().status().as_u16() }
    };
    assert_eq!(status("192.168.1.20:11434", Some("segredo")).await, 200);
    assert_eq!(status("10.0.0.7:11434", Some("segredo")).await, 200);
    assert_eq!(status("meu-pc.local:11434", Some("segredo")).await, 200);
    assert_eq!(status("127.0.0.1:11434", Some("segredo")).await, 200);
    assert_eq!(status("192.168.1.20:11434", None).await, 401);
    assert_eq!(status("192.168.1.20:11434", Some("errada")).await, 401);
    assert_eq!(status("evil.example:11434", Some("segredo")).await, 403);
    assert_eq!(status("8.8.8.8:11434", Some("segredo")).await, 403);
    // Web pages stay out from the network too.
    let r = http
        .get(format!("{base}/api/tags"))
        .header("host", "192.168.1.20:11434")
        .header("origin", "http://192.168.1.30:8080")
        .bearer_auth("segredo")
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), 403);

    // Off: the same LAN address is refused.
    let (base, _mock, _fake, _stop) = start(Config {
        api_key: Some("segredo".into()),
        ..Config::default()
    })
    .await;
    let r = http
        .get(format!("{base}/api/tags"))
        .header("host", "192.168.1.20:11434")
        .bearer_auth("segredo")
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), 403);
}

/// A llama-server that reasons forever, one chunk every 50 ms, and tells
/// when its connection was closed.
async fn endless_reasoning() -> (String, Arc<std::sync::atomic::AtomicBool>) {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let closed = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let flag = closed.clone();
    tokio::spawn(async move {
        let (mut sock, _) = listener.accept().await.unwrap();
        let mut buf = vec![0u8; 65_536];
        let _ = sock.read(&mut buf).await;
        let head = "HTTP/1.1 200 OK\r\ncontent-type: text/event-stream\r\n\
                    transfer-encoding: chunked\r\n\r\n";
        if sock.write_all(head.as_bytes()).await.is_err() {
            return;
        }
        let data = "data: {\"choices\":[{\"delta\":{\"reasoning_content\":\"hmm \"}}]}\n\n";
        let chunk = format!("{:x}\r\n{data}\r\n", data.len());
        for _ in 0..400 {
            if sock.write_all(chunk.as_bytes()).await.is_err() || sock.flush().await.is_err() {
                flag.store(true, std::sync::atomic::Ordering::SeqCst);
                return;
            }
            tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        }
    });
    (format!("http://{addr}"), closed)
}

#[tokio::test]
async fn a_client_that_leaves_while_the_model_reasons_stops_the_generation() {
    let (upstream, closed) = endless_reasoning().await;
    let (base, fake, stop) = start_on(upstream, Config::default()).await;
    // Streamed, without `thinking`: the reasoning sends nothing.
    let mut r = reqwest::Client::new()
        .post(format!("{base}/v1/messages"))
        .json(&json!({
            "model": "gemma3-12b", "max_tokens": 64, "stream": true,
            "messages": [{ "role": "user", "content": "oi" }]
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), 200);
    let first = r.chunk().await.unwrap().unwrap();
    assert!(String::from_utf8_lossy(&first).contains("message_start"));
    drop(r);
    for _ in 0..60 {
        if closed.load(std::sync::atomic::Ordering::SeqCst) {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }
    assert!(
        closed.load(std::sync::atomic::Ordering::SeqCst),
        "llama-server kept generating for a client that left"
    );
    // The client's choice, not a failure.
    assert_eq!(fake.records(1).await, [("/v1/messages".into(), true)]);
    stop.cancel();
}

/// An engine that sends `sse` to every request and then closes the
/// connection: in the middle of the HTTP answer (`clean: false`), or after
/// a proper end of it.
async fn engine_that_stops(sse: &'static str, clean: bool) -> String {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        while let Ok((mut sock, _)) = listener.accept().await {
            let mut buf = vec![0u8; 65_536];
            let _ = sock.read(&mut buf).await;
            let end = if clean { "0\r\n\r\n" } else { "" };
            let answer = format!(
                "HTTP/1.1 200 OK\r\ncontent-type: text/event-stream\r\nconnection: close\r\n\
                 transfer-encoding: chunked\r\n\r\n{:x}\r\n{sse}\r\n{end}",
                sse.len()
            );
            let _ = sock.write_all(answer.as_bytes()).await;
            let _ = sock.shutdown().await;
        }
    });
    format!("http://{addr}")
}

const STREAMED: [(&str, &str); 4] = [
    (
        "/api/chat",
        r#"{"model":"gemma3-12b","keep_alive":0,"messages":[{"role":"user","content":"oi"}]}"#,
    ),
    (
        "/v1/chat/completions",
        r#"{"model":"gemma3-12b","stream":true,"messages":[{"role":"user","content":"oi"}]}"#,
    ),
    (
        "/v1/messages",
        r#"{"model":"gemma3-12b","stream":true,"max_tokens":9,"messages":[{"role":"user","content":"oi"}]}"#,
    ),
    (
        "/v1/responses",
        r#"{"model":"gemma3-12b","stream":true,"input":"oi"}"#,
    ),
];

/// What each API sends only when the answer is complete.
const ENDINGS: [&str; 4] = [
    "\"done\":true",
    "[DONE]",
    "message_stop",
    "response.completed",
];

async fn ask(base: &str, route: &str, body: &str) -> String {
    reqwest::Client::new()
        .post(format!("{base}{route}"))
        .header("content-type", "application/json")
        .body(body.to_string())
        .send()
        .await
        .unwrap()
        .text()
        .await
        .unwrap()
}

#[tokio::test]
async fn an_answer_the_engine_did_not_finish_never_looks_complete() {
    const CUT: &str = "data: {\"choices\":[{\"index\":0,\"delta\":{\"content\":\"apague \"}}]}\n\n\
data: {\"choices\":[{\"index\":0,\"delta\":{\"content\":\"a pas\"}}]}\n\n";
    for clean in [false, true] {
        let upstream = engine_that_stops(CUT, clean).await;
        let (base, fake, stop) = start_on(upstream, Config::default()).await;
        for (i, (route, body)) in STREAMED.into_iter().enumerate() {
            let text = ask(&base, route, body).await;
            assert!(text.contains("a pas"), "{route}: {text}");
            for ending in ENDINGS {
                assert!(!text.contains(ending), "{route} looks complete: {text}");
            }
            assert!(text.contains("\"error\""), "{route}: {text}");
            assert_eq!(fake.records(i + 1).await[i], (route.to_string(), false));
        }
        // `keep_alive: 0` frees the model after a failure too.
        for _ in 0..100 {
            if !fake.unloaded.lock().unwrap().is_empty() {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        }
        assert_eq!(fake.unloaded.lock().unwrap().len(), 1);
        stop.cancel();
    }
}

#[tokio::test]
async fn a_finished_answer_without_done_is_complete() {
    const FINISHED: &str = "data: {\"choices\":[{\"index\":0,\"delta\":{\"content\":\"Olá\"},\"finish_reason\":\"stop\"}]}\n\n";
    let upstream = engine_that_stops(FINISHED, false).await;
    let (base, fake, stop) = start_on(upstream, Config::default()).await;
    for (i, (route, body)) in STREAMED.into_iter().enumerate() {
        let text = ask(&base, route, body).await;
        assert!(text.contains(ENDINGS[i]), "{route}: {text}");
        assert_eq!(fake.records(i + 1).await[i], (route.to_string(), true));
    }
    stop.cancel();
}

#[tokio::test]
async fn a_tool_call_with_broken_arguments_is_an_error() {
    let (base, mock, fake, _stop) = start(Config::default()).await;
    let call = json!({ "index": 0, "id": "c1", "type": "function",
        "function": { "name": "apagar", "arguments": "{\"pasta\":" } });
    let sse = format!(
        "data: {}\n\ndata: [DONE]\n\n",
        json!({ "choices": [{ "index": 0, "delta": { "tool_calls": [call] }, "finish_reason": "tool_calls" }] })
    );
    Mock::given(method("POST"))
        .and(body_partial_json(json!({ "stream": true })))
        .respond_with(ResponseTemplate::new(200).set_body_raw(sse, "text/event-stream"))
        .mount(&mock)
        .await;
    Mock::given(method("POST"))
        .and(body_partial_json(json!({ "stream": false })))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({ "choices": [{
            "message": { "content": null, "tool_calls": [call] }, "finish_reason": "tool_calls" }] })))
        .mount(&mock)
        .await;
    let http = reqwest::Client::new();
    for route in ["/api/chat", "/v1/messages"] {
        let mut body = json!({ "model": "gemma3-12b", "max_tokens": 9, "stream": true,
            "messages": [{ "role": "user", "content": "oi" }] });
        let text = ask(&base, route, &body.to_string()).await;
        assert!(
            text.contains("apagar") && text.contains("\"error\""),
            "{text}"
        );
        for ending in ENDINGS {
            assert!(!text.contains(ending), "{route}: {text}");
        }
        body["stream"] = json!(false);
        let r = http
            .post(format!("{base}{route}"))
            .json(&body)
            .send()
            .await
            .unwrap();
        assert_eq!(r.status(), 502, "{route}");
    }
    assert!(fake.records(4).await.iter().all(|(_, ok)| !ok));
}

#[tokio::test]
async fn stored_responses_are_refused_not_ignored() {
    let (base, _mock, fake, _stop) = start(Config::default()).await;
    let http = reqwest::Client::new();
    for field in ["previous_response_id", "conversation"] {
        let mut body = json!({ "model": "gemma3-12b", "input": "e o segundo?" });
        body[field] = json!("resp_1");
        let r = http
            .post(format!("{base}/v1/responses"))
            .json(&body)
            .send()
            .await
            .unwrap();
        assert_eq!(r.status(), 400);
        let e: Value = r.json().await.unwrap();
        assert_eq!(e["error"]["code"], "unsupported_parameter");
        assert_eq!(e["error"]["param"], field);
    }
    assert!(fake.loaded.lock().unwrap().is_empty());
}

/// What Claude Code does: tools in the request, a `tool_use` back, then the
/// `tool_result` in the next turn.
#[tokio::test]
async fn anthropic_tools_round_trip_like_claude_code() {
    let (base, mock, _fake, _stop) = start(Config::default()).await;
    // First turn: the engine asks for a tool.
    Mock::given(method("POST"))
        .and(path("/v1/chat/completions"))
        .and(body_partial_json(json!({
            "tools": [{ "type": "function", "function": { "name": "Read" } }],
            "messages": [{ "role": "user", "content": "leia a.txt" }]
        })))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "choices": [{ "finish_reason": "tool_calls", "message": { "role": "assistant", "content": null,
                "tool_calls": [{ "id": "call_1", "type": "function",
                    "function": { "name": "Read", "arguments": "{\"file_path\":\"a.txt\"}" } }] } }],
            "usage": { "prompt_tokens": 50, "completion_tokens": 9 }
        })))
        .mount(&mock)
        .await;
    // Second turn: the result goes back as a tool message.
    Mock::given(method("POST"))
        .and(path("/v1/chat/completions"))
        .and(body_partial_json(json!({
            "messages": [
                { "role": "user", "content": "leia a.txt" },
                { "role": "assistant", "tool_calls": [{ "id": "call_1" }] },
                { "role": "tool", "tool_call_id": "call_1", "content": "olá mundo" }
            ]
        })))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "choices": [{ "finish_reason": "stop", "message": { "role": "assistant", "content": "Diz: olá mundo" } }]
        })))
        .with_priority(1)
        .mount(&mock)
        .await;
    let http = reqwest::Client::new();
    let tools = json!([{ "name": "Read", "description": "Lê um arquivo",
        "input_schema": { "type": "object", "properties": { "file_path": { "type": "string" } }, "required": ["file_path"] } }]);
    let r = http
        .post(format!("{base}/v1/messages"))
        .json(
            &json!({ "model": "gemma3-12b", "max_tokens": 200, "tools": tools,
            "messages": [{ "role": "user", "content": "leia a.txt" }] }),
        )
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), 200);
    let m: Value = r.json().await.unwrap();
    assert_eq!(m["stop_reason"], "tool_use");
    assert_eq!(
        m["content"],
        json!([{ "type": "tool_use", "id": "call_1", "name": "Read", "input": { "file_path": "a.txt" } }])
    );

    let r = http
        .post(format!("{base}/v1/messages"))
        .json(&json!({ "model": "gemma3-12b", "max_tokens": 200, "tools": tools,
            "messages": [
                { "role": "user", "content": "leia a.txt" },
                { "role": "assistant", "content": m["content"] },
                { "role": "user", "content": [{ "type": "tool_result", "tool_use_id": "call_1", "content": "olá mundo" }] }
            ] }))
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), 200);
    let m: Value = r.json().await.unwrap();
    assert_eq!(m["stop_reason"], "end_turn");
    assert_eq!(m["content"][0]["text"], "Diz: olá mundo");
}

/// A two-turn tool conversation through `/api/chat`: the ids the engine
/// gave come back to it, and a client that drops them still gets each
/// result tied to its call.
#[tokio::test]
async fn ollama_tool_conversations_keep_their_ids() {
    let (base, mock, _fake, _stop) = start(Config::default()).await;
    let call = |i: u64, id: &str, city: &str| {
        json!({ "index": i, "id": id, "type": "function",
            "function": { "name": "clima", "arguments": json!({ "cidade": city }).to_string() } })
    };
    Mock::given(path("/v1/chat/completions"))
        .respond_with(
            ResponseTemplate::new(200).set_body_json(json!({ "choices": [{
            "finish_reason": "tool_calls", "message": { "content": null,
                "tool_calls": [call(0, "xA1", "Recife"), call(1, "xB2", "Natal")] } }] })),
        )
        .mount(&mock)
        .await;
    let ask = |messages: Value| {
        let body = json!({ "model": "gemma3-12b", "stream": false, "messages": messages });
        let base = base.clone();
        async move {
            let text = ask(&base, "/api/chat", &body.to_string()).await;
            serde_json::from_str::<Value>(&text).unwrap()
        }
    };
    let user = json!({ "role": "user", "content": "clima?" });
    let first = ask(json!([user])).await["message"].clone();
    assert_eq!(first["tool_calls"][0]["id"], "xA1");
    assert_eq!(first["tool_calls"][1]["id"], "xB2");
    assert_eq!(first["tool_calls"][1]["function"]["index"], 1);

    let answer = |id: &str, text: &str| json!({ "role": "tool", "tool_name": "clima", "tool_call_id": id, "content": text });
    ask(json!([
        user,
        first,
        answer("xB2", "sol"),
        answer("xA1", "chuva")
    ]))
    .await;
    // The same turn from a client that knows no ids.
    let mut bare = first.clone();
    for c in bare["tool_calls"].as_array_mut().unwrap() {
        c.as_object_mut().unwrap().remove("id");
    }
    let by_name = |text: &str| json!({ "role": "tool", "tool_name": "clima", "content": text });
    ask(json!([user, bare, by_name("chuva"), by_name("sol")])).await;

    let sent: Vec<Value> = mock
        .received_requests()
        .await
        .unwrap()
        .iter()
        .map(|r| serde_json::from_slice::<Value>(&r.body).unwrap()["messages"].clone())
        .collect();
    assert_eq!(sent[1][1]["tool_calls"][0]["id"], "xA1");
    assert_eq!(sent[1][2]["tool_call_id"], "xB2");
    assert_eq!(sent[1][3]["tool_call_id"], "xA1");
    let ids = [
        &sent[2][1]["tool_calls"][0]["id"],
        &sent[2][1]["tool_calls"][1]["id"],
    ];
    assert_ne!(ids[0], ids[1]);
    assert_eq!(&sent[2][2]["tool_call_id"], ids[0]);
    assert_eq!(&sent[2][3]["tool_call_id"], ids[1]);
}

/// llama-server's refusal of a prompt longer than the context: a plain
/// 400, also for streams. A character counts as a token here.
struct SmallContext(usize);

impl wiremock::Respond for SmallContext {
    fn respond(&self, req: &wiremock::Request) -> ResponseTemplate {
        let body: Value = serde_json::from_slice(&req.body).unwrap();
        let n: usize = body["messages"]
            .as_array()
            .unwrap()
            .iter()
            .map(|m| m["content"].as_str().unwrap_or("").chars().count())
            .sum();
        if n >= self.0 {
            return ResponseTemplate::new(400).set_body_json(json!({ "error": {
                "code": 400, "type": "exceed_context_size_error", "message": "exceeds",
                "n_prompt_tokens": n, "n_ctx": self.0 } }));
        }
        ResponseTemplate::new(200).set_body_raw(SSE, "text/event-stream")
    }
}

#[tokio::test]
async fn a_context_overflow_is_told_the_way_each_client_expects() {
    let (base, mock, fake, _stop) = start(Config::default()).await;
    Mock::given(path("/v1/chat/completions"))
        .respond_with(SmallContext(100))
        .mount(&mock)
        .await;
    let http = reqwest::Client::new();
    let long = "a".repeat(150);
    let message = json!([{ "role": "user", "content": long }]);
    let ask = |route: &str, body: Value| {
        let req = http.post(format!("{base}{route}")).json(&body);
        async move {
            let r = req.send().await.unwrap();
            (r.status().as_u16(), r.text().await.unwrap())
        }
    };
    let m = "gemma3-12b";
    let (s, text) = ask(
        "/v1/chat/completions",
        json!({ "model": m, "stream": true, "messages": message }),
    )
    .await;
    assert_eq!(s, 400);
    assert!(
        text.contains("\"code\":\"context_length_exceeded\""),
        "{text}"
    );
    let (s, text) = ask(
        "/v1/messages",
        json!({ "model": m, "stream": true, "max_tokens": 9, "messages": message }),
    )
    .await;
    assert_eq!(s, 400);
    assert!(text.contains("prompt is too long: 150 tokens > 100 maximum"));
    // Codex reads the code from the event, not from a 400.
    let (s, text) = ask(
        "/v1/responses",
        json!({ "model": m, "stream": true, "input": long }),
    )
    .await;
    assert_eq!(s, 200);
    assert!(text.starts_with("event: response.created"), "{text}");
    assert!(text.contains("event: response.failed"));
    assert!(text.contains("\"code\":\"context_length_exceeded\""));
    assert!(!text.contains("response.completed"));
    let (s, text) = ask("/v1/responses", json!({ "model": m, "input": long })).await;
    assert_eq!(s, 400);
    assert!(text.contains("context_length_exceeded"));
    // One message that alone does not fit: nothing to drop.
    let (s, text) = ask("/api/chat", json!({ "model": m, "messages": message })).await;
    assert_eq!(s, 400);
    assert!(text.contains("maximum context length is 100 tokens"));
    assert!(fake.records(5).await.iter().all(|(_, ok)| !ok));
}

#[tokio::test]
async fn ollama_chats_drop_their_oldest_turns_to_fit() {
    let (base, mock, fake, _stop) = start(Config::default()).await;
    Mock::given(path("/v1/chat/completions"))
        .respond_with(SmallContext(1000))
        .mount(&mock)
        .await;
    let filler = "x".repeat(200);
    let call = json!([{ "id": "c1", "function": { "name": "ler", "arguments": {} } }]);
    let mut messages = vec![json!({ "role": "system", "content": "regras" })];
    for _ in 0..6 {
        messages.push(json!({ "role": "user", "content": filler }));
        messages.push(json!({ "role": "assistant", "content": filler }));
    }
    messages.push(json!({ "role": "user", "content": "leia" }));
    messages.push(json!({ "role": "assistant", "content": "", "tool_calls": call }));
    messages.push(
        json!({ "role": "tool", "tool_name": "ler", "tool_call_id": "c1", "content": filler }),
    );
    let mut body = json!({ "model": "gemma3-12b", "messages": messages });
    let text = ask(&base, "/api/chat", &body.to_string()).await;
    assert!(text.contains("\"done\":true"), "{text}");
    assert!(!text.contains("error"), "{text}");
    let requests = mock.received_requests().await.unwrap();
    assert!((2..=5).contains(&requests.len()));
    let last: Value = serde_json::from_slice(&requests.last().unwrap().body).unwrap();
    let sent = last["messages"].as_array().unwrap();
    let roles: Vec<&str> = sent.iter().map(|m| m["role"].as_str().unwrap()).collect();
    assert_eq!(roles[..2], ["system", "user"]);
    // Something recent was kept, and the call with its result.
    assert!(sent.len() > 4 && sent.len() < messages.len(), "{roles:?}");
    assert_eq!(roles[roles.len() - 3..], ["user", "assistant", "tool"]);
    assert_eq!(sent[sent.len() - 2]["tool_calls"][0]["id"], "c1");
    assert_eq!(sent[sent.len() - 1]["tool_call_id"], "c1");
    assert_eq!(fake.records(1).await, [("/api/chat".into(), true)]);

    // `truncate: false`: the client wants the error.
    body["truncate"] = json!(false);
    let text = ask(&base, "/api/chat", &body.to_string()).await;
    assert!(text.contains("maximum context length is 1000 tokens"));
}

/// The real Codex CLI against BURO's `/v1/responses`, with a fake engine: a
/// command call first, then the answer after the command's output. Needs
/// `codex` installed. The values go without quotes, as BURO's launcher
/// passes them (Codex takes what is not TOML as plain text): `cargo test -p buro-api-server --test api -- --ignored codex`.
#[tokio::test]
#[ignore = "needs the Codex CLI installed"]
async fn real_codex_runs_a_command_through_buro() {
    let (base, mock, _fake, _stop) = start(Config::default()).await;
    let call = "data: {\"choices\":[{\"delta\":{\"tool_calls\":[{\"index\":0,\"id\":\"call_1\",\"type\":\"function\",\"function\":{\"name\":\"exec_command\",\"arguments\":\"\"}}]}}]}\n\n\
data: {\"choices\":[{\"delta\":{\"tool_calls\":[{\"index\":0,\"function\":{\"arguments\":\"{\\\"cmd\\\":\\\"echo BURO_OK_123\\\"}\"}}]}}]}\n\n\
data: {\"choices\":[{\"delta\":{},\"finish_reason\":\"tool_calls\"}]}\n\n\
data: [DONE]\n\n";
    let answer = "data: {\"choices\":[{\"delta\":{\"content\":\"Pronto: o comando respondeu.\"},\"finish_reason\":\"stop\"}]}\n\n\
data: {\"choices\":[],\"usage\":{\"prompt_tokens\":70,\"completion_tokens\":6}}\n\n\
data: [DONE]\n\n";
    Mock::given(method("POST"))
        .and(path("/v1/chat/completions"))
        .respond_with(ResponseTemplate::new(200).set_body_raw(call, "text/event-stream"))
        .mount(&mock)
        .await;
    // The second turn carries the command's output.
    Mock::given(method("POST"))
        .and(path("/v1/chat/completions"))
        .and(body_string_contains("BURO_OK_123"))
        .and(body_string_contains("\"role\":\"tool\""))
        .respond_with(ResponseTemplate::new(200).set_body_raw(answer, "text/event-stream"))
        .with_priority(1)
        .mount(&mock)
        .await;
    let dir = std::env::temp_dir().join(format!("buro-codex-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let codex = if cfg!(windows) { "codex.cmd" } else { "codex" };
    let out = tokio::process::Command::new(codex)
        .current_dir(&dir)
        .args([
            "exec",
            "--skip-git-repo-check",
            "-s",
            "read-only",
            "-c",
            "model_provider=buro",
            "-c",
            "model_providers.buro.name=BURO",
            "-c",
            &format!("model_providers.buro.base_url={base}/v1"),
            "-c",
            "model_providers.buro.wire_api=responses",
            "-c",
            "model_providers.buro.request_max_retries=0",
            "-c",
            "model_providers.buro.stream_max_retries=0",
            "-m",
            "gemma3-12b",
            "rode echo BURO_OK_123",
        ])
        .stdin(std::process::Stdio::null())
        .output()
        .await
        .expect("codex");
    let text = format!(
        "{}\n{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    let _ = std::fs::remove_dir_all(&dir);
    assert!(text.contains("Pronto: o comando respondeu."), "{text}");
    let asked: Vec<String> = mock
        .received_requests()
        .await
        .unwrap_or_default()
        .iter()
        .map(|r| String::from_utf8_lossy(&r.body).into_owned())
        .collect();
    assert!(asked.len() >= 2, "{asked:?}");
    assert!(
        asked[0].contains("\"exec_command\""),
        "the command tool went to the engine"
    );
}

/// A multipart form: the recording and its fields.
fn form(audio: &[u8], fields: &[(&str, &str)]) -> (String, Vec<u8>) {
    let mut body = Vec::new();
    for (name, value) in fields {
        body.extend_from_slice(
            format!(
                "--LIMITE\r\nContent-Disposition: form-data; name=\"{name}\"\r\n\r\n{value}\r\n"
            )
            .as_bytes(),
        );
    }
    body.extend_from_slice(
        b"--LIMITE\r\nContent-Disposition: form-data; name=\"file\"; filename=\"a.webm\"\r\n\r\n",
    );
    body.extend_from_slice(audio);
    body.extend_from_slice(b"\r\n--LIMITE--\r\n");
    ("multipart/form-data; boundary=LIMITE".into(), body)
}

const WAV: &[u8] = b"RIFF\0\0\0\0WAVEfmt ";

async fn send_audio(base: &str, audio: &[u8], fields: &[(&str, &str)]) -> (u16, String, String) {
    let (kind, body) = form(audio, fields);
    let r = reqwest::Client::new()
        .post(format!("{base}/v1/audio/transcriptions"))
        .bearer_auth("segredo")
        .header("content-type", kind)
        .body(body)
        .send()
        .await
        .unwrap();
    let status = r.status().as_u16();
    let kind = r.headers()["content-type"].to_str().unwrap().to_string();
    (status, kind, r.text().await.unwrap())
}

#[tokio::test]
async fn recordings_become_text() {
    let (base, _mock, fake, _stop) = start(Config::default()).await;
    let (s, _, text) = send_audio(
        &base,
        WAV,
        &[
            ("model", "whisper-1"),
            ("language", "pt-BR"),
            ("prompt", "Serafin\n"),
            ("temperature", "0"),
        ],
    )
    .await;
    assert_eq!((s, text.as_str()), (200, r#"{"text":"bom dia"}"#));
    let (s, kind, text) = send_audio(
        &base,
        WAV,
        &[("model", "whisper-large"), ("response_format", "text")],
    )
    .await;
    assert_eq!((s, text.as_str()), (200, "bom dia\n"));
    assert!(kind.starts_with("text/plain"));
    {
        let heard = fake.heard.lock().unwrap();
        assert_eq!(heard[0].model, "whisper-small/q5");
        assert_eq!(heard[0].audio.as_ref(), WAV);
        assert_eq!(heard[0].language.as_deref(), Some("pt"));
        assert_eq!(heard[0].prompt.as_deref(), Some("Serafin"));
        assert_eq!(heard[1].model, "whisper-large/q5");
        assert_eq!(heard[1].language, None);
    }

    // What BURO does not do is said, and no engine starts.
    for (audio, field, status, param) in [
        (
            WAV,
            ("response_format", "srt"),
            400,
            json!("response_format"),
        ),
        (WAV, ("temperature", "0.5"), 400, json!("temperature")),
        (WAV, ("stream", "true"), 400, json!("stream")),
        (WAV, ("language", "português"), 400, json!("language")),
        (WAV, ("model", "gigante"), 404, json!(null)),
        (
            b"\x1A\x45\xDF\xA3webm".as_slice(),
            ("model", ""),
            400,
            json!("file"),
        ),
        (b"".as_slice(), ("model", ""), 400, json!("file")),
    ] {
        let (s, _, text) = send_audio(&base, audio, &[field]).await;
        let v: Value = serde_json::from_str(&text).unwrap();
        assert_eq!((s, &v["error"]["param"]), (status, &param), "{field:?}");
    }
    assert_eq!(fake.heard.lock().unwrap().len(), 2);
    let route = "/v1/audio/transcriptions".to_string();
    assert_eq!(
        fake.records(2).await,
        [(route.clone(), true), (route, true)]
    );

    let r = reqwest::Client::new()
        .post(format!("{base}/v1/audio/transcriptions"))
        .json(&json!({ "file": "x" }))
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), 400);
    *fake.mute.lock().unwrap() = true;
    assert_eq!(send_audio(&base, WAV, &[]).await.0, 503);
}

#[tokio::test]
async fn text_becomes_a_voice() {
    let (base, _mock, fake, _stop) = start(Config::default()).await;
    let say = |body: Value| {
        let req = reqwest::Client::new()
            .post(format!("{base}/v1/audio/speech"))
            .json(&body);
        async move {
            let r = req.send().await.unwrap();
            let status = r.status().as_u16();
            let kind = r.headers()["content-type"].to_str().unwrap().to_string();
            (status, kind, r.bytes().await.unwrap())
        }
    };
    let (s, kind, audio) = say(json!({ "model": "tts-1", "voice": "alloy", "input": "Olá" })).await;
    assert_eq!((s, kind.as_str()), (200, "audio/wav"));
    assert_eq!(audio.as_ref(), b"RIFFaudio");
    let (s, kind, _) = say(json!({
        "model": "tts-1", "voice": "cadu", "input": "Olá", "response_format": "opus", "speed": 1.5
    }))
    .await;
    assert_eq!((s, kind.as_str()), (200, "audio/ogg"));
    // A voice of BURO named as the model.
    let (s, kind, _) = say(json!({
        "model": "cadu/medium", "voice": "nova", "input": "Olá", "response_format": "pcm"
    }))
    .await;
    assert_eq!((s, kind.as_str()), (200, "audio/pcm"));
    {
        let spoken = fake.spoken.lock().unwrap();
        assert_eq!(spoken[0].voice, "faber/medium");
        assert_eq!(
            (spoken[0].speed, spoken[0].format),
            (1.0, SpeechFormat::Wav)
        );
        assert_eq!(spoken[1].voice, "cadu/medium");
        assert_eq!(
            (spoken[1].speed, spoken[1].format),
            (1.5, SpeechFormat::Opus)
        );
        assert_eq!(spoken[2].voice, "cadu/medium");
    }

    for (extra, param) in [
        (json!({ "input": " " }), "input"),
        (json!({ "input": "a".repeat(4097) }), "input"),
        (json!({ "response_format": "mp3" }), "response_format"),
        (json!({ "stream_format": "sse" }), "stream_format"),
        (json!({ "instructions": "sussurre" }), "instructions"),
        (json!({ "speed": 9 }), "speed"),
        (json!({ "speed": "rápido" }), "speed"),
        (json!({ "voice": "ninguem" }), "voice"),
        (json!({ "model": "ninguem" }), "model"),
    ] {
        let mut body = json!({ "model": "tts-1", "voice": "alloy", "input": "Olá" });
        for (k, v) in extra.as_object().unwrap() {
            body[k] = v.clone();
        }
        let (s, _, text) = say(body).await;
        let v: Value = serde_json::from_slice(&text).unwrap();
        assert_eq!((s, &v["error"]["param"]), (400, &json!(param)), "{extra}");
    }
    assert_eq!(fake.spoken.lock().unwrap().len(), 3);
    let (s, _, _) = say(json!({ "model": "tts-1", "input": "falha" })).await;
    assert_eq!(s, 503);
    let oks: Vec<bool> = fake.records(4).await.into_iter().map(|r| r.1).collect();
    assert_eq!(oks, [true, true, true, false]);
    *fake.mute.lock().unwrap() = true;
    assert_eq!(say(json!({ "input": "Olá" })).await.0, 503);
}

#[tokio::test]
async fn the_voice_routes_need_the_key() {
    let cfg = Config {
        api_key: Some("segredo".into()),
        ..Config::default()
    };
    let (base, _mock, fake, _stop) = start(cfg).await;
    assert_eq!(send_audio(&base, WAV, &[]).await.0, 200);
    let (kind, body) = form(WAV, &[]);
    let http = reqwest::Client::new();
    let r = http
        .post(format!("{base}/v1/audio/transcriptions"))
        .header("content-type", kind)
        .body(body)
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), 401);
    let r = http
        .post(format!("{base}/v1/audio/speech"))
        .json(&json!({ "input": "Olá" }))
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), 401);
    assert_eq!(fake.heard.lock().unwrap().len(), 1);
    assert!(fake.spoken.lock().unwrap().is_empty());
}

#[tokio::test]
async fn keep_alive_is_passed_on_and_slots_are_named() {
    let (base, mock, fake, _stop) = start(Config::default()).await;
    *fake.slot.lock().unwrap() = Some(1);
    // Only a request that names its slot is answered.
    Mock::given(method("POST"))
        .and(path("/v1/chat/completions"))
        .and(body_partial_json(json!({ "id_slot": 1 })))
        .respond_with(ResponseTemplate::new(200).set_body_raw(SSE, "text/event-stream"))
        .mount(&mock)
        .await;
    Mock::given(method("POST"))
        .and(path("/v1/embeddings"))
        .respond_with(
            ResponseTemplate::new(200)
                .set_body_json(json!({ "data": [{ "index": 0, "embedding": [1.0] }] })),
        )
        .mount(&mock)
        .await;
    let http = reqwest::Client::new();
    let post = |path: &str, body: Value| {
        let req = http.post(format!("{base}{path}")).json(&body);
        async move {
            let r = req.send().await.unwrap();
            let status = r.status().as_u16();
            let _ = r.text().await.unwrap();
            status
        }
    };
    let oi = json!([{ "role": "user", "content": "oi" }]);
    for keep in [json!("5m"), json!(-1), json!(null)] {
        let body = json!({ "model": "gemma3-12b", "messages": oi, "keep_alive": keep });
        assert_eq!(post("/api/chat", body).await, 200);
    }
    // Only loads the model.
    let load = json!({ "model": "gemma3-12b", "keep_alive": 90 });
    assert_eq!(post("/api/generate", load).await, 200);
    let embed = json!({ "model": "nomic-embed-text", "input": "oi", "keep_alive": "10s" });
    assert_eq!(post("/api/embed", embed).await, 200);
    // Told after the client got the end of the answer.
    for _ in 0..100 {
        if fake.kept.lock().unwrap().len() >= 3 {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }
    let chat = "gemma3-12b/q4_k_m".to_string();
    let mut kept = fake.kept.lock().unwrap().clone();
    kept.sort();
    assert_eq!(
        kept,
        [
            (chat.clone(), 90),
            (chat, 300),
            ("nomic-embed-text/f16".to_string(), 10)
        ]
    );
    assert!(fake.unloaded.lock().unwrap().is_empty());
}

#[tokio::test]
async fn a_busy_engine_says_when_to_come_back() {
    let (base, _mock, _fake, _stop) = start(Config::default()).await;
    let r = reqwest::Client::new()
        .post(format!("{base}/api/chat"))
        .json(&json!({
            "model": "gemma3-12b",
            "messages": [{ "role": "user", "content": "oi" }],
            "options": { "num_ctx": 4097 }
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), 503);
    assert_eq!(r.headers()["retry-after"], "15");
}
