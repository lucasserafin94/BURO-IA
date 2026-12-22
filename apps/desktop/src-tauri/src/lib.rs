//! BURO AI desktop shell. This crate only wires subsystems together and
//! exposes typed commands; domain logic lives in `crates/*`.

mod agent;
mod api_server;
mod app_actions;
mod apps;
mod arbiter;
mod attachments;
mod browser_panel;
mod channel_media;
mod cloud;
mod cloud_image;
mod code_outputs;
mod coding_tools;
mod commands;
mod compaction;
mod computer;
mod context_auto;
mod custom_models;
mod delegate;
mod dialogs;
mod engine_builds;
mod error;
mod escalation;
mod guru;
mod help;
mod image;
mod lite_prompt;
mod longtext;
mod mcp;
mod media_confirm;
mod memory;
mod model_controls;
mod model_presets;
mod models_folder;
mod oauth_openrouter;
mod office;
mod preload;
mod projects;
mod remote;
mod resume;
mod route;
mod script_guard;
mod secrets;
mod settings;
mod skills;
mod speech;
mod state;
mod sum_check;
mod tasks;
mod telegram;
mod terminal;
mod tts;
mod updates;
mod user_memory;
mod voice_keyboard;
mod web;
mod whatsapp;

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
    // Crates that use `log` (the WhatsApp library among them, with dozens
    // of custom targets that can carry phone numbers) only log warnings.
    log::set_max_level(log::LevelFilter::Warn);
    res.ok().map(|_| guard)
}

pub fn run() {
    let app = tauri::Builder::default()
        .plugin(tauri_plugin_opener::init())
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_notification::init())
        .plugin(tauri_plugin_updater::Builder::new().build())
        .plugin(
            tauri_plugin_global_shortcut::Builder::new()
                .with_handler(|app, _shortcut, event| {
                    if event.state == tauri_plugin_global_shortcut::ShortcutState::Pressed {
                        voice_keyboard::toggle(app);
                    }
                })
                .build(),
        )
        .on_webview_event(|webview, event| {
            // Dropped paths are taken from the native event, never from the
            // webview, so the UI cannot name arbitrary files to attach.
            if let tauri::WebviewEvent::DragDrop(tauri::DragDropEvent::Drop { paths, .. }) = event {
                attachments::on_native_drop(webview.app_handle(), paths);
            }
        })
        .setup(|app| {
            // BURO_DATA_DIR runs the app on another data folder (tests,
            // diagnostics) without touching the user's conversations.
            let data_dir = match std::env::var_os("BURO_DATA_DIR") {
                Some(d) if !d.is_empty() => std::path::PathBuf::from(d),
                _ => app.path().app_data_dir()?,
            };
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
            // Panics in background tasks would otherwise vanish: log them.
            let default_hook = std::panic::take_hook();
            std::panic::set_hook(Box::new(move |info| {
                let location = info
                    .location()
                    .map(|l| format!("{}:{}", l.file(), l.line()))
                    .unwrap_or_default();
                tracing::error!(%location, panic = %info, "panic");
                default_hook(info);
            }));

            let store = Store::open(&paths.db_path)?;
            let recovered = store.recover_interrupted()?;
            if recovered > 0 {
                tracing::warn!(recovered, "marked interrupted generations as cancelled");
            }
            let mut registry = ModelRegistry::load(Some(paths.registry_cache.clone()))?;
            registry.set_custom(custom_models::load(&paths.data_dir));
            let (installed_tx, installed_rx) = tokio::sync::mpsc::unbounded_channel();
            let state = AppState::new(paths, store, registry, installed_tx);
            models_folder::apply(&state);
            commands::system::announce_settings(app.handle(), &state);
            app.manage(state);
            models_folder::at_launch(app.handle());
            tauri::async_runtime::spawn(resume::worker(app.handle().clone(), installed_rx));
            telegram::start_if_configured(app.handle());
            whatsapp::start_if_configured(app.handle());
            remote::start(app.handle());
            api_server::start_if_configured(app.handle());
            tauri::async_runtime::spawn(tasks::worker(app.handle().clone()));
            mcp::start_enabled(app.handle());
            app.manage(updates::PendingUpdate::default());
            updates::check_at_launch(app.handle());
            app.manage(voice_keyboard::VoiceKeyboard::default());
            if app
                .try_state::<AppState>()
                .and_then(|s| s.settings().ok())
                .is_some_and(|s| s.voice_keyboard)
            {
                voice_keyboard::apply(app.handle(), true);
            }
            preload::at_launch(app.handle());
            preload::free_gpu_when_idle(app.handle());
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            commands::system::get_hardware_profile,
            commands::system::get_runtime_status,
            commands::system::get_app_info,
            updates::check_update,
            projects::get_project,
            projects::choose_project,
            projects::close_project,
            projects::list_project_changes,
            projects::undo_project_changes,
            terminal::run_project_command,
            terminal::stop_project_command,
            voice_keyboard::voice_keyboard_type,
            voice_keyboard::voice_keyboard_cancel,
            guru::get_team,
            guru::set_team,
            guru::plan_branch_tasks,
            updates::install_update,
            updates::update_now,
            engine_builds::engine_status,
            engine_builds::list_packages,
            models_folder::get_models_folder,
            models_folder::choose_models_folder,
            models_folder::reset_models_folder,
            engine_builds::check_engine_update,
            engine_builds::install_engine,
            engine_builds::rollback_engine,
            commands::system::update_registry,
            commands::system::get_settings,
            commands::system::update_settings,
            commands::system::patch_settings,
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
            compaction::get_conversation_context,
            compaction::compact_context,
            compaction::undo_compaction,
            compaction::switch_model_context,
            commands::outputs::list_outputs,
            commands::outputs::open_output,
            commands::outputs::reveal_output,
            commands::outputs::get_asset_data,
            commands::outputs::save_asset_copy,
            commands::outputs::preview_output,
            commands::outputs::save_canvas,
            coding_tools::list_coding_tools,
            coding_tools::launch_coding_tool,
            attachments::pick_attachments,
            attachments::attach_dropped_files,
            attachments::remove_attachment,
            attachments::save_text_file,
            attachments::attach_pasted_text,
            web::search_key_status,
            api_server::api_server_status,
            model_presets::get_model_preset,
            model_presets::set_model_preset,
            api_server::set_api_server,
            api_server::new_api_server_key,
            web::set_search_key,
            cloud::cloud_status,
            cloud::set_cloud_key,
            cloud::refresh_cloud_models,
            cloud::list_cloud_models,
            cloud::cloud_usage,
            model_controls::get_model_controls,
            model_controls::set_model_controls,
            custom_models::hf_search,
            custom_models::hf_repo_files,
            custom_models::add_hf_model,
            custom_models::import_local_gguf,
            custom_models::remove_custom_model,
            memory::get_memory_status,
            memory::set_model_gpu_split,
            memory::resolve_memory_split,
            memory::decline_memory_split,
            memory::set_memory_mode,
            speech::get_speech_status,
            speech::prepare_speech,
            speech::transcribe_audio,
            agent::respond_approval,
            agent::list_audit_log,
            telegram::telegram_status,
            telegram::telegram_connect,
            telegram::telegram_set_enabled,
            telegram::telegram_disconnect,
            telegram::telegram_start_pairing,
            telegram::telegram_remove_chat,
            whatsapp::whatsapp_status,
            whatsapp::whatsapp_set_enabled,
            whatsapp::whatsapp_forget,
            whatsapp::whatsapp_set_scope,
            whatsapp::whatsapp_add_contact,
            whatsapp::whatsapp_remove_contact,
            remote::remote_status,
            remote::remote_configure,
            remote::remote_enable_home,
            tts::tts_status,
            tts::speak_message,
            remote::remote_start_pairing,
            remote::remote_confirm_pairing,
            remote::remote_revoke_device,
            remote::remote_set_device_scope,
            browser_panel::browser_frame,
            browser_panel::browser_go,
            browser_panel::browser_click,
            browser_panel::browser_input,
            browser_panel::browser_nav,
            browser_panel::browser_close,
            browser_panel::browser_window,
            tasks::list_tasks,
            tasks::create_task,
            tasks::set_task_enabled,
            tasks::delete_task,
            tasks::run_task_now,
            skills::list_skills,
            skills::set_skill_enabled,
            skills::save_custom_skill,
            skills::delete_custom_skill,
            user_memory::list_memories,
            user_memory::add_memory,
            user_memory::delete_memory,
            mcp::mcp_overview,
            mcp::mcp_add_catalog,
            mcp::mcp_add_manual,
            mcp::mcp_start,
            mcp::mcp_stop,
            mcp::mcp_set_enabled,
            mcp::mcp_set_allow_reads,
            mcp::mcp_set_tool_policy,
            mcp::mcp_set_secret,
            mcp::mcp_remove,
            // Group A: chat history controls (Regenerar, Editar, Ramificar daqui)
            commands::history::regenerate_message,
            commands::history::edit_message,
            commands::history::fork_conversation,
            // Group B: local API server on the local network
            api_server::set_api_server_lan,
            // Group D: per-model load settings.
            model_presets::get_model_load_info,
            // Group L: agent work delegated to a local model, checked by the cloud.
            delegate::resolve_delegate_local,
            media_confirm::resolve_media_confirm,
            media_confirm::answer_as_chat,
            delegate::redo_agent_in_cloud,
            // Group O: "Conectar com OpenRouter" (OAuth PKCE)
            oauth_openrouter::openrouter_connect,
            oauth_openrouter::openrouter_connect_cancel,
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
        // Says in the log why BURO went away: a closed window (the X, Alt+F4,
        // the installer) versus a crash, which leaves no such line.
        if let tauri::RunEvent::WindowEvent {
            label,
            event: tauri::WindowEvent::CloseRequested { .. },
            ..
        } = &event
        {
            tracing::info!(window = %label, "window close requested");
        }
        if let tauri::RunEvent::Exit = event {
            tracing::info!("BURO exiting");
            // Stop the chat engine (llama-server) with the app, and its
            // embedding server: outside Windows no job object kills them.
            // Bounded: the window is gone, and a process left holding the
            // GPU for minutes would look like a hang.
            if let Some(state) = handle.try_state::<AppState>() {
                let llamacpp = state.llamacpp.clone();
                let mcp = state.mcp.host.clone();
                tauri::async_runtime::block_on(async move {
                    if tokio::time::timeout(std::time::Duration::from_secs(5), llamacpp.shutdown())
                        .await
                        .is_err()
                    {
                        tracing::warn!("llama-server did not stop in time");
                    }
                    // MCP servers would die with BURO anyway (job object);
                    // this closes them politely first.
                    mcp.stop_all().await;
                });
            }
        }
    });
}
