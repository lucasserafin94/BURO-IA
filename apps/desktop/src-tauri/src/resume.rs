//! Resumes parked requests once the model they were waiting for is
//! installed. Runs as one long-lived task so installs never spawn work
//! that could recursively start more installs.

use crate::state::AppState;
use buro_core::Capability;
use tauri::{AppHandle, Manager};
use tokio::sync::mpsc::UnboundedReceiver;

pub async fn worker(app: AppHandle, mut rx: UnboundedReceiver<String>) {
    while let Some(model_ref) = rx.recv().await {
        let caps = app.state::<AppState>().capabilities_of(&model_ref);
        tracing::info!(%model_ref, ?caps, "model installed; resuming waiting requests");
        if caps.contains(&Capability::ImageGeneration) {
            crate::image::resume_pending(app.clone()).await;
        }
        for cap in [Capability::Vision, Capability::SpeechToText] {
            if caps.contains(&cap) {
                crate::commands::chat::resume_chat_pending(app.clone(), cap).await;
            }
        }
    }
}
