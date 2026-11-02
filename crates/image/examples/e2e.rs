//! End-to-end check on a real machine: install the runtime and an image
//! model from the bundled registry, then generate one picture.
//!
//! `cargo run -p buro-image --example e2e -- <root-dir> <model-id> <variant-id> [vulkan|cpu|metal] [device]`

use buro_image::{select_asset, GenerateRequest, ImageBackend, SdCppEngine};
use buro_model_registry::ModelRegistry;
use std::path::PathBuf;
use tokio_util::sync::CancellationToken;

#[tokio::main]
async fn main() {
    let args: Vec<String> = std::env::args().collect();
    if args.len() < 4 {
        eprintln!("usage: e2e <root> <model-id> <variant-id> [vulkan|cpu|metal]");
        std::process::exit(2);
    }
    let root = PathBuf::from(&args[1]);
    let backend = match args.get(4).map(String::as_str) {
        Some("cpu") => ImageBackend::Cpu,
        Some("metal") => ImageBackend::Metal,
        _ => ImageBackend::Vulkan,
    };
    let registry = match ModelRegistry::load(None) {
        Ok(r) => r,
        Err(e) => return eprintln!("registry: {e}"),
    };
    let Some(model) = registry.get(&args[2]) else {
        return eprintln!("unknown model {}", args[2]);
    };
    let Some(spec) = model
        .variants
        .iter()
        .find(|v| v.id == args[3])
        .and_then(|v| v.runtime_refs.sd_cpp.clone())
    else {
        return eprintln!("unknown variant {}", args[3]);
    };
    let engine = SdCppEngine::new(root.clone());
    let cancel = CancellationToken::new();

    if !engine.runtime_installed() {
        let Some((_, asset)) = select_asset(std::env::consts::OS, std::env::consts::ARCH, backend)
        else {
            return eprintln!("no runtime build for this platform");
        };
        println!("installing runtime {}", asset.name);
        if let Err(e) = engine.install_runtime(asset, &|_, _| {}, &cancel).await {
            return eprintln!("runtime install failed: {e}");
        }
    }
    println!("runtime: {:?}", engine.binary());

    let last = std::sync::Mutex::new(std::time::Instant::now());
    let progress = |p: buro_runtime::PullProgress| {
        let mut l = last.lock().unwrap_or_else(|e| e.into_inner());
        if l.elapsed().as_secs() >= 10 || p.status == "success" {
            *l = std::time::Instant::now();
            println!(
                "{} {}/{} MB",
                p.status,
                p.completed.unwrap_or(0) / 1_000_000,
                p.total.unwrap_or(0) / 1_000_000
            );
        }
    };
    if let Err(e) = engine
        .install_model(&model.id, &args[3], &spec, &progress, &cancel)
        .await
    {
        return eprintln!("model install failed: {e}");
    }
    println!(
        "model installed: {}",
        engine.model_installed(&model.id, &args[3], &spec)
    );

    let video = spec.extra_args.iter().any(|a| a == "vid_gen");
    let out = root.join(if video {
        "e2e-test.webm"
    } else {
        "e2e-test.png"
    });
    let req = GenerateRequest {
        prompt: "A cute small puppy barking happily in a sunny garden, photorealistic, shallow depth of field".into(),
        negative_prompt: None,
        width: None,
        height: None,
        seed: 1234,
        offload_to_cpu: false,
        device: args.get(5).cloned(),
        init_image: None,
        strength: None,
        low_memory: false,
    };
    let step = |c: u32, t: u32| println!("step {c}/{t}");
    match engine
        .generate(&model.id, &args[3], &spec, &req, &out, &step, &cancel)
        .await
    {
        Ok(o) => println!("OK {} in {} ms", o.path.display(), o.duration_ms),
        Err(e) => eprintln!("generation failed: {e}"),
    }
}
