//! Real check: install whisper.cpp + a registry model, transcribe a WAV.
//! `cargo run -p buro-speech --example voice_e2e -- <root> <model-id> <variant-id> <file.wav>`

use buro_model_registry::ModelRegistry;
use buro_speech::{select_asset, WhisperEngine};
use std::path::PathBuf;
use tokio_util::sync::CancellationToken;

#[tokio::main]
async fn main() {
    let a: Vec<String> = std::env::args().collect();
    if a.len() < 5 {
        return eprintln!("usage: e2e <root> <model> <variant> <wav>");
    }
    let reg = match ModelRegistry::load(None) {
        Ok(r) => r,
        Err(e) => return eprintln!("{e}"),
    };
    let Some(file) = reg
        .get(&a[2])
        .and_then(|m| m.variants.iter().find(|v| v.id == a[3]))
        .and_then(|v| v.runtime_refs.whisper_cpp.clone())
        .map(|w| w.file)
    else {
        return eprintln!("unknown model");
    };
    let e = WhisperEngine::new(PathBuf::from(&a[1]));
    let cancel = CancellationToken::new();
    if !e.runtime_installed() {
        let Some(asset) = select_asset(std::env::consts::OS, std::env::consts::ARCH) else {
            return eprintln!("no build for this platform");
        };
        if let Err(err) = e.install_runtime(asset, &|_, _| {}, &cancel).await {
            return eprintln!("runtime: {err}");
        }
    }
    println!("runtime: {:?}", e.binary());
    if let Err(err) = e.install_model(&a[2], &a[3], &file, &|_| {}, &cancel).await {
        return eprintln!("model: {err}");
    }
    let model = match e.model_path(&a[2], &a[3], &file) {
        Ok(p) => p,
        Err(err) => return eprintln!("{err}"),
    };
    let t = std::time::Instant::now();
    match e
        .transcribe(&model, PathBuf::from(&a[4]).as_path(), None, &cancel, None)
        .await
    {
        Ok(text) => println!("TRANSCRIPT ({} ms): {text}", t.elapsed().as_millis()),
        Err(err) => eprintln!("transcribe: {err}"),
    }
}
