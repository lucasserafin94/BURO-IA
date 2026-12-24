#![allow(clippy::unwrap_used)]
//! The `buro` command against the real API router, over a fake engine.

use async_trait::async_trait;
use buro_api_server::{Backend, BackendError, Config, LoadedModel, ModelInfo, PullStep, Upstream};
use buro_cli::{run, Env, Io};
use serde_json::{json, Value};
use std::sync::{Arc, Mutex};
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;
use wiremock::matchers::{body_partial_json, method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

const CHAT: &str = "gemma3-12b/q4_k_m";
const EMBED: &str = "nomic-embed-text/f16";

#[derive(Default)]
struct Fake {
    upstream: String,
    /// Models in memory.
    loaded: Mutex<Vec<String>>,
    /// A model that is answering does not leave the memory.
    busy: bool,
    deleted: Mutex<Vec<String>>,
}

fn model(id: &str, embedding: bool) -> ModelInfo {
    ModelInfo {
        id: id.into(),
        size: 7_300_000_000,
        family: "gemma3".into(),
        quantization: "Q4_K_M".into(),
        parameter_size: "12B".into(),
        context_length: 8192,
        vision: false,
        tools: true,
        embedding,
        thinking: false,
        insert: false,
        architecture: None,
        modified_at: Some("2026-12-20T10:00:00Z".into()),
    }
}

#[async_trait]
impl Backend for Fake {
    async fn models(&self) -> Vec<ModelInfo> {
        vec![model(CHAT, false), model(EMBED, true)]
    }
    async fn load(&self, id: &str) -> Result<Upstream, BackendError> {
        let mut loaded = self.loaded.lock().unwrap();
        if !loaded.iter().any(|l| l == id) {
            loaded.push(id.into());
        }
        Ok(Upstream {
            endpoint: self.upstream.clone(),
            api_key: None,
            model: id.into(),
            slot: None,
            hold: None,
        })
    }
    async fn unload(&self, id: &str) -> Result<(), BackendError> {
        if !self.busy {
            self.loaded.lock().unwrap().retain(|l| l != id);
        }
        Ok(())
    }
    async fn loaded(&self) -> Vec<LoadedModel> {
        let loaded = self.loaded.lock().unwrap();
        loaded
            .iter()
            .map(|id| LoadedModel {
                id: id.clone(),
                context_length: Some(4096),
                size_vram: None,
                expires_at: None,
            })
            .collect()
    }
    async fn installable(&self) -> Vec<String> {
        vec!["qwen3-8b/q4_k_m".into(), "cai/q4".into()]
    }
    async fn pull(
        &self,
        id: &str,
        on_step: &(dyn Fn(PullStep) + Send + Sync),
    ) -> Result<(), BackendError> {
        on_step(PullStep::Preparing);
        on_step(PullStep::Downloading {
            total: 1000,
            completed: 500,
        });
        if id == "cai/q4" {
            return Err(BackendError::Unavailable("o download parou".into()));
        }
        Ok(())
    }
    async fn delete(&self, id: &str) -> Result<(), BackendError> {
        if id == EMBED {
            return Err(BackendError::Refused("a pessoa recusou".into()));
        }
        self.deleted.lock().unwrap().push(id.into());
        Ok(())
    }
}

/// An open BURO, and the terminal in front of it.
struct Buro {
    address: String,
    fake: Arc<Fake>,
    engine: MockServer,
    _stop: tokio_util::sync::DropGuard,
}

async fn open(cfg: Config, busy: bool) -> Buro {
    let engine = MockServer::start().await;
    let fake = Arc::new(Fake {
        upstream: engine.uri(),
        busy,
        ..Fake::default()
    });
    let listener = buro_api_server::bind(0).await.unwrap();
    let address = format!("http://{}", listener.local_addr().unwrap());
    let stop = CancellationToken::new();
    tokio::spawn(buro_api_server::serve(
        listener,
        fake.clone(),
        cfg,
        stop.clone(),
    ));
    Buro {
        address,
        fake,
        engine,
        _stop: stop.drop_guard(),
    }
}

/// What a command wrote and its exit code.
struct Done {
    code: i32,
    out: String,
    err: String,
}

impl Done {
    fn json(&self) -> Value {
        serde_json::from_str(&self.out).unwrap()
    }
}

/// A finished standard input with these lines.
fn typed(lines: &[&str]) -> mpsc::UnboundedReceiver<String> {
    let (tx, rx) = mpsc::unbounded_channel();
    for l in lines {
        tx.send(l.to_string()).unwrap();
    }
    rx
}

async fn command(
    env: &[(&str, &str)],
    line: &[&str],
    is_person: bool,
    input: &[&str],
    interrupts: mpsc::UnboundedReceiver<()>,
) -> Done {
    // Without it the test would read the note of the BURO installed here.
    let nowhere = tempfile::tempdir().unwrap();
    let mut vars = Env::default();
    let folder = nowhere.path().to_string_lossy().into_owned();
    vars.0.insert("BURO_DATA_DIR".into(), folder);
    for (k, v) in env {
        vars.0.insert(k.to_string(), v.to_string());
    }
    let args: Vec<String> = line.iter().map(|s| s.to_string()).collect();
    let input = typed(input);
    let (mut out, mut err) = (Vec::new(), Vec::new());
    let io = Io {
        out: &mut out,
        err: &mut err,
        lines: Box::new(move || input),
        interrupts: Box::new(move || interrupts),
        typed: is_person,
        screen: false,
    };
    let code = run(&args, &vars, io).await;
    Done {
        code,
        out: String::from_utf8(out).unwrap(),
        err: String::from_utf8(err).unwrap(),
    }
}

fn no_interrupts() -> mpsc::UnboundedReceiver<()> {
    mpsc::unbounded_channel().1
}

impl Buro {
    async fn run(&self, line: &[&str]) -> Done {
        self.piped(line, &[]).await
    }
    async fn piped(&self, line: &[&str], input: &[&str]) -> Done {
        let env = [("OLLAMA_HOST", self.address.as_str())];
        command(&env, line, false, input, no_interrupts()).await
    }
    async fn typed(&self, line: &[&str], input: &[&str]) -> Done {
        let env = [("OLLAMA_HOST", self.address.as_str())];
        command(&env, line, true, input, no_interrupts()).await
    }
    /// The engine answers `text` to a request that has `body`.
    async fn answers(&self, body: Value, text: &str) {
        let delta =
            json!({ "choices": [{ "delta": { "content": text }, "finish_reason": "stop" }] });
        Mock::given(method("POST"))
            .and(path("/v1/chat/completions"))
            .and(body_partial_json(body))
            .respond_with(ResponseTemplate::new(200).set_body_raw(
                format!("data: {delta}\n\ndata: [DONE]\n\n"),
                "text/event-stream",
            ))
            .mount(&self.engine)
            .await;
    }
}

fn managed() -> Config {
    Config {
        manage: true,
        ..Config::default()
    }
}

#[tokio::test]
async fn lists_what_is_installed_and_loaded() {
    let buro = open(Config::default(), false).await;
    let d = buro.run(&["list"]).await;
    assert_eq!((d.code, d.err.as_str()), (0, ""));
    assert!(d.out.starts_with("NOME"), "{}", d.out);
    assert!(d.out.contains("gemma3-12b:q4_k_m"));
    assert!(d.out.contains("7,3 GB") && d.out.contains("20/12/2026"));
    let v = buro.run(&["list", "--json"]).await.json();
    assert_eq!(v["models"].as_array().unwrap().len(), 2);

    assert_eq!(buro.run(&["ps"]).await.out, "Nenhum modelo na memória.\n");
    buro.fake.load(CHAT).await.unwrap();
    let d = buro.run(&["ps"]).await;
    assert!(d.out.contains("4096") && d.out.contains("placa de vídeo"));
    let v = buro.run(&["status", "--json"]).await.json();
    assert_eq!(
        v,
        json!({ "running": true, "address": buro.address, "installed": 2,
            "loaded": ["gemma3-12b:q4_k_m"] })
    );

    let d = buro.run(&["show", "gemma3-12b"]).await;
    assert!(d.out.contains("até 8192 tokens"), "{}", d.out);
    assert!(d.out.contains("conversa, ferramentas"));
    let d = buro.run(&["show", "llama3"]).await;
    assert_eq!((d.code, d.out.as_str()), (1, ""));
    assert!(d.err.contains("llama3"));
}

#[tokio::test]
async fn says_what_to_do_when_buro_is_closed_or_is_another_program() {
    // A port nobody listens on any more.
    let free = buro_api_server::bind(0).await.unwrap();
    let address = free.local_addr().unwrap().to_string();
    drop(free);
    for line in [&["list"][..], &["run", "m", "oi"], &["pull", "m"]] {
        let env = [("OLLAMA_HOST", address.as_str())];
        let d = command(&env, line, false, &[], no_interrupts()).await;
        assert_eq!(d.code, 3, "{line:?}");
        assert!(d.err.contains("Abra o BURO") && d.err.contains(&address));
        assert!(d.err.contains("Servidor local"));
        assert_eq!(d.out, "");
    }
    let line = ["status", "--json", "--host", address.as_str()];
    let d = command(&[], &line, false, &[], no_interrupts()).await;
    assert_eq!((d.code, &d.json()["running"]), (3, &json!(false)));

    // Ollama on the same port: not confused with BURO, and the key stays.
    let ollama = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/"))
        .respond_with(ResponseTemplate::new(200).set_body_string("Ollama is running"))
        .mount(&ollama)
        .await;
    let uri = ollama.uri();
    let env = [("BURO_HOST", uri.as_str()), ("BURO_API_KEY", "segredo")];
    let d = command(&env, &["list"], false, &[], no_interrupts()).await;
    assert_eq!(d.code, 3);
    assert!(d.err.contains("não é o BURO"));
    let asked = ollama.received_requests().await.unwrap();
    assert_eq!(asked.len(), 1);
    assert!(!asked[0].headers.contains_key("authorization"));
}

#[tokio::test]
async fn the_key_comes_from_the_environment_or_the_option() {
    let cfg = Config {
        api_key: Some("segredo".into()),
        ..Config::default()
    };
    let buro = open(cfg, false).await;
    let d = buro.run(&["list"]).await;
    assert_eq!(d.code, 1);
    assert!(d.err.contains("BURO_API_KEY"), "{}", d.err);
    assert_eq!(buro.run(&["list", "--key", "segredo"]).await.code, 0);
    let env = [
        ("OLLAMA_HOST", buro.address.as_str()),
        ("BURO_API_KEY", "segredo"),
    ];
    let d = command(&env, &["list"], false, &[], no_interrupts()).await;
    assert_eq!(d.code, 0);
}

#[tokio::test]
async fn answers_one_question_with_the_piped_text() {
    let buro = open(Config::default(), false).await;
    let content = "linha 1\nlinha 2\n\nresuma isto";
    buro.answers(
        json!({ "messages": [{ "role": "user", "content": content }] }),
        "duas \u{1b}[31mlinhas",
    )
    .await;
    let line = ["run", "gemma3-12b", "resuma", "isto"];
    let d = buro.piped(&line, &["linha 1", "linha 2"]).await;
    assert_eq!((d.code, d.out.as_str()), (0, "duas [31mlinhas\n"));

    let d = buro
        .piped(&["run", "gemma3-12b", "--json"], &[content])
        .await;
    let last: Value = serde_json::from_str(d.out.lines().last().unwrap()).unwrap();
    assert_eq!((d.code, &last["done"]), (0, &json!(true)));

    let d = buro.run(&["run", "gemma3-12b"]).await;
    assert_eq!(d.code, 2, "nothing to ask: {}", d.err);
    let d = buro.run(&["run", "llama3", "oi"]).await;
    assert_eq!(d.code, 1);
    assert!(d.err.contains("não está instalado"));
}

#[tokio::test]
async fn an_answer_cut_on_the_way_is_an_error() {
    let buro = open(Config::default(), false).await;
    Mock::given(method("POST"))
        .respond_with(ResponseTemplate::new(200).set_body_raw(
            "data: {\"choices\":[{\"delta\":{\"content\":\"meia\"}}]}\n\n",
            "text/event-stream",
        ))
        .mount(&buro.engine)
        .await;
    let d = buro.run(&["run", "gemma3-12b", "oi"]).await;
    assert_eq!((d.code, d.out.as_str()), (1, "meia\n"));
    assert!(d.err.contains("incompleta"), "{}", d.err);
}

#[tokio::test]
async fn a_conversation_keeps_what_was_said() {
    let buro = open(Config::default(), false).await;
    let turn = |role: &str, content: &str| json!({ "role": role, "content": content });
    buro.answers(
        json!({ "messages": [turn("user", "meu nome é Ana"), turn("assistant", "Oi, Ana"),
            turn("user", "qual é o meu nome?")] }),
        "Ana",
    )
    .await;
    buro.answers(
        json!({ "messages": [turn("user", "meu nome é Ana")] }),
        "Oi, Ana",
    )
    .await;
    let input = ["meu nome é Ana", "", "qual é o meu nome?", "/sair", "nunca"];
    let d = buro.typed(&["run", "gemma3-12b"], &input).await;
    assert_eq!((d.code, d.out.as_str()), (0, "Oi, Ana\nAna\n"), "{}", d.err);
    // A wrong name is told before the first question.
    let d = buro.typed(&["run", "llama3"], &["oi"]).await;
    assert_eq!(d.code, 1);
    assert!(!d.err.contains("Pronto"));
}

#[tokio::test]
async fn ctrl_c_stops_the_answer() {
    let buro = open(Config::default(), false).await;
    Mock::given(method("POST"))
        .respond_with(
            ResponseTemplate::new(200)
                .set_body_raw("data: [DONE]\n\n", "text/event-stream")
                .set_delay(std::time::Duration::from_secs(60)),
        )
        .mount(&buro.engine)
        .await;
    let (tx, interrupts) = mpsc::unbounded_channel();
    tokio::spawn(async move {
        tokio::time::sleep(std::time::Duration::from_millis(300)).await;
        let _ = tx.send(());
        // Kept open: only the first Ctrl+C counts here.
        std::future::pending::<()>().await;
    });
    let env = [("OLLAMA_HOST", buro.address.as_str())];
    let line = ["run", "gemma3-12b", "oi"];
    let asked = command(&env, &line, true, &[], interrupts);
    let d = tokio::time::timeout(std::time::Duration::from_secs(20), asked)
        .await
        .unwrap();
    assert_eq!((d.code, d.out.as_str()), (130, ""));
}

#[tokio::test]
async fn stop_says_whether_the_model_left() {
    let buro = open(Config::default(), false).await;
    let d = buro.run(&["stop", "gemma3-12b"]).await;
    assert_eq!(d.code, 0);
    assert!(d.out.contains("não estava na memória"));
    buro.fake.load(CHAT).await.unwrap();
    let d = buro.run(&["stop", "gemma3-12b"]).await;
    assert_eq!(d.out, "gemma3-12b:q4_k_m saiu da memória.\n");
    assert!(buro.fake.loaded.lock().unwrap().is_empty());
    assert_eq!(buro.run(&["stop", "llama3"]).await.code, 1);

    let buro = open(Config::default(), true).await;
    buro.fake.load(CHAT).await.unwrap();
    let d = buro.run(&["stop", "gemma3-12b"]).await;
    assert_eq!((d.code, d.out.as_str()), (1, ""));
    assert!(d.err.contains("respondendo agora"));
}

#[tokio::test]
async fn installs_and_deletes_only_when_buro_lets_it() {
    let buro = open(Config::default(), false).await;
    for line in [["pull", "qwen3-8b"], ["rm", "gemma3-12b"]] {
        let d = buro.run(&line).await;
        assert_eq!(d.code, 1, "{line:?}");
        assert!(d.err.contains("Permitir instalar e apagar modelos"));
    }

    let buro = open(managed(), false).await;
    let d = buro.run(&["pull", "qwen3-8b"]).await;
    assert_eq!((d.code, d.out.as_str()), (0, "qwen3-8b instalado.\n"));
    assert_eq!(
        d.err,
        "Preparando…\nBaixando 50%  500 B de 1,0 KB\nConferindo os arquivos…\n"
    );
    let d = buro.run(&["pull", "qwen3-8b", "--json"]).await;
    assert_eq!(
        d.out.lines().last().unwrap(),
        "{\"status\":\"success\"}",
        "the API's own lines"
    );
    let d = buro.run(&["pull", "cai"]).await;
    assert_eq!((d.code, d.out.as_str()), (1, ""));
    assert!(d.err.contains("o download parou"));

    let d = buro.run(&["rm", "gemma3-12b"]).await;
    assert_eq!((d.code, d.out.as_str()), (0, "gemma3-12b apagado.\n"));
    assert!(d.err.contains("Confirme na janela do BURO"));
    assert_eq!(buro.fake.deleted.lock().unwrap().as_slice(), [CHAT]);
    let d = buro.run(&["rm", "nomic-embed-text"]).await;
    assert_eq!((d.code, d.out.as_str()), (1, ""));
    assert!(d.err.contains("a pessoa recusou"));
}

#[tokio::test]
async fn embeds_a_text() {
    let buro = open(Config::default(), false).await;
    Mock::given(method("POST"))
        .and(path("/v1/embeddings"))
        .and(body_partial_json(json!({ "input": "o gato" })))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "data": [{ "index": 0, "embedding": [0.5, 0.25] }]
        })))
        .mount(&buro.engine)
        .await;
    let d = buro.run(&["embed", "nomic-embed-text", "o", "gato"]).await;
    assert_eq!((d.code, d.out.as_str()), (0, "[0.5,0.25]\n"));
    let d = buro
        .piped(&["embed", "nomic-embed-text", "--json"], &["o gato"])
        .await;
    assert_eq!(d.json()["embeddings"][0][1], json!(0.25));
}

#[tokio::test]
async fn help_and_mistakes_need_no_buro() {
    let d = command(&[], &["--help"], false, &[], no_interrupts()).await;
    assert_eq!(d.code, 0);
    assert!(d.out.contains("Uso: buro <comando>"));
    let d = command(&[], &["apagar"], false, &[], no_interrupts()).await;
    assert_eq!((d.code, d.out.as_str()), (2, ""));
    assert!(d.err.contains("buro --help"));
}
