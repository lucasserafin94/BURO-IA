//! BURO's local API with a real model, used by real clients (including the
//! `ollama` command line program, when it is installed).
//!
//! `BURO_LLAMA_IT=1 BURO_LLAMA_IT_DIR=<dir with models> cargo test -p buro-llama --test real_api_server -- --ignored --nocapture`
//! `BURO_LLAMA_IT_API_MODEL` picks the model (default Qwen3 4B).
#![allow(clippy::unwrap_used, clippy::expect_used)]

use async_trait::async_trait;
use buro_api_server::{Backend, BackendError, Config, ModelInfo, Upstream};
use buro_llama::{LlamaEngine, LlamaPuller};
use buro_model_manager::Puller;
use buro_model_registry::{ModelRegistry, RegistryDocument};
use buro_runtime::RuntimeAdapter;
use serde_json::{json, Value};
use std::sync::{Arc, RwLock};
use std::time::Instant;
use tokio_util::sync::CancellationToken;

struct EngineBackend(Arc<LlamaEngine>);

#[async_trait]
impl Backend for EngineBackend {
    async fn models(&self) -> Vec<ModelInfo> {
        self.0
            .list_models()
            .await
            .unwrap_or_default()
            .into_iter()
            .filter_map(|m| {
                let id = m.name.strip_prefix("llamacpp:")?.to_string();
                Some(ModelInfo {
                    family: m.family.unwrap_or_default(),
                    quantization: m.quantization.unwrap_or_default(),
                    parameter_size: String::new(),
                    context_length: 4096,
                    vision: false,
                    tools: true,
                    modified_at: None,
                    size: m.size,
                    id,
                })
            })
            .collect()
    }
    async fn load(&self, id: &str) -> Result<Upstream, BackendError> {
        let reference = format!("llamacpp:{id}");
        let api = self
            .0
            .ensure_server(&reference, None, Some(4096))
            .await
            .map_err(|e| BackendError::Unavailable(e.to_string()))?;
        Ok(Upstream {
            endpoint: api.endpoint().to_string(),
            api_key: api.api_key().map(str::to_string),
            model: reference,
        })
    }
}

async fn engine_with(model: &str) -> Arc<LlamaEngine> {
    let root = std::env::var_os("BURO_LLAMA_IT_DIR")
        .map(std::path::PathBuf::from)
        .unwrap_or_else(|| std::env::temp_dir().join("buro-llama-it"));
    let reg = Arc::new(RwLock::new(ModelRegistry::from_document(
        RegistryDocument::parse(buro_model_registry::BUNDLED_REGISTRY).unwrap(),
    )));
    let hw = tokio::task::spawn_blocking(|| buro_hardware::HardwareProfiler::new().detect())
        .await
        .unwrap();
    let engine = Arc::new(LlamaEngine::new(root, reg));
    engine.set_gpu_hint(hw.best_gpu().map(|g| g.model.clone()));
    if !engine.model_installed(model) || !engine.runtime_installed() {
        LlamaPuller {
            engine: engine.clone(),
            package: buro_llama::package_for(Some(&hw)),
        }
        .pull(model, &|_| {}, CancellationToken::new())
        .await
        .unwrap();
    }
    engine
}

#[tokio::test]
#[ignore = "runs a real model (downloads llama.cpp and Qwen3 4B when missing)"]
async fn real_clients_use_buro_models() {
    if std::env::var("BURO_LLAMA_IT").ok().as_deref() != Some("1") {
        return;
    }
    let model = std::env::var("BURO_LLAMA_IT_API_MODEL")
        .unwrap_or_else(|_| "llamacpp:qwen3-4b/q4_k_m".into());
    let id = model.trim_start_matches("llamacpp:").to_string();
    let engine = engine_with(&model).await;
    let listener = buro_api_server::bind(0).await.unwrap();
    let addr = listener.local_addr().unwrap();
    let base = format!("http://{addr}");
    tokio::spawn(buro_api_server::serve(
        listener,
        Arc::new(EngineBackend(engine.clone())),
        Config::default(),
        CancellationToken::new(),
    ));
    let http = reqwest::Client::new();

    // Ollama style, streamed, the way Continue and Open WebUI ask.
    let started = Instant::now();
    let text = http
        .post(format!("{base}/api/chat"))
        .json(&json!({
            "model": id.replacen('/', ":", 1),
            "messages": [{ "role": "user", "content": "Quanto é 17 vezes 23? Responda só com o número. /no_think" }],
            "options": { "temperature": 0 }
        }))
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
        .filter_map(|l| l.pointer("/message/content").and_then(Value::as_str))
        .collect();
    let last = lines.last().unwrap();
    let tokens = last["eval_count"].as_u64().unwrap_or(0);
    println!(
        "/api/chat: {said:?} in {:.1}s (load included), {} lines, {tokens} tokens",
        started.elapsed().as_secs_f32(),
        lines.len()
    );
    assert!(said.contains("391"), "{said}");
    assert_eq!(last["done"], true);
    assert!(tokens > 0);

    // OpenAI style, whole answer, speed with the model already loaded.
    let started = Instant::now();
    let r: Value = http
        .post(format!("{base}/v1/chat/completions"))
        .json(&json!({
            "model": id,
            "max_tokens": 200,
            "messages": [{ "role": "user", "content": "Escreva um parágrafo curto sobre o mar. /no_think" }]
        }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let secs = started.elapsed().as_secs_f32();
    let n = r["usage"]["completion_tokens"].as_u64().unwrap_or(0);
    println!(
        "/v1/chat/completions: {n} tokens in {secs:.2}s ({:.0} tok/s with prompt)",
        n as f32 / secs
    );
    assert!(n > 20, "{r}");

    // The real Ollama client against BURO.
    let ollama = std::env::var("BURO_OLLAMA_BIN").unwrap_or_else(|_| "ollama".into());
    let host = addr.to_string();
    match tokio::process::Command::new(&ollama)
        .arg("list")
        .env("OLLAMA_HOST", &host)
        .output()
        .await
    {
        Ok(o) => {
            let out = String::from_utf8_lossy(&o.stdout);
            println!("ollama list →\n{out}{}", String::from_utf8_lossy(&o.stderr));
            assert!(out.contains(&id.replacen('/', ":", 1)), "{out}");
            let run = tokio::process::Command::new(&ollama)
                .args([
                    "run",
                    &id.replacen('/', ":", 1),
                    "Diga só a palavra: pronto /no_think",
                ])
                .env("OLLAMA_HOST", &host)
                .output()
                .await
                .unwrap();
            let said = String::from_utf8_lossy(&run.stdout);
            println!(
                "ollama run → {said:?} {}",
                String::from_utf8_lossy(&run.stderr).trim()
            );
            assert!(run.status.success());
            assert!(said.to_lowercase().contains("pronto"), "{said}");
        }
        Err(e) => println!("ollama not installed ({e}); skipped the real client"),
    }
    let _ = engine.unload_model(&model).await;
}
