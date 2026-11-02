use crate::engine::LlamaEngine;
use crate::release::Package;
use async_trait::async_trait;
use buro_model_manager::Puller;
use buro_runtime::{PullProgress, RuntimeError, RuntimeResult};
use std::sync::Arc;
use tokio_util::sync::CancellationToken;

/// Installs the `llama-server` build (first time only) and then a model,
/// as one entry of the download queue.
pub struct LlamaPuller {
    pub engine: Arc<LlamaEngine>,
    /// Build for this machine; `None` when there is none for the platform.
    pub package: Option<&'static Package>,
}

#[async_trait]
impl Puller for LlamaPuller {
    async fn pull(
        &self,
        reference: &str,
        on_progress: &(dyn Fn(PullProgress) + Send + Sync),
        cancel: CancellationToken,
    ) -> RuntimeResult<()> {
        if !self.engine.runtime_installed() {
            let package = self.package.ok_or(RuntimeError::Unsupported(
                "não há motor de conversa para esta plataforma",
            ))?;
            // Announce the model files first, so the queue shows the whole
            // download (engine + model) from the start.
            for (path, size) in self.engine.model_files(reference) {
                on_progress(PullProgress {
                    status: "pulling runtime".into(),
                    digest: Some(path),
                    total: Some(size),
                    completed: Some(0),
                });
            }
            let progress = |done: u64, total: u64| {
                on_progress(PullProgress {
                    status: "pulling runtime".into(),
                    digest: Some("runtime".into()),
                    total: Some(total),
                    completed: Some(done),
                })
            };
            self.engine
                .install_runtime(package, &progress, &cancel)
                .await?;
        }
        self.engine
            .install_model(reference, on_progress, &cancel)
            .await?;
        // A model quantized for a fork (PrismML) also needs that build.
        if let Some((flavor, package)) = self.engine.missing_engine(reference) {
            let progress = |done: u64, total: u64| {
                on_progress(PullProgress {
                    status: "pulling runtime".into(),
                    digest: Some(format!("runtime-{}", flavor.tag())),
                    total: Some(total),
                    completed: Some(done),
                })
            };
            self.engine
                .install_runtime_for(flavor, package, &progress, &cancel)
                .await?;
        }
        Ok(())
    }
}
