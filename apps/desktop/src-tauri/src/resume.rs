//! Resumes parked requests once the model they were waiting for is
//! installed. Runs as one long-lived task so installs never spawn work
//! that could recursively start more installs.

use crate::state::AppState;
use buro_core::Capability;
use tauri::{AppHandle, Manager};
use tokio::sync::mpsc::UnboundedReceiver;

fn notify(app: &AppHandle, title: &str, body: &str) {
    use tauri_plugin_notification::NotificationExt;
    if let Err(e) = app.notification().builder().title(title).body(body).show() {
        tracing::debug!(error = %e, "desktop notification failed");
    }
}

pub async fn worker(app: AppHandle, mut rx: UnboundedReceiver<String>) {
    while let Some(model_ref) = rx.recv().await {
        let caps = app.state::<AppState>().capabilities_of(&model_ref);
        let name = app
            .state::<AppState>()
            .registry
            .read()
            .ok()
            .and_then(|r| r.match_install_ref(&model_ref).map(|(m, _)| m.name.clone()))
            .unwrap_or_else(|| model_ref.clone());
        notify(
            &app,
            "BURO",
            &format!("{name} foi instalado e está pronto."),
        );
        tracing::info!(%model_ref, ?caps, "model installed; resuming waiting requests");
        // Agent work the person chose to run on this model once downloaded.
        crate::delegate::resume_downloaded(app.clone(), &model_ref).await;
        for media in [crate::image::Media::Image, crate::image::Media::Video] {
            if caps.contains(&media.capability()) {
                crate::image::resume_pending(app.clone(), media).await;
            }
        }
        for cap in [
            Capability::Chat,
            Capability::Vision,
            Capability::SpeechToText,
            Capability::TextToSpeech,
            Capability::Tools,
        ] {
            if caps.contains(&cap) {
                crate::commands::chat::resume_chat_pending(app.clone(), cap).await;
            }
        }
    }
}
