//! Tasks in the app: created from the chat ("me lembre amanhã às 9h de…")
//! or from the Tasks screen, run by a scheduler on time, delivered in the
//! conversation, as a desktop notification and on Telegram when the task
//! came from a Telegram or WhatsApp chat.

use crate::commands::chat::{orchestrate, ChatEvent};
use crate::error::{CmdResult, CommandError};
use crate::state::AppState;
use buro_conversations::{Message, MessageStatus, Role, Task};
use buro_tasks::{describe, next_run, parse, Parsed, Schedule, TaskKind};
use chrono::{DateTime, Local, Utc};
use serde::Serialize;
use std::collections::BTreeMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tauri::{AppHandle, Manager, State};

const TICK: Duration = Duration::from_secs(20);

/// One task with the model at a time. After the PC was off, every missed
/// task came due together and they all ran at once (6–8 answers fighting
/// for the GPU and swapping models under each other).
static MODEL_TASKS: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(1);
/// Tasks running or waiting for `MODEL_TASKS`. A slow run used to let the
/// next due run queue up behind it, without limit, and pausing or deleting
/// a task did not stop the runs already waiting.
static IN_FLIGHT: InFlight = InFlight::new();

struct InFlight {
    runs: Mutex<BTreeMap<String, Arc<AtomicBool>>>,
}

/// One run of a task; leaving the registry on drop covers every early return.
struct Claim<'a> {
    owner: &'a InFlight,
    id: String,
    cancelled: Arc<AtomicBool>,
}

impl InFlight {
    const fn new() -> Self {
        Self {
            runs: Mutex::new(BTreeMap::new()),
        }
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, BTreeMap<String, Arc<AtomicBool>>> {
        self.runs.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// `None` when the task already runs or waits.
    fn claim(&self, id: &str) -> Option<Claim<'_>> {
        let mut runs = self.lock();
        if runs.contains_key(id) {
            return None;
        }
        let cancelled = Arc::new(AtomicBool::new(false));
        runs.insert(id.to_string(), cancelled.clone());
        Some(Claim {
            owner: self,
            id: id.to_string(),
            cancelled,
        })
    }

    /// Paused or deleted: a run still waiting for its turn gives up.
    fn cancel(&self, id: &str) {
        if let Some(c) = self.lock().get(id) {
            c.store(true, Ordering::SeqCst);
        }
    }
}

impl Claim<'_> {
    fn is_cancelled(&self) -> bool {
        self.cancelled.load(Ordering::SeqCst)
    }
}

impl Drop for Claim<'_> {
    fn drop(&mut self) {
        self.owner.lock().remove(&self.id);
    }
}
/// Longest task sentence: it runs as a prompt every time the task fires.
const MAX_TASK_CHARS: usize = 2000;

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TaskView {
    #[serde(flatten)]
    pub task: Task,
    /// "todo dia às 08:00"
    pub when: String,
}

fn view(t: Task) -> TaskView {
    let when = serde_json::from_value::<Schedule>(t.schedule.clone())
        .map(|s| describe(&s))
        .unwrap_or_default();
    TaskView { task: t, when }
}

fn kind_str(k: TaskKind) -> &'static str {
    match k {
        TaskKind::Reminder => "reminder",
        TaskKind::Prompt => "prompt",
    }
}

fn title_of(body: &str) -> String {
    let mut c = body.chars();
    let first: String = c
        .next()
        .map(|f| f.to_uppercase().collect())
        .unwrap_or_default();
    let t: String = format!("{first}{}", c.as_str());
    if t.chars().count() > 60 {
        format!("{}…", t.chars().take(59).collect::<String>())
    } else {
        t
    }
}

fn friendly_next(at: Option<DateTime<Utc>>) -> String {
    at.map(|t| {
        let l = t.with_timezone(&Local);
        let today = Local::now().date_naive();
        let day = if l.date_naive() == today {
            "hoje".to_string()
        } else if l.date_naive() == today.succ_opt().unwrap_or(today) {
            "amanhã".to_string()
        } else {
            l.format("%d/%m").to_string()
        };
        format!("{day} às {}", l.format("%H:%M"))
    })
    .unwrap_or_else(|| "—".into())
}

/// Creates a task from text. `Err` with a user-facing hint when the text
/// is a task request without a time.
fn create(state: &AppState, text: &str, conversation_id: Option<&str>) -> CmdResult<Option<Task>> {
    match parse(text, Local::now()) {
        None => Ok(None),
        Some(Parsed::NeedsTime { kind, body }) => Err(CommandError::invalid(format!(
            "Quando devo {} \"{body}\"? Diga, por exemplo: \"me lembre amanhã às 9h de {body}\" ou \"todo dia às 8h…\".",
            if kind == TaskKind::Reminder { "lembrar você de" } else { "fazer" }
        ))),
        Some(Parsed::Task(d)) => {
            let next = next_run(&d.schedule, Local::now() - chrono::Duration::seconds(1))
                .map(|t| t.with_timezone(&Utc));
            let schedule = serde_json::to_value(d.schedule)?;
            let t = state.store()?.add_task(
                &title_of(&d.body),
                &d.body,
                kind_str(d.kind),
                &schedule,
                next,
                conversation_id,
            )?;
            if let Ok(store) = state.store() {
                let _ = store.audit("user", "task.create", Some(&t.title), "allowed", None);
            }
            Ok(Some(t))
        }
    }
}

/// Chat hook: a message that asks for a task becomes one, with no model
/// involved. Returns the notice to show, or `None` when it is not a task.
pub fn handle_chat(
    state: &AppState,
    conversation_id: &str,
    text: &str,
) -> CmdResult<Option<Message>> {
    // A long message is a document, not a task ("…amanhã às 9h…" inside it).
    if text.chars().count() > MAX_TASK_CHARS {
        return Ok(None);
    }
    let (content, meta) = match create(state, text, Some(conversation_id)) {
        Ok(None) => return Ok(None),
        Ok(Some(t)) => {
            let v = view(t);
            (
                format!(
                    "{}: **{}** — {}. Próxima vez: **{}**. Veja e edite em **Tarefas**, na barra lateral.",
                    if v.task.kind == "reminder" { "Lembrete criado" } else { "Tarefa criada" },
                    v.task.body,
                    v.when,
                    friendly_next(v.task.next_run)
                ),
                Some(serde_json::json!({ "type": "task", "taskId": v.task.id })),
            )
        }
        Err(e) => (e.message, None),
    };
    let store = state.store()?;
    Ok(Some(store.add_message_with_meta(
        conversation_id,
        Role::Notice,
        &content,
        MessageStatus::Complete,
        meta,
    )?))
}

fn notify(app: &AppHandle, title: &str, body: &str) {
    use tauri_plugin_notification::NotificationExt;
    let body: String = body.chars().take(180).collect();
    if let Err(e) = app.notification().builder().title(title).body(body).show() {
        tracing::debug!(error = %e, "notification failed");
    }
}

/// Scheduler loop: runs due tasks every few seconds.
pub async fn worker(app: AppHandle) {
    // Background housekeeping that needs the store, once per start.
    crate::attachments::sweep_on_start(&app.state::<AppState>());
    loop {
        tokio::time::sleep(TICK).await;
        let due = {
            let state = app.state::<AppState>();
            state.store().and_then(|s| Ok(s.due_tasks(Utc::now())?))
        };
        match due {
            Ok(list) => {
                for t in list {
                    // Still running from last time: the next tick retries.
                    let Some(claim) = IN_FLIGHT.claim(&t.id) else {
                        continue;
                    };
                    let app = app.clone();
                    tauri::async_runtime::spawn(async move { run(app, t, claim).await });
                }
            }
            Err(e) => tracing::warn!(error = %e.message, "could not read due tasks"),
        }
    }
}

async fn run(app: AppHandle, task: Task, claim: Claim<'static>) {
    let state = app.state::<AppState>();
    // Book the next run first so a slow task never runs twice.
    let next = serde_json::from_value::<Schedule>(task.schedule.clone())
        .ok()
        .and_then(|s| next_run(&s, Local::now()))
        .map(|t| t.with_timezone(&Utc));
    if let Ok(store) = state.store() {
        let _ = store.finish_task_run(&task.id, "executando", next);
    }
    let conversation_id = match task
        .conversation_id
        .clone()
        .filter(|id| state.store().is_ok_and(|s| s.get_conversation(id).is_ok()))
    {
        Some(id) => id,
        None => match state
            .store()
            .and_then(|s| Ok(s.create_conversation("Tarefas")?))
        {
            Ok(c) => {
                if let Ok(s) = state.store() {
                    let _ = s.set_task_conversation(&task.id, &c.id);
                }
                c.id
            }
            Err(e) => {
                tracing::error!(error = %e.message, "task: no conversation");
                return;
            }
        },
    };
    tracing::info!(task = %task.id, kind = %task.kind, "running task");

    let status = if task.kind == "reminder" {
        let text = format!("⏰ **Lembrete:** {}", task.body);
        if let Ok(m) = state.store().and_then(|s| {
            Ok(s.add_message_with_meta(
                &conversation_id,
                Role::Notice,
                &text,
                MessageStatus::Complete,
                Some(serde_json::json!({ "type": "task", "taskId": task.id })),
            )?)
        }) {
            crate::image::emit_everywhere(&app, &conversation_id, ChatEvent::Notice { message: m });
        }
        notify(&app, "Lembrete do BURO", &task.body);
        let reminder = format!("⏰ Lembrete: {}", task.body);
        crate::telegram::send_to_conversation(&app, &conversation_id, &reminder).await;
        crate::whatsapp::send_to_conversation(&app, &conversation_id, &reminder).await;
        "ok"
    } else {
        // Booked above, so waiting here never runs it twice.
        let Ok(_turn) = MODEL_TASKS.acquire().await else {
            return;
        };
        if claim.is_cancelled() {
            if let Ok(store) = state.store() {
                let _ = store.finish_task_status(&task.id, "cancelada");
            }
            return;
        }
        let user = match state.store().and_then(|s| {
            Ok(s.add_message(
                &conversation_id,
                Role::User,
                &task.body,
                MessageStatus::Complete,
            )?)
        }) {
            Ok(m) => m,
            Err(e) => {
                tracing::error!(error = %e.message, "task: could not add message");
                return;
            }
        };
        let app_for_emit = app.clone();
        let cid = conversation_id.clone();
        let answer = std::sync::Mutex::new(None::<String>);
        let send = |ev: ChatEvent| {
            if let ChatEvent::Finished { message } = &ev {
                if let Ok(mut a) = answer.lock() {
                    *a = Some(crate::commands::chat::strip_thinking(&message.content));
                }
            }
            crate::image::emit_global(&app_for_emit, &cid, ev);
        };
        let res = orchestrate(&app, &state, conversation_id.clone(), user, None, &send).await;
        let text = answer
            .lock()
            .ok()
            .and_then(|a| a.clone())
            .unwrap_or_default();
        match res {
            Ok(()) => {
                notify(
                    &app,
                    &format!("Tarefa concluída: {}", task.title),
                    if text.is_empty() {
                        "Veja o resultado no BURO."
                    } else {
                        &text
                    },
                );
                if !text.is_empty() {
                    crate::telegram::send_to_conversation(&app, &conversation_id, &text).await;
                    crate::whatsapp::send_to_conversation(&app, &conversation_id, &text).await;
                }
                "ok"
            }
            Err(e) => {
                notify(&app, &format!("Tarefa falhou: {}", task.title), &e.message);
                "erro"
            }
        }
    };
    if let Ok(store) = state.store() {
        let _ = store.finish_task_status(&task.id, status);
        let _ = store.audit("agent", "task.run", Some(&task.title), status, None);
    };
}

#[tauri::command]
pub fn list_tasks(state: State<'_, AppState>) -> CmdResult<Vec<TaskView>> {
    Ok(state.store()?.list_tasks()?.into_iter().map(view).collect())
}

/// Creates a task from a sentence typed in the Tasks screen.
#[tauri::command]
pub fn create_task(state: State<'_, AppState>, text: String) -> CmdResult<TaskView> {
    if text.trim().chars().count() > MAX_TASK_CHARS {
        return Err(CommandError::invalid(format!(
            "Uma tarefa tem até {MAX_TASK_CHARS} caracteres. Descreva em poucas frases o que fazer e quando."
        )));
    }
    match create(&state, text.trim(), None)? {
        Some(t) => Ok(view(t)),
        None => Err(CommandError::invalid(
            "Não entendi quando. Exemplos: \"me lembre amanhã às 9h de pagar a conta\", \"todo dia às 8h me dê as notícias\", \"a cada 2 horas me lembre de beber água\".",
        )),
    }
}

#[tauri::command]
pub fn set_task_enabled(
    state: State<'_, AppState>,
    id: String,
    enabled: bool,
) -> CmdResult<Vec<TaskView>> {
    let store = state.store()?;
    let t = store.get_task(&id)?;
    let next = if enabled {
        let n = serde_json::from_value::<Schedule>(t.schedule)
            .ok()
            .and_then(|s| next_run(&s, Local::now()))
            .map(|x| x.with_timezone(&Utc));
        if n.is_none() {
            return Err(CommandError::invalid(
                "Esse horário já passou. Crie a tarefa de novo com um novo horário.",
            ));
        }
        n
    } else {
        None
    };
    store.set_task_enabled(&id, enabled, next)?;
    if !enabled {
        IN_FLIGHT.cancel(&id);
    }
    Ok(store.list_tasks()?.into_iter().map(view).collect())
}

#[tauri::command]
pub fn delete_task(state: State<'_, AppState>, id: String) -> CmdResult<Vec<TaskView>> {
    let store = state.store()?;
    store.delete_task(&id)?;
    IN_FLIGHT.cancel(&id);
    Ok(store.list_tasks()?.into_iter().map(view).collect())
}

#[tauri::command]
pub fn run_task_now(app: AppHandle, state: State<'_, AppState>, id: String) -> CmdResult<()> {
    let t = state.store()?.get_task(&id)?;
    let Some(claim) = IN_FLIGHT.claim(&id) else {
        return Err(CommandError::invalid("Essa tarefa já está rodando."));
    };
    tauri::async_runtime::spawn(async move { run(app, t, claim).await });
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn titles() {
        assert_eq!(title_of("pagar a conta"), "Pagar a conta");
        assert_eq!(title_of(&"x".repeat(80)).chars().count(), 60);
    }

    #[test]
    fn a_task_runs_once_at_a_time_and_can_be_cancelled() {
        let reg = InFlight::new();
        let first = reg.claim("t1").expect("free");
        assert!(
            reg.claim("t1").is_none(),
            "second run while the first waits"
        );
        assert!(reg.claim("t2").is_some(), "other tasks are independent");
        assert!(!first.is_cancelled());
        reg.cancel("t1");
        assert!(first.is_cancelled());
        drop(first);
        let again = reg.claim("t1").expect("released on drop");
        assert!(!again.is_cancelled(), "a new run starts clean");
    }
}
