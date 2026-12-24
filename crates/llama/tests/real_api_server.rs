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

/// BURO's engine with a fixed context window.
struct EngineBackend(Arc<LlamaEngine>, u32);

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
                    embedding: id.contains("embed"),
                    thinking: false,
                    insert: false,
                    architecture: None,
                    modified_at: None,
                    size: m.size,
                    id,
                })
            })
            .collect()
    }
    async fn load(&self, id: &str) -> Result<Upstream, BackendError> {
        let reference = format!("llamacpp:{id}");
        let err = |e: buro_runtime::RuntimeError| BackendError::Unavailable(e.to_string());
        let (api, held) = if id.contains("embed") {
            (
                self.0
                    .ensure_embedding_server(&reference)
                    .await
                    .map_err(err)?,
                self.0.hold(),
            )
        } else {
            self.0
                .ensure_server_held(&reference, None, Some(self.1))
                .await
                .map_err(err)?
        };
        Ok(Upstream {
            endpoint: api.endpoint().to_string(),
            api_key: api.api_key().map(str::to_string),
            model: reference,
            slot: None,
            hold: Some(Arc::new(held)),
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
        Arc::new(EngineBackend(engine.clone(), 4096)),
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

/// What the app's memory plan picks for this PC (`plan_memory`), given in
/// `BURO_BENCH_BIG_BATCH` (fits with room) and `BURO_BENCH_PROJ_CPU`
/// (fits once the vision projector is in RAM).
fn plan_like_the_app(engine: &LlamaEngine, id: &str, reference: &str) {
    let listed = |var: &str| std::env::var(var).is_ok_and(|v| v.split(',').any(|m| m == id));
    let (big, proj) = (
        listed("BURO_BENCH_BIG_BATCH"),
        listed("BURO_BENCH_PROJ_CPU"),
    );
    engine.set_tuning(
        reference,
        buro_llama::Tuning {
            big_batch: big,
            projector_on_cpu: proj,
            whole_on_gpu: big || proj,
            ..Default::default()
        },
    );
}

/// Median of a few runs.
fn median(mut v: Vec<f64>) -> f64 {
    v.sort_by(f64::total_cmp);
    v.get(v.len() / 2).copied().unwrap_or(0.0)
}

/// About `words` words of plain Portuguese text (prompt reading speed).
fn long_text(words: usize) -> String {
    let s = "O relatório trimestral mostra que as vendas da filial norte cresceram enquanto os custos de logística subiram por causa do frete. ";
    s.repeat(words / 22 + 1)
}

/// Same GGUF file in BURO and in Ollama, same prompts, same context, each
/// engine alone on the GPU. Pairs in `BURO_BENCH_MODELS`:
/// `qwen3-4b/q4_k_m=burobench-qwen3-4b,…` (the Ollama models are created
/// from BURO's files with `ollama create … -f` and `FROM <file>.gguf`).
#[tokio::test]
#[ignore = "needs Ollama running with the same models; minutes per model"]
async fn real_bench_vs_ollama() {
    if std::env::var("BURO_LLAMA_IT").ok().as_deref() != Some("1") {
        return;
    }
    let pairs = std::env::var("BURO_BENCH_MODELS").unwrap_or_default();
    let ollama =
        std::env::var("BURO_BENCH_OLLAMA").unwrap_or_else(|_| "http://127.0.0.1:11434".into());
    let runs: usize = std::env::var("BURO_BENCH_RUNS")
        .ok()
        .and_then(|r| r.parse().ok())
        .unwrap_or(3);
    const CTX: u32 = 8192;
    let http = reqwest::Client::new();
    let write = "Escreva um texto de 400 palavras sobre a história do Brasil.";
    let read = format!("{}\n\nResuma o texto acima em uma frase.", long_text(2200));
    let mut table = Vec::new();
    for pair in pairs.split(',').filter(|p| !p.is_empty()) {
        let (id, om) = pair.split_once('=').unwrap();
        let reference = format!("llamacpp:{id}");
        let engine = engine_with(&reference).await;
        plan_like_the_app(&engine, id, &reference);
        let listener = buro_api_server::bind(0).await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let stop = CancellationToken::new();
        tokio::spawn(buro_api_server::serve(
            listener,
            Arc::new(EngineBackend(engine.clone(), CTX)),
            Config::default(),
            stop.clone(),
        ));

        // BURO: load time, then the timings llama-server reports.
        let t0 = Instant::now();
        let ask = |content: &str, max: u32| {
            json!({ "model": id, "temperature": 0, "max_tokens": max, "seed": 1,
                    "messages": [{ "role": "user", "content": format!("{content} /no_think") }],
                    "chat_template_kwargs": { "enable_thinking": false } })
        };
        let _: Value = http
            .post(format!("{base}/v1/chat/completions"))
            .json(&ask("oi", 1))
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        let buro_load = t0.elapsed().as_secs_f64();
        let (mut bg, mut bp) = (Vec::new(), Vec::new());
        for _ in 0..runs {
            let r: Value = http
                .post(format!("{base}/v1/chat/completions"))
                .json(&ask(write, 400))
                .send()
                .await
                .unwrap()
                .json()
                .await
                .unwrap();
            bg.push(r["timings"]["predicted_per_second"].as_f64().unwrap_or(0.0));
            // A new long prompt each time (no cache reuse between runs).
            let r: Value = http
                .post(format!("{base}/v1/chat/completions"))
                .json(&ask(&format!("{} {}", bp.len(), read), 16))
                .send()
                .await
                .unwrap()
                .json()
                .await
                .unwrap();
            bp.push(r["timings"]["prompt_per_second"].as_f64().unwrap_or(0.0));
        }
        stop.cancel();
        let _ = engine.unload_model(&reference).await;
        tokio::time::sleep(std::time::Duration::from_secs(3)).await;

        // Ollama: same requests through its own API and counters.
        let oask = |content: &str, max: i64| {
            json!({ "model": om, "stream": false, "think": false,
                    "options": { "temperature": 0, "num_predict": max, "num_ctx": CTX, "seed": 1 },
                    "messages": [{ "role": "user", "content": format!("{content} /no_think") }] })
        };
        let t0 = Instant::now();
        let first: Value = http
            .post(format!("{ollama}/api/chat"))
            .json(&oask("oi", 1))
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        let ollama_load = t0.elapsed().as_secs_f64();
        if first.get("error").is_some() {
            println!("{id}: Ollama recusou: {first}");
            continue;
        }
        let rate = |v: &Value, n: &str, d: &str| {
            let n = v[n].as_f64().unwrap_or(0.0);
            let d = v[d].as_f64().unwrap_or(0.0) / 1e9;
            if d > 0.0 {
                n / d
            } else {
                0.0
            }
        };
        let (mut og, mut op) = (Vec::new(), Vec::new());
        for _ in 0..runs {
            let r: Value = http
                .post(format!("{ollama}/api/chat"))
                .json(&oask(write, 400))
                .send()
                .await
                .unwrap()
                .json()
                .await
                .unwrap();
            og.push(rate(&r, "eval_count", "eval_duration"));
            let r: Value = http
                .post(format!("{ollama}/api/chat"))
                .json(&oask(&format!("{} {}", op.len(), read), 16))
                .send()
                .await
                .unwrap()
                .json()
                .await
                .unwrap();
            op.push(rate(&r, "prompt_eval_count", "prompt_eval_duration"));
        }
        let _ = http
            .post(format!("{ollama}/api/generate"))
            .json(&json!({ "model": om, "keep_alive": 0 }))
            .send()
            .await;
        tokio::time::sleep(std::time::Duration::from_secs(3)).await;
        let row = format!(
            "{id:<26} geração BURO {:>6.1} tok/s | Ollama {:>6.1} tok/s ({:+.0}%) || leitura BURO {:>7.0} | Ollama {:>7.0} tok/s ({:+.0}%) || carregar BURO {:.1}s | Ollama {:.1}s",
            median(bg.clone()), median(og.clone()), (median(bg.clone()) / median(og.clone()) - 1.0) * 100.0,
            median(bp.clone()), median(op.clone()), (median(bp.clone()) / median(op.clone()) - 1.0) * 100.0,
            buro_load, ollama_load
        );
        println!("{row}");
        table.push(row);
    }
    println!("\n{}", table.join("\n"));
}

/// The GPU is freed only when nothing is generating.
#[tokio::test]
#[ignore = "runs a real model"]
async fn real_idle_unload_waits_for_answers() {
    if std::env::var("BURO_LLAMA_IT").ok().as_deref() != Some("1") {
        return;
    }
    let model = std::env::var("BURO_LLAMA_IT_IDLE_MODEL")
        .unwrap_or_else(|_| "llamacpp:llama3.2-1b/q8_0".into());
    let engine = engine_with(&model).await;
    let listener = buro_api_server::bind(0).await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    tokio::spawn(buro_api_server::serve(
        listener,
        Arc::new(EngineBackend(engine.clone(), 4096)),
        Config::default(),
        CancellationToken::new(),
    ));
    let zero = std::time::Duration::ZERO;
    let id = model.trim_start_matches("llamacpp:").to_string();
    // A long answer going to another app keeps the model.
    let long = tokio::spawn(async move {
        reqwest::Client::new()
            .post(format!("{base}/v1/chat/completions"))
            .json(&json!({ "model": id, "max_tokens": 600, "temperature": 0, "messages": [{ "role": "user", "content": "Conte de 1 a 300 por extenso." }] }))
            .send()
            .await
            .unwrap()
            .json::<Value>()
            .await
            .unwrap()
    });
    tokio::time::sleep(std::time::Duration::from_millis(1500)).await;
    assert_eq!(
        engine.unload_if_idle(zero).await,
        None,
        "unloaded while answering"
    );
    assert!(engine.server_pid().await.is_some());
    let done = long.await.unwrap();
    assert!(
        done["usage"]["completion_tokens"].as_u64().unwrap() > 50,
        "{done}"
    );
    // Recently used: kept for the configured time.
    assert_eq!(
        engine
            .unload_if_idle(std::time::Duration::from_secs(600))
            .await,
        None
    );
    // Idle and quiet: freed.
    assert_eq!(
        engine.unload_if_idle(zero).await.as_deref(),
        Some(model.as_str())
    );
    assert!(engine.server_pid().await.is_none());
    // And it comes back on the next request.
    engine
        .ensure_server(&model, None, Some(4096))
        .await
        .unwrap();
    assert!(engine.server_pid().await.is_some());
    let _ = engine.unload_model(&model).await;
}

fn cosine(a: &Value, b: &Value) -> f64 {
    let (a, b) = (a.as_array().unwrap(), b.as_array().unwrap());
    let dot: f64 = a
        .iter()
        .zip(b)
        .map(|(x, y)| x.as_f64().unwrap() * y.as_f64().unwrap())
        .sum();
    let n = |v: &Vec<Value>| {
        v.iter()
            .map(|x| x.as_f64().unwrap().powi(2))
            .sum::<f64>()
            .sqrt()
    };
    dot / (n(a) * n(b))
}

/// Embeddings from their own server, while the chat model stays loaded.
#[tokio::test]
#[ignore = "downloads the embedding model (274 MB) when missing"]
async fn real_embeddings_next_to_chat() {
    if std::env::var("BURO_LLAMA_IT").ok().as_deref() != Some("1") {
        return;
    }
    let chat = "llamacpp:llama3.2-1b/q8_0";
    let emb = std::env::var("BURO_LLAMA_IT_EMBED")
        .unwrap_or_else(|_| "llamacpp:nomic-embed-text-v2-moe/q8_0".into());
    let emb = emb.as_str();
    let engine = engine_with(chat).await;
    let engine2 = engine_with(emb).await;
    drop(engine2);
    engine.ensure_server(chat, None, Some(4096)).await.unwrap();
    let chat_pid = engine.server_pid().await;
    let listener = buro_api_server::bind(0).await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    tokio::spawn(buro_api_server::serve(
        listener,
        Arc::new(EngineBackend(engine.clone(), 4096)),
        Config::default(),
        CancellationToken::new(),
    ));
    let started = Instant::now();
    let v: Value = reqwest::Client::new()
        .post(format!("{base}/api/embed"))
        .json(&json!({ "model": emb.trim_start_matches("llamacpp:"), "input": ["search_query: gato", "search_query: cachorro", "search_query: carro"] }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let e = v["embeddings"].as_array().unwrap_or_else(|| panic!("{v}"));
    let (gc, gk) = (cosine(&e[0], &e[1]), cosine(&e[0], &e[2]));
    println!(
        "/api/embed: {} vetores de {} números em {:.1}s; gato~cachorro {gc:.3}, gato~carro {gk:.3}",
        e.len(),
        e[0].as_array().unwrap().len(),
        started.elapsed().as_secs_f32()
    );
    assert_eq!(e.len(), 3);
    assert_eq!(e[0].as_array().unwrap().len(), 768);
    assert!(gc > gk, "gato should be closer to cachorro");
    assert_eq!(
        engine.server_pid().await,
        chat_pid,
        "the chat model was not replaced"
    );
    let _ = engine.unload_if_idle(std::time::Duration::ZERO).await;
}

/// Same GGUF files in BURO and in LM Studio (hard links in LM Studio's
/// models folder), same prompts, same context. Pairs in
/// `BURO_BENCH_LMS_MODELS`: `qwen3-4b/q4_k_m=qwen3-4b,…` (LM Studio's model
/// key). `BURO_BENCH_LMS_MTP` lists the keys loaded with its MTP on.
/// Needs `lms server start` (port 1234) and `lms` at `BURO_BENCH_LMS`.
#[tokio::test]
#[ignore = "needs LM Studio with the same models; minutes per model"]
async fn real_bench_vs_lmstudio() {
    if std::env::var("BURO_LLAMA_IT").ok().as_deref() != Some("1") {
        return;
    }
    let pairs = std::env::var("BURO_BENCH_LMS_MODELS").unwrap_or_default();
    let lms = std::env::var("BURO_BENCH_LMS").unwrap_or_else(|_| "lms".into());
    let mtp_keys = std::env::var("BURO_BENCH_LMS_MTP").unwrap_or_default();
    let runs: usize = std::env::var("BURO_BENCH_RUNS")
        .ok()
        .and_then(|r| r.parse().ok())
        .unwrap_or(3);
    const CTX: u32 = 8192;
    let http = reqwest::Client::new();
    let write = "Escreva um texto de 400 palavras sobre a história do Brasil.";
    let read = format!("{}\n\nResuma o texto acima em uma frase.", long_text(2200));
    let mut table = Vec::new();
    for pair in pairs.split(',').filter(|p| !p.is_empty()) {
        let (id, key) = pair.split_once('=').unwrap();
        let reference = format!("llamacpp:{id}");
        let engine = engine_with(&reference).await;
        plan_like_the_app(&engine, id, &reference);
        let listener = buro_api_server::bind(0).await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let stop = CancellationToken::new();
        tokio::spawn(buro_api_server::serve(
            listener,
            Arc::new(EngineBackend(engine.clone(), CTX)),
            Config::default(),
            stop.clone(),
        ));
        let ask = |model: &str, content: &str, max: u32| {
            json!({ "model": model, "temperature": 0, "max_tokens": max, "seed": 1,
                    "messages": [{ "role": "user", "content": format!("{content} /no_think") }] })
        };
        let t0 = Instant::now();
        let _: Value = http
            .post(format!("{base}/v1/chat/completions"))
            .json(&ask(id, "oi", 1))
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        let buro_load = t0.elapsed().as_secs_f64();
        let (mut bg, mut bp) = (Vec::new(), Vec::new());
        for k in 0..runs {
            let r: Value = http
                .post(format!("{base}/v1/chat/completions"))
                .json(&ask(id, write, 400))
                .send()
                .await
                .unwrap()
                .json()
                .await
                .unwrap();
            bg.push(r["timings"]["predicted_per_second"].as_f64().unwrap_or(0.0));
            let r: Value = http
                .post(format!("{base}/v1/chat/completions"))
                .json(&ask(id, &format!("{k} {read}"), 16))
                .send()
                .await
                .unwrap()
                .json()
                .await
                .unwrap();
            bp.push(r["timings"]["prompt_per_second"].as_f64().unwrap_or(0.0));
        }
        stop.cancel();
        let _ = engine.unload_model(&reference).await;
        tokio::time::sleep(std::time::Duration::from_secs(3)).await;

        // LM Studio: load through its CLI, then its REST API with stats.
        let mut load = tokio::process::Command::new(&lms);
        load.args([
            "load",
            key,
            "--context-length",
            &CTX.to_string(),
            "--gpu",
            "max",
            "--identifier",
            "burobench",
            "-y",
        ]);
        if mtp_keys.split(',').any(|m| m == key) {
            load.arg("--speculative-draft-mtp");
        }
        let t0 = Instant::now();
        let out = load.output().await.unwrap();
        let lms_load = t0.elapsed().as_secs_f64();
        if !out.status.success() {
            println!(
                "{key}: LM Studio não carregou: {}",
                String::from_utf8_lossy(&out.stdout)
            );
            continue;
        }
        let url = "http://127.0.0.1:1234/api/v0/chat/completions";
        let _: Value = http
            .post(url)
            .json(&ask("burobench", "oi", 1))
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        let (mut lg, mut lp) = (Vec::new(), Vec::new());
        for k in 0..runs {
            let r: Value = http
                .post(url)
                .json(&ask("burobench", write, 400))
                .send()
                .await
                .unwrap()
                .json()
                .await
                .unwrap();
            lg.push(r["stats"]["tokens_per_second"].as_f64().unwrap_or(0.0));
            let r: Value = http
                .post(url)
                .json(&ask("burobench", &format!("{k} {read}"), 16))
                .send()
                .await
                .unwrap()
                .json()
                .await
                .unwrap();
            let n = r["usage"]["prompt_tokens"].as_f64().unwrap_or(0.0);
            let t = r["stats"]["time_to_first_token"].as_f64().unwrap_or(0.0);
            lp.push(if t > 0.0 { n / t } else { 0.0 });
        }
        let _ = tokio::process::Command::new(&lms)
            .args(["unload", "burobench"])
            .output()
            .await;
        tokio::time::sleep(std::time::Duration::from_secs(3)).await;
        let (g, og, p, op) = (median(bg), median(lg), median(bp), median(lp));
        let row = format!(
            "{id:<26} geração BURO {g:>6.1} | LM Studio {og:>6.1} tok/s ({:+.0}%) || leitura BURO {p:>7.0} | LM Studio {op:>7.0} tok/s ({:+.0}%) || carregar BURO {buro_load:.1}s | LM Studio {lms_load:.1}s",
            (g / og - 1.0) * 100.0,
            (p / op - 1.0) * 100.0
        );
        println!("{row}");
        table.push(row);
    }
    println!("\n{}", table.join("\n"));
}

/// A request for another model waits for the answer in progress instead of
/// cutting it (before, the running server was killed at once).
#[tokio::test]
#[ignore = "runs two real models"]
async fn real_switching_models_waits_for_the_answer() {
    if std::env::var("BURO_LLAMA_IT").ok().as_deref() != Some("1") {
        return;
    }
    let (a, b) = ("llamacpp:llama3.2-1b/q8_0", "llamacpp:qwen3-4b/q4_k_m");
    let engine = engine_with(a).await;
    let _ = engine_with(b).await;
    let listener = buro_api_server::bind(0).await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    tokio::spawn(buro_api_server::serve(
        listener,
        Arc::new(EngineBackend(engine.clone(), 4096)),
        Config::default(),
        CancellationToken::new(),
    ));
    let ask = |model: &str, text: &str, max: u32| {
        let url = format!("{base}/v1/chat/completions");
        let body = json!({ "model": model.trim_start_matches("llamacpp:"), "max_tokens": max, "ignore_eos": max > 100, "temperature": 0,
                           "messages": [{ "role": "user", "content": text }] });
        async move {
            reqwest::Client::new()
                .post(url)
                .json(&body)
                .send()
                .await
                .unwrap()
                .json::<Value>()
                .await
                .unwrap()
        }
    };
    // Load A, then a long answer from A and, meanwhile, a request for B.
    let _ = ask(a, "oi", 1).await;
    let long = tokio::spawn(ask(a, "Conte de 1 a 300 por extenso.", 500));
    tokio::time::sleep(std::time::Duration::from_millis(800)).await;
    let other = ask(b, "Diga só: pronto /no_think", 20).await;
    let long = long.await.unwrap();
    let n = long["usage"]["completion_tokens"].as_u64().unwrap_or(0);
    println!(
        "resposta longa de A: {n} tokens, {:?}; B: {:?}",
        long["choices"][0]["finish_reason"], other["choices"][0]["message"]["content"]
    );
    // Forced to the full length: anything shorter means it was cut.
    assert_eq!(n, 500, "A was cut: {long}");
    assert!(
        other["choices"][0]["message"]["content"].is_string(),
        "{other}"
    );
    let _ = engine.unload_if_idle(std::time::Duration::ZERO).await;
}
