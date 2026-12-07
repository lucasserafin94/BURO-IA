use buro_llama::builds::{Build, BuildArchive};
use buro_llama::release::{Archive, LlamaBackend, Package};
use buro_llama::{LlamaEngine, LlamaPuller};
use buro_model_manager::Puller;
use buro_model_registry::{ModelRegistry, RegistryDocument};
use buro_runtime::{ChatMessage, ChatRequest, ChatRole, RuntimeAdapter, RuntimeError};
use std::io::Write;
use std::sync::{Arc, Mutex, RwLock};
use tokio_util::sync::CancellationToken;
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

fn sha(data: &[u8]) -> String {
    use sha2::Digest;
    buro_model_manager::http::hex(&sha2::Sha256::digest(data))
}

/// Catalog with one chat model whose GGUF (and projector) are `gguf`/`mm`.
fn registry(gguf: &[u8], mm: &[u8]) -> Arc<RwLock<ModelRegistry>> {
    try_registry(gguf, mm).unwrap_or_else(|e| panic!("test catalog: {e}"))
}

fn try_registry(
    gguf: &[u8],
    mm: &[u8],
) -> Result<Arc<RwLock<ModelRegistry>>, buro_model_registry::RegistryError> {
    let json = format!(
        r#"{{"schema":1,"version":1,"updatedAt":"2026-10-31","models":[{{
        "id":"tiny","name":"Tiny","provider":"p","source":"curated","family":"tiny","version":"1",
        "description":"d","capabilities":["CHAT","VISION"],
        "variants":[{{"id":"q4","label":"Q4","quantization":"Q4_K_M","downloadSize":100,"memoryRequired":200,
          "runtimeRefs":{{"ollama":"tiny:1b","huggingFace":{{"repo":"org/tiny-GGUF","file":"tiny.gguf",
            "size":{},"sha256":"{}","mmproj":{{"file":"mmproj.gguf","size":{},"sha256":"{}"}}}}}},"default":true}}],
        "license":{{"id":"mit","name":"MIT","url":null,"commercialUse":true}},
        "parameters":1000,"activeParameters":null,"contextLength":4096,"supportedRuntimes":["ollama","llamaCpp"],
        "hardwareRequirements":{{"minMemory":200,"gpuRecommended":false}},
        "quality":5,"trustLevel":"curated","tags":[],"lastUpdated":"2026-10-31"}}]}}"#,
        gguf.len(),
        sha(gguf),
        mm.len(),
        sha(mm)
    );
    Ok(Arc::new(RwLock::new(ModelRegistry::from_document(
        RegistryDocument::parse(&json)?,
    ))))
}

/// A tiny but valid GGUF header (llama architecture, 2 blocks).
fn tiny_gguf() -> Vec<u8> {
    let mut b = Vec::new();
    b.extend_from_slice(b"GGUF");
    b.extend_from_slice(&3u32.to_le_bytes());
    b.extend_from_slice(&0u64.to_le_bytes());
    let kvs: [(&str, Option<&str>, u32); 5] = [
        ("general.architecture", Some("llama"), 0),
        ("llama.block_count", None, 2),
        ("llama.embedding_length", None, 64),
        ("llama.attention.head_count", None, 4),
        ("llama.attention.head_count_kv", None, 2),
    ];
    b.extend_from_slice(&(kvs.len() as u64).to_le_bytes());
    for (k, s, n) in kvs {
        b.extend_from_slice(&(k.len() as u64).to_le_bytes());
        b.extend_from_slice(k.as_bytes());
        match s {
            Some(s) => {
                b.extend_from_slice(&8u32.to_le_bytes());
                b.extend_from_slice(&(s.len() as u64).to_le_bytes());
                b.extend_from_slice(s.as_bytes());
            }
            None => {
                b.extend_from_slice(&4u32.to_le_bytes());
                b.extend_from_slice(&n.to_le_bytes());
            }
        }
    }
    b
}

#[tokio::test]
async fn installs_lists_measures_and_deletes_a_gguf() {
    let s = MockServer::start().await;
    let gguf = tiny_gguf();
    let mm = b"projector".to_vec();
    Mock::given(method("GET"))
        .and(path("/org/tiny-GGUF/resolve/main/tiny.gguf"))
        .respond_with(ResponseTemplate::new(200).set_body_bytes(gguf.clone()))
        .mount(&s)
        .await;
    Mock::given(method("GET"))
        .and(path("/org/tiny-GGUF/resolve/main/mmproj.gguf"))
        .respond_with(ResponseTemplate::new(200).set_body_bytes(mm.clone()))
        .mount(&s)
        .await;
    let dir = tempfile::tempdir().unwrap();
    let engine = LlamaEngine::new(dir.path().to_path_buf(), registry(&gguf, &mm))
        .with_hosts(s.uri(), s.uri());
    let phases = Mutex::new(Vec::new());
    engine
        .pull_model(
            "llamacpp:tiny/q4",
            &|p| phases.lock().unwrap().push(p.status),
            CancellationToken::new(),
        )
        .await
        .unwrap();
    assert_eq!(
        phases.lock().unwrap().last().map(String::as_str),
        Some("success")
    );

    let models = engine.list_models().await.unwrap();
    assert_eq!(models.len(), 1);
    assert_eq!(models[0].name, "llamacpp:tiny/q4");
    assert_eq!(models[0].size, (gguf.len() + mm.len()) as u64);
    assert_eq!(models[0].quantization.as_deref(), Some("Q4_K_M"));
    assert_eq!(
        engine.layer_count("llamacpp:tiny/q4").await.unwrap(),
        Some(3)
    );
    // 2 bytes × 2 blocks × 2 KV heads × (16 + 16).
    assert_eq!(
        engine.kv_bytes_per_token("llamacpp:tiny/q4").await.unwrap(),
        Some(256)
    );
    let caps = engine.model_capabilities("llamacpp:tiny/q4").await.unwrap();
    assert!(caps.contains(&"vision".to_string()));
    assert!(engine.loaded_models().await.unwrap().is_empty());

    engine.delete_model("llamacpp:tiny/q4").await.unwrap();
    assert!(engine.list_models().await.unwrap().is_empty());
}

#[tokio::test]
async fn tampered_gguf_is_refused() {
    let s = MockServer::start().await;
    Mock::given(method("GET"))
        .respond_with(ResponseTemplate::new(200).set_body_bytes(b"evil!".to_vec()))
        .mount(&s)
        .await;
    let dir = tempfile::tempdir().unwrap();
    let engine = LlamaEngine::new(dir.path().to_path_buf(), registry(b"good!", b"mm"))
        .with_hosts(s.uri(), s.uri());
    let err = engine
        .pull_model("llamacpp:tiny/q4", &|_| {}, CancellationToken::new())
        .await
        .unwrap_err();
    assert!(matches!(err, RuntimeError::Remote(ref m) if m.contains("integridade")));
    assert!(engine.list_models().await.unwrap().is_empty());
}

#[tokio::test]
async fn unknown_or_uninstalled_models_fail_cleanly() {
    let dir = tempfile::tempdir().unwrap();
    let engine = LlamaEngine::new(dir.path().to_path_buf(), registry(b"a", b"b"));
    let err = engine
        .pull_model("llamacpp:nope/q4", &|_| {}, CancellationToken::new())
        .await
        .unwrap_err();
    assert!(matches!(err, RuntimeError::ModelNotFound(_)));
    // No engine installed: chat says so instead of hanging.
    let err = engine
        .chat_stream(
            ChatRequest {
                model: "llamacpp:tiny/q4".into(),
                messages: vec![ChatMessage {
                    role: ChatRole::User,
                    content: "olá".into(),
                }],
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
    assert!(matches!(err, RuntimeError::NotInstalled));
    assert!(!engine.health_check().await);
}

fn zip_with(files: &[(&str, &[u8])]) -> Result<Vec<u8>, zip::result::ZipError> {
    let mut buf = std::io::Cursor::new(Vec::new());
    {
        let mut z = zip::ZipWriter::new(&mut buf);
        for (name, data) in files {
            z.start_file(*name, zip::write::SimpleFileOptions::default())?;
            z.write_all(data)?;
        }
        z.finish()?;
    }
    Ok(buf.into_inner())
}

#[tokio::test]
async fn installs_a_pinned_build_with_its_runtime_libraries() {
    let server_name = if cfg!(windows) {
        "llama-server.exe"
    } else {
        "llama-server"
    };
    let main = zip_with(&[(server_name, b"bin"), ("ggml.dll", b"lib")]).unwrap();
    let cudart = zip_with(&[("cudart64.dll", b"cuda")]).unwrap();
    let s = MockServer::start().await;
    for (name, body) in [("main.zip", &main), ("cudart.zip", &cudart)] {
        Mock::given(method("GET"))
            .and(path(format!("/{}/{name}", buro_llama::LLAMA_CPP_TAG)))
            .respond_with(ResponseTemplate::new(200).set_body_bytes(body.clone()))
            .mount(&s)
            .await;
    }
    let archives: &'static [Archive] = Box::leak(Box::new([
        Archive {
            name: "main.zip",
            size: main.len() as u64,
            sha256: Box::leak(sha(&main).into_boxed_str()),
        },
        Archive {
            name: "cudart.zip",
            size: cudart.len() as u64,
            sha256: Box::leak(sha(&cudart).into_boxed_str()),
        },
    ]));
    let package: &'static Package = Box::leak(Box::new(Package {
        id: "win-cuda13",
        os: "windows",
        arch: "x86_64",
        backend: LlamaBackend::Cuda,
        archives,
    }));
    let dir = tempfile::tempdir().unwrap();
    let engine = Arc::new(
        LlamaEngine::new(dir.path().to_path_buf(), registry(b"a", b"b"))
            .with_hosts(s.uri(), s.uri()),
    );
    let last = Mutex::new((0, 0));
    engine
        .install_runtime(
            package,
            &|d, t| *last.lock().unwrap() = (d, t),
            &CancellationToken::new(),
        )
        .await
        .unwrap();
    let bin = engine.binary().unwrap();
    assert!(bin.with_file_name("cudart64.dll").is_file());
    assert_eq!(engine.installed_package().map(|p| p.id), Some("win-cuda13"));
    let total = (main.len() + cudart.len()) as u64;
    assert_eq!(*last.lock().unwrap(), (total, total));
    assert!(engine.health_check().await);
    let status = engine.detect().await;
    assert!(status.installed && status.managed && !status.running);

    // The download queue entry installs the model after the runtime.
    let puller = LlamaPuller {
        engine: engine.clone(),
        package: None,
    };
    let err = puller
        .pull("llamacpp:tiny/q4", &|_| {}, CancellationToken::new())
        .await
        .unwrap_err();
    // Runtime present; the model download is attempted (and 404s here).
    assert!(matches!(err, RuntimeError::ModelNotFound(_)));
}

/// Real end to end: installs the llama-server build for this machine and a
/// small model, chats with streaming, then unloads.
///
/// `BURO_LLAMA_IT=1 cargo test -p buro-llama --test engine -- --ignored --nocapture`
/// (downloads ~1.3 GB of model plus the engine; `BURO_LLAMA_IT_DIR` keeps
/// them between runs).
#[tokio::test]
#[ignore = "downloads llama.cpp and a 1.3 GB model"]
async fn real_install_chat_unload() {
    if std::env::var("BURO_LLAMA_IT").ok().as_deref() != Some("1") {
        return;
    }
    let root = std::env::var_os("BURO_LLAMA_IT_DIR")
        .map(std::path::PathBuf::from)
        .unwrap_or_else(|| std::env::temp_dir().join("buro-llama-it"));
    let reg = Arc::new(RwLock::new(ModelRegistry::from_document(
        RegistryDocument::parse(buro_model_registry::BUNDLED_REGISTRY).unwrap(),
    )));
    let hw = tokio::task::spawn_blocking(|| buro_hardware::HardwareProfiler::new().detect())
        .await
        .unwrap();
    let package = buro_llama::package_for(Some(&hw)).expect("no build for this platform");
    println!("package: {} ({})", package.id, package.backend.label());
    let engine = Arc::new(LlamaEngine::new(root, reg));
    engine.set_gpu_hint(hw.best_gpu().map(|g| g.model.clone()));
    let reference =
        std::env::var("BURO_LLAMA_IT_MODEL").unwrap_or_else(|_| "llamacpp:llama3.2-1b/q8_0".into());
    let started = std::time::Instant::now();
    LlamaPuller {
        engine: engine.clone(),
        package: Some(package),
    }
    .pull(&reference, &|_| {}, CancellationToken::new())
    .await
    .unwrap();
    println!("installed in {:.1}s", started.elapsed().as_secs_f32());
    assert!(engine
        .list_models()
        .await
        .unwrap()
        .iter()
        .any(|m| m.name == reference));

    let deltas = Mutex::new(Vec::<String>::new());
    let started = std::time::Instant::now();
    let out = engine
        .chat_stream(
            ChatRequest {
                model: reference.clone(),
                messages: vec![ChatMessage {
                    role: ChatRole::User,
                    content: "Olá! Responda em uma frase curta, em português.".into(),
                }],
                temperature: Some(0.2),
                num_ctx: Some(4096),
                think: Some(false),
                images: Vec::new(),
                num_gpu: None,
                effort: None,
                sampling: Default::default(),
            },
            &|t| deltas.lock().unwrap().push(t.to_string()),
            CancellationToken::new(),
        )
        .await
        .unwrap();
    println!(
        "answer in {:.1}s ({} deltas): {}",
        started.elapsed().as_secs_f32(),
        deltas.lock().unwrap().len(),
        out.content
    );
    assert!(!out.content.trim().is_empty());
    assert!(deltas.lock().unwrap().len() > 1, "answer was not streamed");
    assert!(out.completion_tokens.unwrap_or(0) > 0);
    let loaded = engine.loaded_models().await.unwrap();
    assert_eq!(loaded.len(), 1);
    println!("loaded: {:?}", loaded[0]);

    // Crash recovery: kill the server behind the engine's back; the next
    // message starts it again.
    let pid = engine.server_pid().await.expect("server pid");
    let killed = if cfg!(windows) {
        std::process::Command::new("taskkill")
            .args(["/F", "/PID", &pid.to_string()])
            .output()
    } else {
        std::process::Command::new("kill")
            .args(["-9", &pid.to_string()])
            .output()
    };
    assert!(killed.unwrap().status.success());
    tokio::time::sleep(std::time::Duration::from_millis(500)).await;
    assert!(!engine.detect().await.running);
    let again = engine
        .chat_stream(
            ChatRequest {
                model: reference.clone(),
                messages: vec![ChatMessage {
                    role: ChatRole::User,
                    content: "Diga só: ok".into(),
                }],
                temperature: Some(0.0),
                num_ctx: None,
                think: Some(false),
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
    assert!(!again.content.trim().is_empty());
    assert_ne!(engine.server_pid().await, Some(pid));

    engine.unload_model(&reference).await.unwrap();
    assert!(engine.loaded_models().await.unwrap().is_empty());
    assert!(!engine.detect().await.running);
}

/// "Atualizar o motor": the latest release from the GitHub API, its files
/// checked by the sha256 GitHub publishes, a build that does not start is
/// refused, the old one is kept for "Voltar para a anterior".
#[tokio::test]
async fn a_newer_engine_release_is_verified_switched_to_and_rolled_back() {
    let server_name = if cfg!(windows) {
        "llama-server.exe"
    } else {
        "llama-server"
    };
    let s = MockServer::start().await;
    let old = zip_with(&[(server_name, b"old")]).unwrap();
    let new = zip_with(&[(server_name, b"new")]).unwrap();
    let pinned_name = "llama-b12007-bin-win-vulkan-x64.zip";
    let new_name = "llama-b99999-bin-win-vulkan-x64.zip";
    for (tag, name, body) in [("b12007", pinned_name, &old), ("b99999", new_name, &new)] {
        Mock::given(method("GET"))
            .and(path(format!("/{tag}/{name}")))
            .respond_with(ResponseTemplate::new(200).set_body_bytes(body.clone()))
            .mount(&s)
            .await;
    }
    Mock::given(method("GET"))
        .and(path("/releases/latest"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "tag_name": "b99999",
            "assets": [{ "name": new_name, "size": new.len(), "digest": format!("sha256:{}", sha(&new)) }]
        })))
        .mount(&s)
        .await;
    let dir = tempfile::tempdir().unwrap();
    let make = |smoke: bool| {
        let e = LlamaEngine::new(dir.path().to_path_buf(), registry(b"a", b"b"))
            .with_hosts(s.uri(), s.uri())
            .with_release_api(format!("{}/releases/latest", s.uri()));
        if smoke {
            e
        } else {
            e.without_smoke_test()
        }
    };
    let vulkan: &'static Package = buro_llama::release::package_by_id("win-vulkan").unwrap();
    // The pinned build, as a first install leaves it.
    let pinned = Build {
        tag: "b12007".into(),
        package: vulkan,
        archives: vec![BuildArchive {
            name: pinned_name.into(),
            size: old.len() as u64,
            sha256: sha(&old),
        }],
    };
    let engine = make(false);
    engine
        .install_build(&pinned, &|_, _| {}, &CancellationToken::new())
        .await
        .unwrap();
    assert_eq!(engine.official_tag(), "b12007");

    let newer = engine.newest_build(vulkan).await.unwrap();
    assert_eq!(newer.tag, "b99999");

    // A build that does not run is refused and nothing changes.
    let checked = make(true);
    assert!(checked
        .install_build(&newer, &|_, _| {}, &CancellationToken::new())
        .await
        .unwrap_err()
        .to_string()
        .contains("nada mudou"));
    assert_eq!(checked.official_tag(), "b12007");

    engine
        .install_build(&newer, &|_, _| {}, &CancellationToken::new())
        .await
        .unwrap();
    assert_eq!(engine.official_tag(), "b99999");
    assert_eq!(std::fs::read(engine.binary().unwrap()).unwrap(), b"new");
    assert!(engine.detect().await.version.unwrap().starts_with("b99999"));
    assert_eq!(engine.installed_package().map(|p| p.id), Some("win-vulkan"));

    // A file that does not match its digest is refused.
    let mut tampered = newer.clone();
    tampered.archives[0].sha256 = "0".repeat(64);
    assert!(engine
        .install_build(&tampered, &|_, _| {}, &CancellationToken::new())
        .await
        .is_err());
    assert_eq!(engine.official_tag(), "b99999");

    let back = engine.rollback_engine().await.unwrap();
    assert_eq!(back.tag, "b12007");
    assert_eq!(std::fs::read(engine.binary().unwrap()).unwrap(), b"old");
    assert_eq!(
        back.previous.as_ref().map(|p| p.tag.as_str()),
        Some("b99999")
    );
}

/// The real GitHub: the newest llama.cpp release has every pinned variant,
/// each file with its sha256. `cargo test -p buro-llama --test engine --
/// --ignored newest_real_release`.
#[tokio::test]
#[ignore = "talks to the GitHub API"]
async fn newest_real_release_has_every_variant_with_digests() {
    let dir = tempfile::tempdir().unwrap();
    let engine = LlamaEngine::new(dir.path().to_path_buf(), registry(b"a", b"b"));
    for p in buro_llama::release::PACKAGES {
        let b = engine.newest_build(p).await.unwrap();
        println!(
            "{} {}: {:?}",
            b.tag,
            p.id,
            b.archives.iter().map(|a| &a.name).collect::<Vec<_>>()
        );
    }
}

/// "Pasta dos modelos": new models go to the chosen folder, the old ones keep
/// working, and a file of another program is used in place and never deleted.
#[tokio::test]
async fn a_chosen_folder_and_models_of_other_programs() {
    let data = tempfile::tempdir().unwrap();
    let chosen = tempfile::tempdir().unwrap();
    let engine = LlamaEngine::new(data.path().to_path_buf(), registry(b"a", b"b"));
    let old = data.path().join("antigo.gguf");
    std::fs::write(&old, b"GGUF antigo").unwrap();
    engine.adopt_local("llamacpp:antigo/gguf", &old).unwrap();

    engine.set_models_dir(Some(chosen.path().to_path_buf()));
    engine.adopt_local("llamacpp:novo/gguf", &old).unwrap();
    assert!(chosen.path().join("novo/gguf/antigo.gguf").is_file());

    let theirs = chosen.path().join("unsloth").join("Modelo-GGUF");
    std::fs::create_dir_all(&theirs).unwrap();
    let file = theirs.join("Modelo-Q4_K_M.gguf");
    std::fs::write(&file, b"GGUF do outro programa").unwrap();
    engine
        .link_model("llamacpp:pasta-modelo/gguf", &file, None, 22)
        .unwrap();

    let names: Vec<String> = engine
        .list_models()
        .await
        .unwrap()
        .into_iter()
        .map(|m| m.name)
        .collect();
    assert_eq!(
        names,
        [
            "llamacpp:antigo/gguf",
            "llamacpp:novo/gguf",
            "llamacpp:pasta-modelo/gguf"
        ]
    );
    assert_eq!(
        engine.model_file("llamacpp:pasta-modelo/gguf"),
        Some(file.clone())
    );
    // Nothing of BURO is written next to the other program's files.
    assert_eq!(std::fs::read_dir(&theirs).unwrap().count(), 1);

    assert!(engine
        .delete_model("llamacpp:pasta-modelo/gguf")
        .await
        .is_err());
    engine.unlink_model("llamacpp:pasta-modelo/gguf").unwrap();
    assert!(!engine.model_installed("llamacpp:pasta-modelo/gguf"));
    assert!(file.is_file());
    // A model BURO installed is never "unlinked".
    engine.unlink_model("llamacpp:antigo/gguf").unwrap();
    assert!(engine.model_installed("llamacpp:antigo/gguf"));
}

/// GitHub's hourly limit: one question serves the check and the install, an
/// old answer is better than none, and without one the person knows when to
/// try again.
#[tokio::test]
async fn githubs_hourly_limit_is_respected_and_explained() {
    let s = MockServer::start().await;
    let reset = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs()
        + 29 * 60;
    Mock::given(method("GET"))
        .and(path("/releases"))
        .respond_with(
            ResponseTemplate::new(200).set_body_json(serde_json::json!([{
                "tag_name": "b99999",
                "assets": [{ "name": "llama-b99999-bin-win-vulkan-x64.zip", "size": 5,
                             "digest": format!("sha256:{}", "a".repeat(64)) }]
            }])),
        )
        .up_to_n_times(1)
        .mount(&s)
        .await;
    Mock::given(method("GET"))
        .and(path("/releases"))
        .respond_with(
            ResponseTemplate::new(403).insert_header("x-ratelimit-reset", reset.to_string()),
        )
        .mount(&s)
        .await;
    let vulkan = buro_llama::release::package_by_id("win-vulkan").unwrap();
    let dir = tempfile::tempdir().unwrap();
    let make = |d: &std::path::Path| {
        LlamaEngine::new(d.to_path_buf(), registry(b"a", b"b"))
            .with_release_api(format!("{}/releases", s.uri()))
    };
    let engine = make(dir.path());
    assert_eq!(engine.newest_build(vulkan).await.unwrap().tag, "b99999");
    assert_eq!(engine.newest_build(vulkan).await.unwrap().tag, "b99999");
    assert_eq!(s.received_requests().await.unwrap().len(), 1);

    // An hour later, over the limit: the kept answer still serves.
    let file = dir.path().join("runtime").join("latest-releases.json");
    let mut kept: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&file).unwrap()).unwrap();
    kept["fetched_at"] = serde_json::json!(1);
    std::fs::write(&file, kept.to_string()).unwrap();
    assert_eq!(engine.newest_build(vulkan).await.unwrap().tag, "b99999");

    let fresh = tempfile::tempdir().unwrap();
    let e = make(fresh.path()).newest_build(vulkan).await.unwrap_err();
    assert!(e.to_string().contains("em 29 min"), "{e}");
}

/// The whole update for real: downloads the newest engine into `BURO_ROOT`,
/// checks it, and answers with the GGUF in `BURO_GGUF`.
#[tokio::test]
#[ignore = "downloads hundreds of MB and loads a model"]
async fn real_engine_update_answers_with_a_model() {
    let root = std::path::PathBuf::from(std::env::var("BURO_ROOT").unwrap());
    let gguf = std::path::PathBuf::from(std::env::var("BURO_GGUF").unwrap());
    let id = std::env::var("BURO_VARIANT").unwrap_or_else(|_| "win-cuda13".into());
    let engine = LlamaEngine::new(root, registry(b"a", b"b"));
    let package = buro_llama::release::package_by_id(&id).unwrap();
    let build = engine.newest_build(package).await.unwrap();
    println!("{} {} bytes", build.dir_name(), build.download_size());
    if engine.official_tag() != build.tag {
        engine
            .install_build(&build, &|_, _| {}, &CancellationToken::new())
            .await
            .unwrap();
    }
    assert_eq!(engine.official_tag(), build.tag);
    let size = std::fs::metadata(&gguf).unwrap().len();
    let model = "llamacpp:real/gguf";
    engine.link_model(model, &gguf, None, size).unwrap();
    let out = engine
        .chat_stream(
            ChatRequest {
                model: model.into(),
                messages: vec![ChatMessage {
                    role: ChatRole::User,
                    content: "Responda só com uma palavra: qual a capital do Brasil?".into(),
                }],
                temperature: Some(0.2),
                num_ctx: Some(4096),
                think: Some(false),
                images: Vec::new(),
                num_gpu: None,
                effort: None,
                sampling: Default::default(),
            },
            &|_| {},
            CancellationToken::new(),
        )
        .await;
    engine.shutdown().await;
    let out = out.unwrap();
    println!("resposta: {}", out.content.trim());
    assert!(out.content.contains("Bras"), "{}", out.content);
}
