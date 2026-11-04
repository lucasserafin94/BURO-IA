//! BURO AI desktop shell. This crate only wires subsystems together and
//! exposes typed commands; domain logic lives in `crates/*`.

mod attachments;
mod commands;
mod dialogs;
mod documents;
mod error;
mod image;
mod memory;
mod resume;
mod settings;
mod speech;
mod state;
mod web;

use buro_conversations::Store;
use buro_model_registry::ModelRegistry;
use state::{AppPaths, AppState};
use tauri::Manager;
use tracing_subscriber::{fmt, layer::SubscriberExt, util::SubscriberInitExt, EnvFilter};

fn init_logging(log_dir: &std::path::Path) -> Option<tracing_appender::non_blocking::WorkerGuard> {
    let filter = EnvFilter::try_from_env("BURO_LOG").unwrap_or_else(|_| EnvFilter::new("info"));
    let _ = std::fs::create_dir_all(log_dir);
    let file = tracing_appender::rolling::daily(log_dir, "buro.log");
    let (writer, guard) = tracing_appender::non_blocking(file);
    let res = tracing_subscriber::registry()
        .with(filter)
        .with(fmt::layer().with_target(false))
        .with(fmt::layer().json().with_writer(writer))
        .try_init();
    res.ok().map(|_| guard)
}

pub fn run() {
    let app = tauri::Builder::default()
        .plugin(tauri_plugin_opener::init())
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_notification::init())
        .on_webview_event(|webview, event| {
            // Dropped paths are taken from the native event, never from the
            // webview, so the UI cannot name arbitrary files to attach.
            if let tauri::WebviewEvent::DragDrop(tauri::DragDropEvent::Drop { paths, .. }) = event {
                attachments::on_native_drop(webview.app_handle(), paths);
            }
        })
        .setup(|app| {
            let data_dir = app.path().app_data_dir()?;
            let log_dir = app.path().app_log_dir()?;
            std::fs::create_dir_all(&data_dir)?;
            if let Some(guard) = init_logging(&log_dir) {
                // Keep the log writer alive for the process lifetime.
                app.manage(guard);
            }
            let paths = AppPaths {
                db_path: data_dir.join("buro.db"),
                registry_cache: data_dir.join("registry").join("models.json"),
                data_dir,
                log_dir,
            };
            tracing::info!(version = env!("CARGO_PKG_VERSION"), data = %paths.data_dir.display(), "BURO starting");

            let store = Store::open(&paths.db_path)?;
            let recovered = store.recover_interrupted()?;
            if recovered > 0 {
                tracing::warn!(recovered, "marked interrupted generations as cancelled");
            }
            let stalled_documents = store.fail_interrupted_documents()?;
            if stalled_documents > 0 {
                tracing::warn!(stalled_documents, "marked interrupted document indexing as failed");
            }
            let registry = ModelRegistry::load(Some(paths.registry_cache.clone()))?;
            let (installed_tx, installed_rx) = tokio::sync::mpsc::unbounded_channel();
            app.manage(AppState::new(paths, store, registry, installed_tx));
            tauri::async_runtime::spawn(resume::worker(app.handle().clone(), installed_rx));
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            commands::system::get_hardware_profile,
            commands::system::get_runtime_status,
            commands::system::start_runtime,
            commands::system::open_runtime_download,
            commands::system::get_app_info,
            commands::system::update_registry,
            commands::system::get_settings,
            commands::system::update_settings,
            commands::models::list_installed_models,
            commands::models::get_recommendations,
            commands::models::start_model_download,
            commands::models::cancel_download,
            commands::models::list_downloads,
            commands::models::clear_finished_downloads,
            commands::models::delete_model,
            commands::models::get_loaded_models,
            commands::models::unload_model,
            commands::conversations::list_conversations,
            commands::conversations::create_conversation,
            commands::conversations::rename_conversation,
            commands::conversations::delete_conversation,
            commands::conversations::get_messages,
            commands::conversations::export_conversation,
            commands::chat::send_message,
            commands::chat::stop_generation,
            commands::chat::get_context_usage,
            commands::outputs::list_outputs,
            commands::outputs::open_output,
            commands::outputs::reveal_output,
            commands::outputs::get_asset_data,
            commands::outputs::save_asset_copy,
            attachments::pick_attachments,
            attachments::attach_dropped_files,
            attachments::remove_attachment,
            attachments::save_text_file,
            memory::get_memory_status,
            memory::set_model_gpu_split,
            memory::resolve_memory_split,
            speech::get_speech_status,
            speech::prepare_speech,
            speech::transcribe_audio,
            documents::pick_documents,
            documents::list_documents,
            documents::remove_document,
            documents::cancel_document,
        ])
        .build(tauri::generate_context!());

    let app = match app {
        Ok(a) => a,
        Err(e) => {
            eprintln!("BURO failed to start: {e}");
            std::process::exit(1);
        }
    };

    app.run(|handle, event| {
        if let tauri::RunEvent::Exit = event {
            // Stop only runtimes BURO itself started; keep the app light.
            if let Some(state) = handle.try_state::<AppState>() {
                let ollama = state.ollama.clone();
                tauri::async_runtime::block_on(async move {
                    let _ = buro_runtime::RuntimeAdapter::stop(ollama.as_ref()).await;
                });
            }
        }
    });
}
