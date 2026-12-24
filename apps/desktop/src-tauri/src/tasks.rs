//! Tasks in the app: created from the chat ("me lembre amanhã às 9h de…")
//! or from the Tasks screen, run by a scheduler on time, delivered in the
//! conversation, as a desktop notification and on Telegram when the task
//! came from a Telegram or WhatsApp chat.

use crate::commands::chat::{orchestrate, ChatEvent};
use crate::error::{CmdResult, CommandError};
use crate::state::AppState;
use crate::turn::{begin_if_idle, busy};
use buro_conversations::{Message, MessageStatus, Role, StoreError, Task, TASK_CANCELLED};
use buro_tasks::{describe, next_run, parse, Parsed, Schedule, TaskKind};
use chrono::{DateTime, Local, Utc};
use serde::Serialize;
use std::collections::BTreeMap;
use std::sync::atomic::Ordering;
use std::sync::Mutex;
use std::time::{Duration, Instant};
use tauri::{AppHandle, Manager, State};
use tokio_util::sync::CancellationToken;

const TICK: Duration = Duration::from_secs(20);
/// Longest wait for the task's conversation to finish what it is doing.
const BUSY_LIMIT: Duration = Duration::from_secs(30 * 60);
const BUSY_POLL: Duration = Duration::from_secs(3);
/// How often a cancelled run is told to stop: a turn has several stages,
/// each with its own token, and none between them.
const STOP_POLL: Duration = Duration::from_millis(250);

/// How a run ended (`last_status`, next to the ones of the store).
const DONE: &str = "ok";
const FAILED: &str = "erro";

/// One task with the model at a time. After the PC was off, every missed
/// task came due together and they all ran at once (6–8 answers fighting
/// for the GPU and swapping models under each other).
static MODEL_TASKS: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(1);
/// Tasks running or waiting for `MODEL_TASKS`. A slow run used to let the
/// next due run queue up behind it, without limit. Pausing or deleting a
/// task stops its run, waiting or working.
static IN_FLIGHT: InFlight = InFlight::new();

struct InFlight {
    runs: Mutex<BTreeMap<String, CancellationToken>>,
}

/// One run of a task; leaving the registry on drop covers every early return.
struct Claim<'a> {
    owner: &'a InFlight,
    id: String,
    cancelled: CancellationToken,
}

impl InFlight {
    const fn new() -> Self {
        Self {
            runs: Mutex::new(BTreeMap::new()),
        }
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, BTreeMap<String, CancellationToken>> {
        self.runs.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// `None` when the task already runs or waits.
    fn claim(&self, id: &str) -> Option<Claim<'_>> {
        let mut runs = self.lock();
        if runs.contains_key(id) {
            return None;
        }
        let cancelled = CancellationToken::new();
        runs.insert(id.to_string(), cancelled.clone());
        Some(Claim {
            owner: self,
            id: id.to_string(),
            cancelled,
        })
    }

    /// Paused or deleted: the run gives up, waiting or already working.
    fn cancel(&self, id: &str) {
        if let Some(c) = self.lock().get(id) {
            c.cancel();
        }
    }
}

impl Claim<'_> {
    fn is_cancelled(&self) -> bool {
        self.cancelled.is_cancelled()
    }
}

impl Drop for Claim<'_> {
    fn drop(&mut self) {
        self.owner.lock().remove(&self.id);
    }
}

/// A task is running or waiting for its turn.
pub(crate) fn running() -> bool {
    !IN_FLIGHT.lock().is_empty()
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

pub(crate) fn notify(app: &AppHandle, title: &str, body: &str) {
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
                    match book(&app.state::<AppState>(), &t) {
                        Ok(true) => {
                            let app = app.clone();
                            tauri::async_runtime::spawn(run(app, t, claim));
                        }
                        // Paused or deleted since the list was read.
                        Ok(false) => {}
                        // Still due: the next tick retries.
                        Err(e) => tracing::warn!(error = %e.message, "could not book a task"),
                    }
                }
            }
            Err(e) => tracing::warn!(error = %e.message, "could not read due tasks"),
        }
    }
}

/// Books the next run first, so a slow task never runs twice.
fn book(state: &AppState, task: &Task) -> CmdResult<bool> {
    let next = serde_json::from_value::<Schedule>(task.schedule.clone())
        .ok()
        .and_then(|s| next_run(&s, Local::now()))
        .map(|t| t.with_timezone(&Utc));
    Ok(state.store()?.book_task_run(task, next)?)
}

/// One booked run. Whatever happens inside, it ends with a final status,
/// unless BURO closes in the middle (see [`finish`]).
async fn run(app: AppHandle, task: Task, claim: Claim<'static>) {
    let state = app.state::<AppState>();
    tracing::info!(task = %task.id, kind = %task.kind, "running task");
    let result = if task.kind == "reminder" {
        remind(&app, &state, &task).await
    } else {
        work(&app, &state, &task, &claim).await
    };
    if let Some(why) = finish(&state, &task, claim.is_cancelled(), result) {
        notify(&app, &format!("Tarefa falhou: {}", task.title), &why);
    }
}

/// Saves how a run ended and returns why it failed, if it did. BURO closing
/// stops the engine under the run, which then looks like a failure or a stop:
/// nothing is saved, so the next start finds it still running and marks it as
/// interrupted.
fn finish(
    state: &AppState,
    task: &Task,
    cancelled: bool,
    result: CmdResult<&'static str>,
) -> Option<String> {
    let (status, failure) = match result {
        _ if cancelled => (TASK_CANCELLED, None),
        Ok(DONE) => (DONE, None),
        _ if state.closing.load(Ordering::SeqCst) => return None,
        Ok(status) => (status, None),
        Err(e) => {
            tracing::error!(task = %task.id, code = e.code, "task failed");
            (FAILED, Some(e.message))
        }
    };
    match state.store() {
        Ok(store) => {
            if let Err(e) = store.finish_task_status(&task.id, status) {
                tracing::error!(error = %e, "could not save how the task ended");
            }
            let _ = store.audit("agent", "task.run", Some(&task.title), status, None);
        }
        Err(e) => tracing::error!(error = %e.message, "could not save how the task ended"),
    };
    failure
}

/// The conversation the task belongs to; a new one when it has none (made in
/// the Tasks screen) or the person deleted it.
fn home_of(state: &AppState, task: &Task) -> CmdResult<String> {
    let store = state.store()?;
    // Read again: an earlier step may have given it a conversation.
    let task = match store.get_task(&task.id) {
        Ok(t) => t,
        Err(StoreError::NotFound(_)) => task.clone(),
        Err(e) => return Err(e.into()),
    };
    if let Some(id) = task.conversation_id {
        match store.get_conversation(&id) {
            Ok(_) => return Ok(id),
            Err(StoreError::NotFound(_)) => {}
            Err(e) => return Err(e.into()),
        }
    }
    let c = store.create_conversation("Tarefas")?;
    store.set_task_conversation(&task.id, &c.id)?;
    Ok(c.id)
}

async fn remind(app: &AppHandle, state: &AppState, task: &Task) -> CmdResult<&'static str> {
    let conversation_id = home_of(state, task)?;
    state.store()?.start_task_run(&task.id)?;
    let text = format!("⏰ **Lembrete:** {}", task.body);
    let added = state.store().and_then(|s| {
        Ok(s.add_message_with_meta(
            &conversation_id,
            Role::Notice,
            &text,
            MessageStatus::Complete,
            Some(serde_json::json!({ "type": "task", "taskId": task.id })),
        )?)
    });
    match added {
        Ok(m) => {
            crate::image::emit_everywhere(app, &conversation_id, ChatEvent::Notice { message: m });
        }
        // The notification below still reminds the person.
        Err(e) => tracing::warn!(error = %e.message, "reminder not saved in the conversation"),
    }
    notify(app, "Lembrete do BURO", &task.body);
    let reminder = format!("⏰ Lembrete: {}", task.body);
    crate::telegram::send_to_conversation(app, &conversation_id, &reminder).await;
    crate::whatsapp::send_to_conversation(app, &conversation_id, &reminder).await;
    Ok(DONE)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Waited {
    Free,
    StillBusy,
    Cancelled,
}

/// Waits until `busy` is false, the deadline passes or the run is cancelled.
async fn wait_until_free(
    busy: impl Fn() -> bool,
    cancelled: &CancellationToken,
    deadline: Instant,
    poll: Duration,
) -> Waited {
    loop {
        if cancelled.is_cancelled() {
            return Waited::Cancelled;
        }
        if !busy() {
            return Waited::Free;
        }
        if Instant::now() >= deadline {
            return Waited::StillBusy;
        }
        tokio::select! {
            () = cancelled.cancelled() => return Waited::Cancelled,
            () = tokio::time::sleep(poll) => {}
        }
    }
}

/// A "Tarefas" conversation for a run whose own one stayed busy. It follows
/// the same rules as `home`: "só local" above all, since the task may repeat
/// what was said there, and the project folder the work needs.
fn fallback_conversation(state: &AppState, task: &Task, home: &str) -> CmdResult<String> {
    let store = state.store()?;
    let c = store.create_conversation("Tarefas")?;
    if store.local_only(home)? {
        store.set_local_only(&c.id, true)?;
    }
    if let Some(folder) = store.project_folder(home)? {
        store.set_project_folder(&c.id, Some(&folder))?;
    }
    store.set_team(&c.id, &store.team(home)?)?;
    let controls = crate::model_controls::key(home);
    if let Some(v) = store.get_setting::<serde_json::Value>(&controls)? {
        store.set_setting(&crate::model_controls::key(&c.id), &v)?;
    }
    store.add_message_with_meta(
        &c.id,
        Role::Notice,
        "A conversa desta tarefa continuou ocupada, então a tarefa rodou aqui.",
        MessageStatus::Complete,
        Some(serde_json::json!({ "type": "task", "taskId": task.id })),
    )?;
    Ok(c.id)
}

/// Stops the turn that answers `user_message_id`. When the person already
/// asked something newer there, the turn going on is theirs: left alone.
fn stop_turn(state: &AppState, conversation_id: &str, user_message_id: &str) {
    let ours = state
        .store()
        .and_then(|s| Ok(s.list_messages(conversation_id)?))
        .is_ok_and(|m| {
            m.iter()
                .rfind(|m| m.role == Role::User)
                .is_some_and(|m| m.id == user_message_id)
        });
    if !ours {
        return;
    }
    if let Ok(g) = state.generations.lock() {
        if let Some(token) = g.get(conversation_id) {
            token.cancel();
        }
    }
}

/// Runs `turn` to its end, calling `stop` again and again once the task is
/// cancelled. The turn is never dropped half way: it closes its own message.
async fn until_done<T>(
    turn: impl std::future::Future<Output = T>,
    cancelled: &CancellationToken,
    stop: impl Fn(),
) -> T {
    tokio::pin!(turn);
    loop {
        let stopping = cancelled.is_cancelled();
        if stopping {
            stop();
        }
        tokio::select! {
            out = &mut turn => return out,
            () = cancelled.cancelled(), if !stopping => {}
            () = tokio::time::sleep(STOP_POLL), if stopping => {}
        }
    }
}

/// How the turn of a task ended. `orchestrate` returns `Ok` also when the
/// answer failed or was stopped, and says so only in its events.
#[derive(Debug, PartialEq, Eq)]
enum TurnEnd {
    Answered(String),
    Stopped,
    Failed(String),
}

fn turn_end(ev: &ChatEvent) -> Option<TurnEnd> {
    match ev {
        ChatEvent::Finished { message } if message.status == MessageStatus::Cancelled => {
            Some(TurnEnd::Stopped)
        }
        ChatEvent::Finished { message } => Some(TurnEnd::Answered(
            crate::telegram::reply_text(message).unwrap_or_default(),
        )),
        ChatEvent::Failed { error, .. } => Some(TurnEnd::Failed(error.clone())),
        _ => None,
    }
}

/// The answer of a run's turn (empty when it only left notices, such as a
/// card waiting for a click), or `None` when it was stopped: by "Parar", by
/// something newer the person sent there, or by deleting the conversation. A
/// turn cannot save its answer in one that is gone and ends as a failure, but
/// there is nothing to warn about: the person did it.
fn turn_result(
    state: &AppState,
    conversation_id: &str,
    turn: CmdResult<()>,
    end: Option<TurnEnd>,
) -> CmdResult<Option<String>> {
    let failure = match (turn, end) {
        (Ok(()), Some(TurnEnd::Answered(text))) => return Ok(Some(text)),
        (Ok(()), Some(TurnEnd::Stopped)) => return Ok(None),
        (Ok(()), None) => return Ok(Some(String::new())),
        (Ok(()), Some(TurnEnd::Failed(why))) => CommandError::new("turn_failed", why),
        (Err(e), _) => e,
    };
    let deleted = matches!(
        state.store()?.get_conversation(conversation_id),
        Err(StoreError::NotFound(_))
    );
    if deleted {
        Ok(None)
    } else {
        Err(failure)
    }
}

/// The task's request, answered by the model in its conversation.
async fn work(
    app: &AppHandle,
    state: &AppState,
    task: &Task,
    claim: &Claim<'_>,
) -> CmdResult<&'static str> {
    let deadline = Instant::now() + BUSY_LIMIT;
    // "Na fila" until both the conversation and the model are free.
    let (home, mark, _model) = loop {
        let home = home_of(state, task)?;
        let waited =
            wait_until_free(|| busy(state, &home), &claim.cancelled, deadline, BUSY_POLL).await;
        if waited == Waited::Cancelled {
            return Ok(TASK_CANCELLED);
        }
        let turn = tokio::select! {
            () = claim.cancelled.cancelled() => return Ok(TASK_CANCELLED),
            turn = MODEL_TASKS.acquire() => {
                turn.map_err(|e| CommandError::internal(e.to_string()))?
            }
        };
        // BURO closing ended what was in the way. Nothing was done here yet:
        // the run stays "na fila" (see [`finish`]) and starts over later.
        if state.closing.load(Ordering::SeqCst) {
            return Ok(TASK_CANCELLED);
        }
        // The person may have asked something there, or deleted it, while
        // another task was using the model.
        if state.store()?.get_conversation(&home).is_err() {
            continue;
        }
        let mark = begin_if_idle(state, &home);
        if mark.is_none() && waited == Waited::Free {
            continue;
        }
        break (home, mark, turn);
    };
    let conversation_id = if mark.is_some() {
        home.clone()
    } else {
        // A WhatsApp contact's conversation is limited on purpose; another
        // one would run the same text with the owner's tools.
        if crate::whatsapp::is_guest(state, &home) {
            return Err(CommandError::new(
                "busy",
                "A conversa desta tarefa continuou ocupada. Use Rodar agora quando ela terminar.",
            ));
        }
        fallback_conversation(state, task, &home)?
    };

    let user = {
        let store = state.store()?;
        store.start_task_run(&task.id)?;
        store.add_message(
            &conversation_id,
            Role::User,
            &task.body,
            MessageStatus::Complete,
        )?
    };
    let user_id = user.id.clone();
    let ended = Mutex::new(None::<TurnEnd>);
    let (app_for_emit, cid_for_emit) = (app.clone(), conversation_id.clone());
    let events = crate::delta_batch::DeltaBatcher::new(move |ev| {
        crate::image::emit_global(&app_for_emit, &cid_for_emit, ev)
    });
    let send = |ev: ChatEvent| {
        if let Some(end) = turn_end(&ev) {
            if let Ok(mut e) = ended.lock() {
                *e = Some(end);
            }
        }
        events.send(ev);
    };
    let turn = until_done(
        orchestrate(app, state, conversation_id.clone(), user, None, &send),
        &claim.cancelled,
        || stop_turn(state, &conversation_id, &user_id),
    )
    .await;
    // The last text goes before what is told below.
    drop(events);
    drop(mark);
    if claim.is_cancelled() {
        return Ok(TASK_CANCELLED);
    }
    let end = ended.lock().ok().and_then(|mut e| e.take());
    let Some(text) = turn_result(state, &conversation_id, turn, end)? else {
        return Ok(TASK_CANCELLED);
    };
    notify(
        app,
        &format!("Tarefa concluída: {}", task.title),
        if text.is_empty() {
            "Veja o resultado no BURO."
        } else {
            &text
        },
    );
    if !text.is_empty() {
        // Telegram and WhatsApp know the chat by the task's own conversation.
        crate::telegram::send_to_conversation(app, &home, &text).await;
        crate::whatsapp::send_to_conversation(app, &home, &text).await;
    }
    Ok(DONE)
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
    let Some(claim) = IN_FLIGHT.claim(&id) else {
        return Err(CommandError::invalid("Essa tarefa já está rodando."));
    };
    let t = state.store()?.get_task(&id)?;
    if !book(&state, &t)? {
        return Err(CommandError::invalid(
            "Essa tarefa mudou agora mesmo. Tente de novo.",
        ));
    }
    tauri::async_runtime::spawn(run(app, t, claim));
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

    fn state(dir: &std::path::Path) -> AppState {
        let paths = crate::state::AppPaths {
            db_path: dir.join("buro.db"),
            registry_cache: dir.join("registry.json"),
            log_dir: dir.join("logs"),
            data_dir: dir.to_path_buf(),
        };
        let (tx, _rx) = tokio::sync::mpsc::unbounded_channel();
        AppState::new(
            paths,
            buro_conversations::Store::open_in_memory().unwrap(),
            buro_model_registry::ModelRegistry::load(None).unwrap(),
            tx,
        )
    }

    fn soon() -> Instant {
        Instant::now() + Duration::from_secs(30)
    }

    const FAST: Duration = Duration::from_millis(5);

    #[tokio::test]
    async fn a_busy_conversation_delays_the_task_and_is_not_cancelled() {
        let dir = tempfile::tempdir().unwrap();
        let state = state(dir.path());
        let c = state.store().unwrap().create_conversation("c").unwrap();
        assert!(!busy(&state, &c.id));
        let run = CancellationToken::new();

        // An answer being written, seen by its token.
        let answer = CancellationToken::new();
        state
            .generations
            .lock()
            .unwrap()
            .insert(c.id.clone(), answer.clone());
        let past = Instant::now();
        let waited = wait_until_free(|| busy(&state, &c.id), &run, past, FAST).await;
        assert_eq!(waited, Waited::StillBusy);
        let (waited, ()) = tokio::join!(
            wait_until_free(|| busy(&state, &c.id), &run, soon(), FAST),
            async {
                tokio::time::sleep(FAST * 4).await;
                assert!(!answer.is_cancelled(), "the person's answer goes on");
                state.generations.lock().unwrap().clear();
            }
        );
        assert_eq!(waited, Waited::Free);
        assert!(!answer.is_cancelled());

        // An image still being made has no token, only its card.
        let card = state
            .store()
            .unwrap()
            .add_message_with_meta(
                &c.id,
                Role::Assistant,
                "",
                MessageStatus::Complete,
                Some(serde_json::json!({"type": "image", "status": "generating"})),
            )
            .unwrap();
        assert!(busy(&state, &c.id));
        state
            .store()
            .unwrap()
            .set_message_meta(
                &card.id,
                &serde_json::json!({"type": "image", "status": "done"}),
            )
            .unwrap();
        assert!(!busy(&state, &c.id));
    }

    #[tokio::test]
    async fn a_turn_still_being_prepared_delays_the_task() {
        let dir = tempfile::tempdir().unwrap();
        let state = state(dir.path());
        let c = state.store().unwrap().create_conversation("c").unwrap();
        // A team dividing the request: no token and no message yet.
        let planning = crate::turn::mark(&state, &c.id);
        assert!(busy(&state, &c.id));
        let run = CancellationToken::new();
        let (waited, ()) = tokio::join!(
            wait_until_free(|| busy(&state, &c.id), &run, soon(), FAST),
            async {
                tokio::time::sleep(FAST * 4).await;
                drop(planning);
            }
        );
        assert_eq!(waited, Waited::Free);
        // The task that starts keeps the next one out.
        let task = begin_if_idle(&state, &c.id).expect("free");
        assert!(begin_if_idle(&state, &c.id).is_none());
        drop(task);
        assert!(!busy(&state, &c.id));
    }

    #[test]
    fn a_run_cut_by_closing_is_left_for_the_next_start() {
        let dir = tempfile::tempdir().unwrap();
        let state = state(dir.path());
        let task = task_in(&state, None);
        state.store().unwrap().start_task_run(&task.id).unwrap();
        let status = || {
            let saved = state.store().unwrap().get_task(&task.id).unwrap();
            saved.last_status.unwrap()
        };
        let stopped = || Err(CommandError::new("turn_failed", "O motor de IA parou"));
        state.closing.store(true, Ordering::SeqCst);
        for cut in [stopped(), Ok(TASK_CANCELLED)] {
            assert_eq!(finish(&state, &task, false, cut), None, "no notification");
            assert_eq!(status(), buro_conversations::TASK_RUNNING);
        }
        // It ended while the conversation was being saved: done is done.
        assert_eq!(finish(&state, &task, false, Ok(DONE)), None);
        assert_eq!(status(), DONE);
        state.closing.store(false, Ordering::SeqCst);
        let why = finish(&state, &task, false, stopped());
        assert_eq!(why.as_deref(), Some("O motor de IA parou"));
        assert_eq!(status(), FAILED);
    }

    #[test]
    fn a_run_still_waiting_when_buro_closes_starts_over() {
        let dir = tempfile::tempdir().unwrap();
        let state = state(dir.path());
        let task = task_in(&state, None);
        assert!(book(&state, &task).unwrap());
        state.closing.store(true, Ordering::SeqCst);
        assert_eq!(finish(&state, &task, false, Ok(TASK_CANCELLED)), None);
        let store = state.store().unwrap();
        assert!(store.due_tasks(Utc::now()).unwrap().is_empty());
        store.recover_tasks().unwrap();
        assert_eq!(store.due_tasks(Utc::now()).unwrap()[0].id, task.id);
    }

    #[test]
    fn deleting_the_conversation_stops_its_task_without_a_failure() {
        let dir = tempfile::tempdir().unwrap();
        let state = state(dir.path());
        let c = state.store().unwrap().create_conversation("c").unwrap();
        // The answer cannot be saved in a conversation that is gone.
        let refused = || {
            Err(CommandError::new(
                "storage",
                "FOREIGN KEY constraint failed",
            ))
        };
        let failed = || Some(TurnEnd::Failed("O motor de IA parou".into()));
        assert!(turn_result(&state, &c.id, refused(), None).is_err());
        assert!(turn_result(&state, &c.id, Ok(()), failed()).is_err());
        state.store().unwrap().delete_conversation(&c.id).unwrap();
        assert_eq!(
            turn_result(&state, &c.id, refused(), None).unwrap(),
            None,
            "a stop, as the person asked"
        );
        assert_eq!(turn_result(&state, &c.id, Ok(()), failed()).unwrap(), None);
    }

    #[tokio::test]
    async fn pausing_ends_the_wait_and_the_run() {
        let run = CancellationToken::new();
        let (waited, ()) = tokio::join!(
            wait_until_free(|| true, &run, soon(), Duration::from_secs(60)),
            async {
                tokio::time::sleep(FAST).await;
                run.cancel();
            }
        );
        assert_eq!(waited, Waited::Cancelled);

        // The turn registers its token only after a while (a new stage).
        let run = CancellationToken::new();
        let stage: Mutex<Option<CancellationToken>> = Mutex::new(None);
        let turn = async {
            run.cancel();
            tokio::time::sleep(STOP_POLL * 2).await;
            let token = CancellationToken::new();
            *stage.lock().unwrap() = Some(token.clone());
            token.cancelled().await;
            "closed its message"
        };
        let out = until_done(turn, &run, || {
            if let Some(t) = stage.lock().unwrap().as_ref() {
                t.cancel();
            }
        });
        let out = tokio::time::timeout(Duration::from_secs(20), out).await;
        assert_eq!(out.expect("stopped"), "closed its message");
    }

    #[test]
    fn pausing_never_stops_a_newer_turn_of_the_person() {
        let dir = tempfile::tempdir().unwrap();
        let state = state(dir.path());
        let ask = |cid: &str, text: &str| {
            state
                .store()
                .unwrap()
                .add_message(cid, Role::User, text, MessageStatus::Complete)
                .unwrap()
                .id
        };
        let c = state.store().unwrap().create_conversation("c").unwrap();
        let task = ask(&c.id, "resuma as notícias");
        let token = CancellationToken::new();
        state
            .generations
            .lock()
            .unwrap()
            .insert(c.id.clone(), token.clone());
        ask(&c.id, "e o tempo hoje?");
        stop_turn(&state, &c.id, &task);
        assert!(!token.is_cancelled());

        let other = state.store().unwrap().create_conversation("o").unwrap();
        let task = ask(&other.id, "resuma as notícias");
        let token = CancellationToken::new();
        state
            .generations
            .lock()
            .unwrap()
            .insert(other.id.clone(), token.clone());
        stop_turn(&state, &other.id, &task);
        assert!(token.is_cancelled());
    }

    fn task_in(state: &AppState, conversation: Option<&str>) -> Task {
        state
            .store()
            .unwrap()
            .add_task(
                "Notícias",
                "resuma as notícias",
                "prompt",
                &serde_json::json!({"kind": "once"}),
                Some(Utc::now()),
                conversation,
            )
            .unwrap()
    }

    #[test]
    fn the_fallback_conversation_keeps_the_rules_of_the_original() {
        let dir = tempfile::tempdir().unwrap();
        let state = state(dir.path());
        let home = state.store().unwrap().create_conversation("c").unwrap().id;
        let task = task_in(&state, Some(&home));
        {
            let s = state.store().unwrap();
            s.set_local_only(&home, true).unwrap();
            s.set_project_folder(&home, Some("G:/projeto")).unwrap();
        }
        let other = fallback_conversation(&state, &task, &home).unwrap();
        assert_ne!(other, home);
        let s = state.store().unwrap();
        assert!(s.local_only(&other).unwrap(), "never goes to the cloud");
        assert_eq!(
            s.project_folder(&other).unwrap().as_deref(),
            Some("G:/projeto")
        );
        assert_eq!(s.get_conversation(&other).unwrap().title, "Tarefas");
        assert_eq!(s.list_messages(&other).unwrap()[0].role, Role::Notice);
        assert_eq!(
            s.get_task(&task.id).unwrap().conversation_id,
            Some(home),
            "the next run goes back to its own conversation"
        );
    }

    #[test]
    fn a_task_without_a_conversation_gets_one_and_keeps_it() {
        let dir = tempfile::tempdir().unwrap();
        let state = state(dir.path());
        let task = task_in(&state, None);
        let first = home_of(&state, &task).unwrap();
        assert_eq!(home_of(&state, &task).unwrap(), first, "not one per try");
        state.store().unwrap().delete_conversation(&first).unwrap();
        assert_ne!(home_of(&state, &task).unwrap(), first);
    }

    #[test]
    fn a_failed_or_stopped_answer_is_not_a_finished_task() {
        let s = buro_conversations::Store::open_in_memory().unwrap();
        let c = s.create_conversation("c").unwrap();
        let finished = |status| ChatEvent::Finished {
            message: s
                .add_message(&c.id, Role::Assistant, "As notícias", status)
                .unwrap(),
        };
        assert_eq!(
            turn_end(&finished(MessageStatus::Complete)),
            Some(TurnEnd::Answered("As notícias".into()))
        );
        assert_eq!(
            turn_end(&finished(MessageStatus::Cancelled)),
            Some(TurnEnd::Stopped)
        );
        let failed = ChatEvent::Failed {
            code: "runtime_stopped".into(),
            error: "O motor de IA parou".into(),
            message: None,
        };
        assert_eq!(
            turn_end(&failed),
            Some(TurnEnd::Failed("O motor de IA parou".into()))
        );
        assert_eq!(turn_end(&ChatEvent::Delta { text: "x".into() }), None);
    }

    #[test]
    fn a_task_paused_after_the_list_was_read_does_not_run() {
        let dir = tempfile::tempdir().unwrap();
        let state = state(dir.path());
        let task = task_in(&state, None);
        state
            .store()
            .unwrap()
            .set_task_enabled(&task.id, false, None)
            .unwrap();
        assert!(!book(&state, &task).unwrap());
        let other = task_in(&state, None);
        assert!(book(&state, &other).unwrap());
        assert!(!book(&state, &other).unwrap(), "booked once");
    }
}
