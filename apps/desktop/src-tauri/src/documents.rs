//! Conversation documents for local retrieval.
//!
//! The webview never sends a filesystem path. `pick_documents` opens the
//! native dialog, the permissions engine records the user's choice, and the
//! file is copied into BURO's own folder with a size cap. Text is chunked,
//! embedded with a local model and stored in SQLite. Later messages retrieve
//! the nearest chunks and quote them as untrusted data.

use crate::error::{CmdResult, CommandError};
use crate::state::AppState;
use buro_conversations::{DocumentRecord, DocumentUpdate, NewDocument};
use buro_core::{Capability, RuntimeKind};
use buro_permissions::{Decision, GrantScope, Permission, PermissionRequest};
use buro_rag::{
    build_document_context, chunk_text, extract_document, kind_from_path, top_k, ChunkOptions,
    ExtractError, ExtractLimits, PromptHit, MAX_DOCUMENTS_PER_CONVERSATION, MAX_FILES_PER_PICK,
    MAX_FILE_BYTES, MIN_SCORE, TOP_K,
};
use buro_runtime::{RuntimeAdapter, RuntimeError};
use serde::Serialize;
use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering;
use tauri::{AppHandle, Emitter, Manager, State};
use tokio_util::sync::CancellationToken;

pub const DOCUMENT_EVENT: &str = "buro://document";

const EMBED_BATCH: usize = 16;
const QUERY_CHARS: usize = 2_000;
const STATUS_INDEXING: &str = "indexing";
const STATUS_READY: &str = "ready";
const STATUS_ERROR: &str = "error";
const STATUS_CANCELLED: &str = "cancelled";
const STATUS_WAITING: &str = "waiting_model";

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DocumentView {
    pub id: String,
    pub conversation_id: String,
    pub name: String,
    pub kind: String,
    pub size: u64,
    pub status: String,
    pub error: Option<String>,
    pub chunk_count: u32,
    pub truncated: bool,
    pub embed_model: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub progress_current: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub progress_total: Option<u32>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DocumentCitation {
    pub index: u32,
    pub name: String,
    pub chunk: u32,
    pub excerpt: String,
}

pub struct Retrieval {
    pub context: String,
    pub citations: Vec<DocumentCitation>,
    pub notice: Option<String>,
    pub cancelled: bool,
}

impl Retrieval {
    fn empty() -> Self {
        Self {
            context: String::new(),
            citations: Vec::new(),
            notice: None,
            cancelled: false,
        }
    }
}

struct EmbedTarget {
    runtime: RuntimeKind,
    name: String,
}

#[derive(Clone)]
struct HitSource {
    name: String,
    ordinal: i64,
    text: String,
}

fn view_of(doc: &DocumentRecord) -> DocumentView {
    DocumentView {
        id: doc.id.clone(),
        conversation_id: doc.conversation_id.clone(),
        name: doc.name.clone(),
        kind: doc.kind.clone(),
        size: doc.size,
        status: doc.status.clone(),
        error: doc.error.clone(),
        chunk_count: u32::try_from(doc.chunk_count.max(0)).unwrap_or(u32::MAX),
        truncated: doc.truncated,
        embed_model: doc.embed_model.clone(),
        progress_current: None,
        progress_total: None,
    }
}

fn emit_view(app: &AppHandle, view: &DocumentView) {
    let _ = app.emit(DOCUMENT_EVENT, view);
}

fn blank_update(status: &str, error: Option<String>) -> DocumentUpdate {
    DocumentUpdate {
        status: status.to_string(),
        error,
        chunk_count: 0,
        embed_model: None,
        embed_runtime: None,
        embed_dim: None,
        truncated: false,
    }
}

fn persist(state: &AppState, app: &AppHandle, id: &str, update: &DocumentUpdate) {
    let Ok(store) = state.store() else {
        return;
    };
    if store.update_document(id, update).is_err() {
        return;
    }
    let Ok(doc) = store.get_document(id) else {
        return;
    };
    let view = view_of(&doc);
    drop(store);
    emit_view(app, &view);
}

/// Asks the user for documents. Paths come from the dialog, never from the
/// webview. Cancel returns an empty list.
#[tauri::command]
pub async fn pick_documents(
    app: AppHandle,
    state: State<'_, AppState>,
    conversation_id: String,
) -> CmdResult<Vec<DocumentView>> {
    state.store()?.get_conversation(&conversation_id)?;
    let Some(paths) = crate::dialogs::open_document_paths(&app).await? else {
        return Ok(Vec::new());
    };
    if paths.is_empty() {
        return Ok(Vec::new());
    }
    if paths.len() > MAX_FILES_PER_PICK {
        return Err(CommandError::invalid(format!(
            "Escolha no máximo {MAX_FILES_PER_PICK} documentos por vez."
        )));
    }
    let existing = state.store()?.count_documents(&conversation_id)?;
    if existing + paths.len() > MAX_DOCUMENTS_PER_CONVERSATION {
        return Err(CommandError::invalid(format!(
            "Esta conversa já tem documentos demais (máximo {MAX_DOCUMENTS_PER_CONVERSATION})."
        )));
    }
    let embedder = select_embedder(&state).await;
    let status = if embedder.is_some() {
        STATUS_INDEXING
    } else {
        STATUS_WAITING
    };
    let mut staged = Vec::new();
    for src in paths {
        match stage_one(&state, &conversation_id, &src, status) {
            Ok(view) => staged.push(view),
            Err(e) => {
                for view in &staged {
                    let _ = delete_stored(&state, &view.id);
                }
                return Err(e);
            }
        }
    }
    if embedder.is_some() {
        for view in &staged {
            spawn_index(app.clone(), view.id.clone());
        }
    }
    Ok(staged)
}

#[tauri::command]
pub fn list_documents(
    state: State<'_, AppState>,
    conversation_id: String,
) -> CmdResult<Vec<DocumentView>> {
    let docs = state.store()?.list_documents(&conversation_id)?;
    Ok(docs.iter().map(view_of).collect())
}

#[tauri::command]
pub fn remove_document(state: State<'_, AppState>, id: String) -> CmdResult<()> {
    cancel_job(&state, &id);
    delete_stored(&state, &id)
}

#[tauri::command]
pub fn cancel_document(app: AppHandle, state: State<'_, AppState>, id: String) -> CmdResult<bool> {
    if cancel_job(&state, &id) {
        return Ok(true);
    }
    let doc = match state.store()?.get_document(&id) {
        Ok(doc) => doc,
        Err(_) => return Ok(false),
    };
    if doc.status == STATUS_WAITING || doc.status == STATUS_INDEXING {
        persist(
            &state,
            &app,
            &id,
            &blank_update(STATUS_CANCELLED, Some("Indexação cancelada.".into())),
        );
        return Ok(true);
    }
    Ok(false)
}

/// Starts indexing documents that were waiting for an embedding model.
pub async fn resume_waiting(app: &AppHandle) {
    let Some(state) = app.try_state::<AppState>() else {
        return;
    };
    if select_embedder(state.inner()).await.is_none() {
        return;
    }
    let waiting = state
        .store()
        .ok()
        .and_then(|store| store.list_documents_with_status(STATUS_WAITING).ok())
        .unwrap_or_default();
    for doc in waiting {
        persist(
            state.inner(),
            app,
            &doc.id,
            &blank_update(STATUS_INDEXING, None),
        );
        spawn_index(app.clone(), doc.id);
    }
}

pub async fn retrieve_for_prompt(
    app: &AppHandle,
    state: &AppState,
    conversation_id: &str,
    query: &str,
    cancel: &CancellationToken,
    on_status: &(dyn Fn(&str) + Send + Sync),
) -> Retrieval {
    let mut docs = match state
        .store()
        .and_then(|store| Ok(store.list_documents(conversation_id)?))
    {
        Ok(docs) => docs,
        Err(e) => {
            tracing::warn!(error = %e.message, "could not list documents");
            return Retrieval::empty();
        }
    };
    if docs.is_empty() {
        return Retrieval::empty();
    }
    if docs.iter().any(|doc| doc.status == STATUS_WAITING) {
        // Indexing starts in the background. This answer does not wait for it.
        resume_waiting(app).await;
        if let Ok(fresh) = state
            .store()
            .and_then(|store| Ok(store.list_documents(conversation_id)?))
        {
            docs = fresh;
        }
    }
    let notice = unready_notice(&docs);
    let ready: Vec<&DocumentRecord> = docs
        .iter()
        .filter(|doc| doc.status == STATUS_READY)
        .collect();
    if ready.is_empty() {
        return Retrieval {
            notice,
            ..Retrieval::empty()
        };
    }
    if cancel.is_cancelled() {
        return Retrieval {
            cancelled: true,
            ..Retrieval::empty()
        };
    }
    let Some(chosen) = ready.iter().rev().find(|doc| doc.embed_model.is_some()) else {
        return Retrieval {
            notice: Some(
                "Os documentos ainda não têm vetores. A resposta não usa esses arquivos.".into(),
            ),
            ..Retrieval::empty()
        };
    };
    let model = chosen.embed_model.clone().unwrap_or_default();
    let runtime_name = chosen.embed_runtime.clone().unwrap_or_default();
    let mut notice = None;
    let skipped = ready
        .iter()
        .filter(|doc| doc.embed_model.as_deref() != Some(model.as_str()))
        .count();
    if skipped > 0 {
        let extra =
            "Alguns documentos foram indexados com outro modelo e não entram nesta resposta.";
        notice = Some(match notice {
            Some(prev) => format!("{prev} {extra}"),
            None => extra.to_string(),
        });
    }
    on_status("Consultando seus documentos");
    let installed = state.installed_models().await;
    if cancel.is_cancelled() {
        return Retrieval {
            cancelled: true,
            ..Retrieval::empty()
        };
    }
    let Some(target) = installed
        .into_iter()
        .find(|item| item.model.name == model && item.runtime.to_string() == runtime_name)
    else {
        return Retrieval {
            notice: Some(
                "O modelo de embeddings usado nestes documentos não está disponível. A resposta não usa esses arquivos."
                    .into(),
            ),
            ..Retrieval::empty()
        };
    };
    let Ok(adapter) = state.adapter(target.runtime) else {
        return Retrieval {
            notice: Some(
                "Não consegui consultar os documentos. A resposta não usa esses arquivos.".into(),
            ),
            ..Retrieval::empty()
        };
    };
    let query: String = query.chars().take(QUERY_CHARS).collect();
    let embedded = adapter
        .embed(&target.model.name, &[query], cancel.clone())
        .await;
    if cancel.is_cancelled() || matches!(embedded, Err(RuntimeError::Cancelled)) {
        return Retrieval {
            cancelled: true,
            ..Retrieval::empty()
        };
    }
    let query_vec = match embedded {
        Ok(mut vectors) => vectors.pop().unwrap_or_default(),
        Err(_) => {
            tracing::warn!(model = %target.model.name, "query embedding failed");
            return Retrieval {
                notice: Some(
                    "Não consegui consultar os documentos agora. A resposta não usa esses arquivos.".into(),
                ),
                ..Retrieval::empty()
            };
        }
    };
    let chunks = match state
        .store()
        .and_then(|store| Ok(store.list_ready_chunks(conversation_id)?))
    {
        Ok(chunks) => chunks,
        Err(_) => return Retrieval::empty(),
    };
    let pairs: Vec<(HitSource, Vec<f32>)> = chunks
        .into_iter()
        .filter(|chunk| chunk.embed_model == model && chunk.embedding.len() == query_vec.len())
        .map(|chunk| {
            (
                HitSource {
                    name: chunk.document_name,
                    ordinal: chunk.ordinal,
                    text: chunk.text,
                },
                chunk.embedding,
            )
        })
        .collect();
    let hits = top_k(&pairs, &query_vec, TOP_K, MIN_SCORE);
    if hits.is_empty() {
        return Retrieval {
            notice,
            ..Retrieval::empty()
        };
    }
    let prompt_hits: Vec<PromptHit> = hits
        .iter()
        .enumerate()
        .map(|(i, hit)| PromptHit {
            label: format!("D{}", i + 1),
            name: hit.item.name.clone(),
            chunk: u32::try_from(hit.item.ordinal.max(0)).unwrap_or(0) + 1,
            text: hit.item.text.clone(),
        })
        .collect();
    let citations = prompt_hits
        .iter()
        .enumerate()
        .map(|(i, hit)| DocumentCitation {
            index: (i + 1) as u32,
            name: hit.name.clone(),
            chunk: hit.chunk,
            excerpt: excerpt(&hit.text),
        })
        .collect();
    Retrieval {
        context: build_document_context(&prompt_hits),
        citations,
        notice,
        cancelled: false,
    }
}

fn unready_notice(docs: &[DocumentRecord]) -> Option<String> {
    let pending = docs.iter().any(|doc| {
        matches!(
            doc.status.as_str(),
            STATUS_WAITING | STATUS_INDEXING | STATUS_ERROR | STATUS_CANCELLED
        )
    });
    if pending {
        Some(
            "Há documentos nesta conversa que ainda não podem ser consultados (aguardando modelo, indexação em andamento, erro ou cancelamento). A resposta não usa esses arquivos."
                .into(),
        )
    } else {
        None
    }
}

fn excerpt(text: &str) -> String {
    let flat = text.split_whitespace().collect::<Vec<_>>().join(" ");
    let mut out: String = flat.chars().take(160).collect();
    if flat.chars().count() > 160 {
        out.push('…');
    }
    out
}

fn stage_one(
    state: &AppState,
    conversation_id: &str,
    src: &Path,
    status: &str,
) -> CmdResult<DocumentView> {
    if !src.is_absolute() {
        return Err(CommandError::invalid("Arquivo não encontrado."));
    }
    let kind = kind_from_path(src)
        .ok_or_else(|| CommandError::invalid("Use PDF, TXT, Markdown ou DOCX."))?;
    authorize_read(state, conversation_id, src)?;
    let id = uuid::Uuid::new_v4().to_string();
    let (path, size, name) = copy_capped(&state.paths.data_dir, &id, src)?;
    let record = match state.store()?.insert_document(NewDocument {
        id: id.clone(),
        conversation_id: conversation_id.to_string(),
        name: name.clone(),
        kind: kind.as_str().to_string(),
        path: path.display().to_string(),
        size,
        status: status.to_string(),
    }) {
        Ok(record) => record,
        Err(e) => {
            let _ = remove_owned_dir(&state.paths.data_dir, &path);
            return Err(e.into());
        }
    };
    tracing::info!(
        document_id = %record.id,
        kind = kind.as_str(),
        bytes = size,
        status,
        "staged conversation document"
    );
    Ok(view_of(&record))
}

fn authorize_read(state: &AppState, conversation_id: &str, path: &Path) -> CmdResult<()> {
    let name = path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| "arquivo".into());
    let safe_name = crate::attachments::sanitize_name(&name);
    let req = PermissionRequest {
        permission: Permission::FilesystemRead,
        conversation_id: Some(conversation_id.to_string()),
        target: path.display().to_string(),
    };
    let decision = {
        let mut engine = state
            .permissions
            .lock()
            .map_err(|_| CommandError::internal("permissions lock"))?;
        let decision = match engine.evaluate(&req) {
            Decision::Deny => Decision::Deny,
            Decision::Allow => Decision::Allow,
            Decision::Ask => {
                engine.grant(&req, GrantScope::Once).map_err(|_| {
                    CommandError::new(
                        "permission_denied",
                        "A leitura deste arquivo não foi autorizada.",
                    )
                })?;
                engine.evaluate(&req)
            }
        };
        if decision == Decision::Allow {
            engine.consume(&req);
        }
        decision
    };
    let allowed = decision == Decision::Allow;
    if let Ok(store) = state.store() {
        let _ = store.audit(
            "user",
            "filesystem.read",
            Some(&safe_name),
            if allowed { "allowed" } else { "denied" },
            Some("documento da conversa, diálogo nativo"),
        );
    }
    if allowed {
        Ok(())
    } else {
        Err(CommandError::new(
            "permission_denied",
            "A leitura de arquivos está bloqueada.",
        ))
    }
}

fn copy_capped(data_dir: &Path, id: &str, src: &Path) -> CmdResult<(PathBuf, u64, String)> {
    use std::io::Read;
    let display = src
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| "arquivo".into());
    let file = std::fs::File::open(src).map_err(|_| {
        CommandError::invalid(format!(
            "Arquivo não encontrado: {}",
            crate::attachments::sanitize_name(&display)
        ))
    })?;
    let meta = file.metadata()?;
    if !meta.is_file() {
        return Err(CommandError::invalid("Arquivo não encontrado."));
    }
    if meta.len() > MAX_FILE_BYTES {
        return Err(CommandError::invalid(format!(
            "{} é grande demais (máximo 50 MB).",
            crate::attachments::sanitize_name(&display)
        )));
    }
    let name = crate::attachments::sanitize_name(&display);
    let dir = data_dir.join("documents").join(id);
    std::fs::create_dir_all(&dir)?;
    let dest = dir.join(&name);
    let copied = std::fs::File::create(&dest)
        .and_then(|mut out| std::io::copy(&mut file.take(MAX_FILE_BYTES + 1), &mut out));
    match copied {
        Ok(n) if n <= MAX_FILE_BYTES => Ok((dest, n, name)),
        Ok(_) => {
            let _ = std::fs::remove_dir_all(&dir);
            Err(CommandError::invalid(format!(
                "{name} é grande demais (máximo 50 MB)."
            )))
        }
        Err(e) => {
            let _ = std::fs::remove_dir_all(&dir);
            Err(e.into())
        }
    }
}

fn delete_stored(state: &AppState, id: &str) -> CmdResult<()> {
    let path = state.store()?.delete_document(id)?;
    if let Some(path) = path {
        let _ = remove_owned_dir(&state.paths.data_dir, Path::new(&path));
    }
    Ok(())
}

fn remove_owned_dir(data_dir: &Path, file: &Path) -> bool {
    let Some(dir) = owned_document_dir(data_dir, file) else {
        return false;
    };
    std::fs::remove_dir_all(dir).is_ok()
}

fn owned_document_dir(data_dir: &Path, file: &Path) -> Option<PathBuf> {
    let root = data_dir.join("documents").canonicalize().ok()?;
    let file = file.canonicalize().ok()?;
    if !file.starts_with(&root) {
        return None;
    }
    let dir = file.parent()?.to_path_buf();
    if dir.starts_with(&root) && dir != root {
        Some(dir)
    } else {
        None
    }
}

fn cancel_job(state: &AppState, id: &str) -> bool {
    let Some((_, token)) = state
        .index_jobs
        .lock()
        .ok()
        .and_then(|mut jobs| jobs.remove(id))
    else {
        return false;
    };
    token.cancel();
    true
}

fn spawn_index(app: AppHandle, doc_id: String) {
    let (generation, token) = {
        let Some(state) = app.try_state::<AppState>() else {
            return;
        };
        let generation = state.index_seq.fetch_add(1, Ordering::Relaxed);
        let token = CancellationToken::new();
        if let Ok(mut jobs) = state.index_jobs.lock() {
            if let Some((_, previous)) = jobs.insert(doc_id.clone(), (generation, token.clone())) {
                previous.cancel();
            }
        }
        (generation, token)
    };
    tauri::async_runtime::spawn(async move {
        index_document(app, doc_id, generation, token).await;
    });
}

async fn index_document(
    app: AppHandle,
    doc_id: String,
    generation: u64,
    cancel: CancellationToken,
) {
    let Some(state) = app.try_state::<AppState>() else {
        return;
    };
    index_inner(&app, state.inner(), &doc_id, &cancel).await;
    if let Ok(mut jobs) = state.index_jobs.lock() {
        if jobs.get(&doc_id).is_some_and(|(gen, _)| *gen == generation) {
            jobs.remove(&doc_id);
        }
    };
}

async fn index_inner(app: &AppHandle, state: &AppState, doc_id: &str, cancel: &CancellationToken) {
    let doc = match state
        .store()
        .and_then(|store| Ok(store.get_document(doc_id)?))
    {
        Ok(doc) => doc,
        Err(_) => return,
    };
    if cancel.is_cancelled() {
        persist(
            state,
            app,
            doc_id,
            &blank_update(STATUS_CANCELLED, Some("Indexação cancelada.".into())),
        );
        return;
    }
    let path = PathBuf::from(&doc.path);
    if owned_document_dir(&state.paths.data_dir, &path).is_none() {
        persist(
            state,
            app,
            doc_id,
            &blank_update(
                STATUS_ERROR,
                Some("O arquivo copiado não está mais disponível.".into()),
            ),
        );
        return;
    }
    let extracted = match tokio::task::spawn_blocking(move || {
        extract_document(&path, ExtractLimits::default())
    })
    .await
    {
        Ok(Ok(text)) => text,
        Ok(Err(error)) => {
            persist(
                state,
                app,
                doc_id,
                &blank_update(STATUS_ERROR, Some(extract_message(&error).into())),
            );
            return;
        }
        Err(_) => {
            persist(
                state,
                app,
                doc_id,
                &blank_update(STATUS_ERROR, Some("Não foi possível ler o arquivo.".into())),
            );
            return;
        }
    };
    if cancel.is_cancelled() {
        persist(
            state,
            app,
            doc_id,
            &blank_update(STATUS_CANCELLED, Some("Indexação cancelada.".into())),
        );
        return;
    }
    let chunked = chunk_text(&extracted.text, ChunkOptions::default());
    if chunked.chunks.is_empty() {
        persist(
            state,
            app,
            doc_id,
            &blank_update(
                STATUS_ERROR,
                Some("Não encontrei texto útil neste arquivo.".into()),
            ),
        );
        return;
    }
    let Some(target) = select_embedder(state).await else {
        persist(state, app, doc_id, &blank_update(STATUS_WAITING, None));
        return;
    };
    let Ok(adapter) = state.adapter(target.runtime) else {
        persist(
            state,
            app,
            doc_id,
            &blank_update(
                STATUS_ERROR,
                Some("O motor de embeddings não está disponível.".into()),
            ),
        );
        return;
    };
    let total = chunked.chunks.len() as u32;
    let mut vectors: Vec<Vec<f32>> = Vec::with_capacity(chunked.chunks.len());
    for batch in chunked.chunks.chunks(EMBED_BATCH) {
        if cancel.is_cancelled() {
            persist(
                state,
                app,
                doc_id,
                &blank_update(STATUS_CANCELLED, Some("Indexação cancelada.".into())),
            );
            return;
        }
        emit_progress(app, &doc, vectors.len() as u32, total);
        let inputs: Vec<String> = batch.iter().map(|chunk| chunk.text.clone()).collect();
        match adapter.embed(&target.name, &inputs, cancel.clone()).await {
            Ok(batch_vectors) => vectors.extend(batch_vectors),
            Err(RuntimeError::Cancelled) => {
                persist(
                    state,
                    app,
                    doc_id,
                    &blank_update(STATUS_CANCELLED, Some("Indexação cancelada.".into())),
                );
                return;
            }
            Err(error) => {
                tracing::warn!(document_id = %doc_id, kind = embed_kind(&error), "document embedding failed");
                persist(
                    state,
                    app,
                    doc_id,
                    &blank_update(
                        STATUS_ERROR,
                        Some(
                            "O modelo de embeddings não respondeu. Confira se ele está instalado e tente de novo."
                                .into(),
                        ),
                    ),
                );
                return;
            }
        }
    }
    if vectors.len() != chunked.chunks.len() {
        persist(
            state,
            app,
            doc_id,
            &blank_update(
                STATUS_ERROR,
                Some("A indexação não terminou. Tente anexar o arquivo de novo.".into()),
            ),
        );
        return;
    }
    let dim = vectors.first().map(Vec::len).unwrap_or(0) as i64;
    let rows: Vec<(i64, String, Vec<f32>)> = chunked
        .chunks
        .iter()
        .zip(vectors.iter())
        .map(|(chunk, vector)| (i64::from(chunk.ordinal), chunk.text.clone(), vector.clone()))
        .collect();
    if let Err(error) = state.store().and_then(|store| {
        store.replace_chunks(doc_id, &doc.conversation_id, &rows)?;
        Ok(())
    }) {
        tracing::warn!(document_id = %doc_id, error = %error.message, "could not store chunks");
        persist(
            state,
            app,
            doc_id,
            &blank_update(
                STATUS_ERROR,
                Some("Não foi possível guardar o índice do documento.".into()),
            ),
        );
        return;
    }
    let truncated = extracted.truncated || chunked.truncated;
    persist(
        state,
        app,
        doc_id,
        &DocumentUpdate {
            status: STATUS_READY.into(),
            error: None,
            chunk_count: i64::try_from(rows.len()).unwrap_or(i64::MAX),
            embed_model: Some(target.name),
            embed_runtime: Some(target.runtime.to_string()),
            embed_dim: Some(dim),
            truncated,
        },
    );
    tracing::info!(document_id = %doc_id, chunks = rows.len(), "document indexed");
}

fn emit_progress(app: &AppHandle, doc: &DocumentRecord, current: u32, total: u32) {
    let mut view = view_of(doc);
    view.status = STATUS_INDEXING.into();
    view.progress_current = Some(current);
    view.progress_total = Some(total);
    emit_view(app, &view);
}

fn extract_message(error: &ExtractError) -> &'static str {
    match error {
        ExtractError::Unsupported => "Este tipo de arquivo não pode ser lido.",
        ExtractError::TooLarge => "O arquivo passa de 50 MB.",
        ExtractError::Io => "Não foi possível ler o arquivo.",
        ExtractError::Pdf => "Não foi possível ler o PDF.",
        ExtractError::Docx => "Não foi possível ler o documento do Word.",
        ExtractError::Empty => "Não encontrei texto neste arquivo.",
    }
}

fn embed_kind(error: &RuntimeError) -> &'static str {
    match error {
        RuntimeError::NotRunning => "not_running",
        RuntimeError::NotInstalled => "not_installed",
        RuntimeError::Cancelled => "cancelled",
        RuntimeError::ModelNotFound(_) => "model_not_found",
        _ => "failed",
    }
}

async fn select_embedder(state: &AppState) -> Option<EmbedTarget> {
    if !RuntimeAdapter::health_check(state.ollama.as_ref()).await {
        let _ = RuntimeAdapter::start(state.ollama.as_ref()).await;
    }
    let installed = state.installed_models().await;
    let mut best: Option<(u8, RuntimeKind, String)> = None;
    for item in installed {
        if !state
            .capabilities_of(&item.model.name)
            .contains(&Capability::Embeddings)
        {
            continue;
        }
        let Ok(adapter) = state.adapter(item.runtime) else {
            continue;
        };
        if !adapter.capabilities().can_embed {
            continue;
        }
        let quality = state
            .registry
            .read()
            .ok()
            .and_then(|registry| {
                registry
                    .match_install_ref(&item.model.name)
                    .map(|(model, _)| model.quality)
            })
            .unwrap_or(0);
        let replace = match &best {
            None => true,
            Some((prev_quality, prev_runtime, _)) => {
                quality > *prev_quality
                    || (quality == *prev_quality
                        && item.runtime == RuntimeKind::Ollama
                        && *prev_runtime != RuntimeKind::Ollama)
            }
        };
        if replace {
            best = Some((quality, item.runtime, item.model.name));
        }
    }
    best.map(|(_, runtime, name)| EmbedTarget { runtime, name })
}
