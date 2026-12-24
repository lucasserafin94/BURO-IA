//! Real function calling and vision through BURO's engine.
//!
//! `BURO_LLAMA_IT=1 cargo test -p buro-llama --test real_tools_vision -- --ignored --nocapture`
//! Installs (once, in `BURO_LLAMA_IT_DIR`) the engine, Qwen3 4B for tools and
//! Gemma 3 4B with its vision projector (~6 GB in total). Llama 3.2 3B calls
//! the tool again instead of answering from its result.

use base64::Engine as _;
use buro_llama::{LlamaEngine, LlamaPuller};
use buro_model_manager::Puller;
use buro_model_registry::{ModelRegistry, RegistryDocument};
use buro_runtime::{
    AgentMessage, ChatMessage, ChatRequest, ChatRole, RuntimeAdapter, ToolChatRequest, ToolSpec,
};
use std::io::Write;
use std::sync::{Arc, RwLock};
use tokio_util::sync::CancellationToken;

fn crc32(data: &[u8]) -> u32 {
    let mut crc = 0xffff_ffffu32;
    for &b in data {
        crc ^= u32::from(b);
        for _ in 0..8 {
            crc = if crc & 1 != 0 {
                0xedb8_8320 ^ (crc >> 1)
            } else {
                crc >> 1
            };
        }
    }
    !crc
}

/// A `size`×`size` PNG of one RGB colour.
fn solid_png(size: u32, rgb: [u8; 3]) -> std::io::Result<Vec<u8>> {
    // Each row: filter byte 0 (none), then the pixels.
    let row: Vec<u8> = std::iter::once(0)
        .chain(rgb.iter().copied().cycle().take(size as usize * 3))
        .collect();
    let raw = row.repeat(size as usize);
    let mut z = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::fast());
    z.write_all(&raw)?;
    let idat = z.finish()?;
    let mut ihdr = Vec::new();
    ihdr.extend_from_slice(&size.to_be_bytes());
    ihdr.extend_from_slice(&size.to_be_bytes());
    ihdr.extend_from_slice(&[8, 2, 0, 0, 0]); // 8-bit RGB
    let mut png = b"\x89PNG\r\n\x1a\n".to_vec();
    for (kind, data) in [
        (&b"IHDR"[..], ihdr),
        (&b"IDAT"[..], idat),
        (&b"IEND"[..], Vec::new()),
    ] {
        png.extend_from_slice(&(data.len() as u32).to_be_bytes());
        let mut chunk = kind.to_vec();
        chunk.extend_from_slice(&data);
        png.extend_from_slice(&chunk);
        png.extend_from_slice(&crc32(&chunk).to_be_bytes());
    }
    Ok(png)
}

async fn engine_with(models: &[&str]) -> Arc<LlamaEngine> {
    let root = std::env::var_os("BURO_LLAMA_IT_DIR")
        .map(std::path::PathBuf::from)
        .unwrap_or_else(|| std::env::temp_dir().join("buro-llama-it"));
    let reg = Arc::new(RwLock::new(ModelRegistry::from_document(
        RegistryDocument::parse(buro_model_registry::BUNDLED_REGISTRY)
            .unwrap_or_else(|e| panic!("catalog: {e}")),
    )));
    let hw = tokio::task::spawn_blocking(|| buro_hardware::HardwareProfiler::new().detect())
        .await
        .unwrap_or_else(|e| panic!("hardware: {e}"));
    let engine = Arc::new(LlamaEngine::new(root, reg));
    engine.set_gpu_hint(hw.best_gpu().map(|g| g.model.clone()));
    let puller = LlamaPuller {
        engine: engine.clone(),
        package: buro_llama::package_for(Some(&hw)),
    };
    for m in models {
        if !engine.model_installed(m) || !engine.runtime_installed() {
            let started = std::time::Instant::now();
            puller
                .pull(m, &|_| {}, CancellationToken::new())
                .await
                .unwrap_or_else(|e| panic!("install {m}: {e}"));
            println!("installed {m} in {:.0}s", started.elapsed().as_secs_f32());
        }
    }
    engine
}

#[tokio::test]
#[ignore = "downloads llama.cpp and two models (~6 GB)"]
async fn real_tool_call_round_trip() {
    if std::env::var("BURO_LLAMA_IT").ok().as_deref() != Some("1") {
        return;
    }
    let model = std::env::var("BURO_LLAMA_IT_TOOLS_MODEL")
        .unwrap_or_else(|_| "llamacpp:qwen3-4b/q4_k_m".into());
    let engine = engine_with(&[&model]).await;
    let tools = vec![ToolSpec {
        name: "listar_arquivos".into(),
        description: "Lista os arquivos de uma pasta do usuário.".into(),
        parameters: serde_json::json!({
            "type": "object",
            "properties": { "pasta": { "type": "string", "description": "Nome da pasta" } },
            "required": ["pasta"]
        }),
    }];
    let mut messages = vec![
        AgentMessage::new(
            "system",
            "Você é um assistente que usa ferramentas. Para ver arquivos, chame listar_arquivos.",
        ),
        AgentMessage::new("user", "Quais arquivos tem na minha pasta Documentos?"),
    ];
    let request = |messages: Vec<AgentMessage>| ToolChatRequest {
        model: model.clone(),
        messages,
        tools: tools.clone(),
        num_ctx: Some(4096),
        num_gpu: None,
        ..Default::default()
    };
    let started = std::time::Instant::now();
    let step = engine
        .chat_tools(request(messages.clone()), &|_| {}, CancellationToken::new())
        .await
        .unwrap_or_else(|e| panic!("tool step: {e}"));
    println!(
        "step 1 in {:.1}s: calls {:?}, text {:?}",
        started.elapsed().as_secs_f32(),
        step.tool_calls,
        step.content
    );
    let call = step
        .tool_calls
        .first()
        .unwrap_or_else(|| panic!("no tool call: {:?}", step.content));
    assert_eq!(call.name, "listar_arquivos");
    let pasta = call.arguments["pasta"].as_str().unwrap_or_default();
    assert!(
        pasta.to_lowercase().contains("document"),
        "pasta = {pasta:?}"
    );

    // The result goes back with the call id the adapter assigned.
    let mut assistant = AgentMessage::new("assistant", step.content.clone());
    assistant.tool_calls = step.tool_calls.clone();
    messages.push(assistant);
    messages.push(AgentMessage::tool_result(
        "listar_arquivos",
        "relatorio-anual.pdf\nfotos-viagem.zip",
    ));
    let started = std::time::Instant::now();
    let answer = engine
        .chat_tools(request(messages), &|_| {}, CancellationToken::new())
        .await
        .unwrap_or_else(|e| panic!("answer step: {e}"));
    println!(
        "step 2 in {:.1}s: {}",
        started.elapsed().as_secs_f32(),
        answer.content
    );
    assert!(answer.tool_calls.is_empty(), "{:?}", answer.tool_calls);
    assert!(
        answer.content.contains("relatorio-anual") || answer.content.contains("relatório"),
        "{}",
        answer.content
    );
    engine.stop_server().await;
}

#[tokio::test]
#[ignore = "downloads llama.cpp and a vision model (~3.4 GB)"]
async fn real_vision_sees_the_colour() {
    if std::env::var("BURO_LLAMA_IT").ok().as_deref() != Some("1") {
        return;
    }
    let model = std::env::var("BURO_LLAMA_IT_VISION_MODEL")
        .unwrap_or_else(|_| "llamacpp:gemma3-4b/q4_k_m".into());
    let engine = engine_with(&[&model]).await;
    let caps = engine
        .model_capabilities(&model)
        .await
        .unwrap_or_else(|e| panic!("caps: {e}"));
    assert!(caps.iter().any(|c| c == "vision"), "{caps:?}");
    let png = solid_png(128, [220, 20, 20]).unwrap_or_else(|e| panic!("png: {e}"));
    let image = base64::engine::general_purpose::STANDARD.encode(png);
    let started = std::time::Instant::now();
    let out = engine
        .chat_stream(
            ChatRequest {
                model: model.clone(),
                messages: vec![ChatMessage {
                    role: ChatRole::User,
                    content: "Qual é a cor desta imagem? Responda com uma palavra.".into(),
                }],
                temperature: Some(0.0),
                num_ctx: Some(4096),
                think: None,
                images: vec![image],
                num_gpu: None,
                effort: None,
                sampling: Default::default(),
            },
            &|_| {},
            CancellationToken::new(),
        )
        .await
        .unwrap_or_else(|e| panic!("vision chat: {e}"));
    println!(
        "vision in {:.1}s: {} (prompt tokens {:?})",
        started.elapsed().as_secs_f32(),
        out.content,
        out.prompt_tokens
    );
    let text = out.content.to_lowercase();
    assert!(
        text.contains("vermelh") || text.contains("red"),
        "{}",
        out.content
    );
    // The image really reached the model: the same prompt without it costs
    // fewer tokens (how many an image takes depends on the model: Gemma 3
    // uses ~256, Qwen3-VL a few dozen for this small picture).
    let text_only = engine
        .chat_stream(
            ChatRequest {
                model: model.clone(),
                messages: vec![ChatMessage {
                    role: ChatRole::User,
                    content: "Qual é a cor desta imagem? Responda com uma palavra.".into(),
                }],
                temperature: Some(0.0),
                num_ctx: Some(4096),
                think: None,
                images: vec![],
                num_gpu: None,
                effort: None,
                sampling: Default::default(),
            },
            &|_| {},
            CancellationToken::new(),
        )
        .await
        .unwrap_or_else(|e| panic!("text chat: {e}"));
    assert!(
        out.prompt_tokens.unwrap_or(0) > text_only.prompt_tokens.unwrap_or(0) + 8,
        "with image {:?}, without {:?}",
        out.prompt_tokens,
        text_only.prompt_tokens
    );
    engine.stop_server().await;
}

/// A conversation with a picture is saved when the server stops and goes on
/// after a restart. `BURO_LLAMA_IT_SLOT_MODEL` picks another vision model.
#[tokio::test]
#[ignore = "downloads llama.cpp and a vision model (~3.4 GB)"]
async fn real_conversation_with_a_picture_survives_a_restart() {
    if std::env::var("BURO_LLAMA_IT").ok().as_deref() != Some("1") {
        return;
    }
    let model = std::env::var("BURO_LLAMA_IT_SLOT_MODEL")
        .unwrap_or_else(|_| "llamacpp:gemma3-4b/q4_k_m".into());
    let engine = engine_with(&[&model]).await;
    let png = solid_png(128, [220, 20, 20]).unwrap_or_else(|e| panic!("png: {e}"));
    // Long enough to be worth a file (1500 tokens).
    let notes: String = (1..=200)
        .map(|n| format!("Anotação {n}: o item {n} foi conferido hoje.\n"))
        .collect();
    let question = format!("{notes}\nQual é a cor desta imagem? Responda com uma palavra.");
    let images = vec![base64::engine::general_purpose::STANDARD.encode(png)];
    let mut first = AgentMessage::new("user", question.clone());
    first.images.clone_from(&images);
    let mut messages = vec![first];
    let request = |messages: Vec<AgentMessage>| ToolChatRequest {
        model: model.clone(),
        messages,
        tools: Vec::new(),
        num_ctx: Some(8192),
        num_gpu: None,
        ..Default::default()
    };
    let load = || async {
        engine
            .load_model_with(&model, None, Some(8192))
            .await
            .unwrap_or_else(|e| panic!("load: {e}"));
    };
    load().await;
    assert_eq!(engine.switch_conversation(&model, "c-picture").await, None);
    // Asked in the chat, as in the app: only those answers are kept.
    let out = engine
        .chat_stream(
            ChatRequest {
                model: model.clone(),
                messages: vec![ChatMessage {
                    role: ChatRole::User,
                    content: question,
                }],
                temperature: None,
                num_ctx: Some(8192),
                think: Some(false),
                images,
                num_gpu: None,
                effort: None,
                sampling: Default::default(),
            },
            &|_| {},
            CancellationToken::new(),
        )
        .await
        .unwrap_or_else(|e| panic!("first turn: {e}"));
    engine.note_conversation_tokens(
        out.prompt_tokens.unwrap_or(0) + out.completion_tokens.unwrap_or(0),
        out.engine_request,
    );
    engine.stop_server().await;

    load().await;
    let restored = engine.switch_conversation(&model, "c-picture").await;
    println!("restored {restored:?} tokens");
    assert!(restored.is_some_and(|n| n > 1500), "{restored:?}");
    messages.push(AgentMessage::new("assistant", out.content));
    messages.push(AgentMessage::new(
        "user",
        "Repita só a cor da imagem que mandei antes.",
    ));
    let started = std::time::Instant::now();
    let answer = engine
        .chat_tools(request(messages), &|_| {}, CancellationToken::new())
        .await
        .unwrap_or_else(|e| panic!("follow-up: {e}"));
    println!(
        "follow-up in {:.1}s: {} (timings {:?})",
        started.elapsed().as_secs_f32(),
        answer.content,
        answer.timings
    );
    let text = answer.content.to_lowercase();
    assert!(
        text.contains("vermelh") || text.contains("red"),
        "{}",
        answer.content
    );
    engine.stop_server().await;
}
