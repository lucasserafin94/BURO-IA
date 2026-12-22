//! What happens before the window works: opening the database, and saying in
//! plain words why BURO could not start.
//!
//! Release builds abort on panic, and Tauri panics when `setup` fails, so an
//! error there made BURO vanish with nothing on the screen. Everything here
//! ends in a native dialog instead. A copy of the database is restored only
//! when the person chooses it, with its date in front of them.

use crate::instance_lock::LockError;
use crate::state::AppState;
use buro_conversations::backup::{self, BackupFile};
use buro_conversations::{Store, StoreError, AUDIT_KEPT_DAYS};
use chrono::{DateTime, Local, Utc};
use rfd::{MessageButtons, MessageDialog, MessageDialogResult, MessageLevel};
use std::path::Path;
use std::time::Duration;
use tauri::{AppHandle, Manager};

#[derive(Debug, thiserror::Error)]
pub enum StartError {
    #[error(transparent)]
    Lock(#[from] LockError),
    #[error(transparent)]
    Store(#[from] StoreError),
    #[error("the person closed BURO at the damaged database dialog")]
    Declined,
    #[error("{0}")]
    Other(#[from] Box<dyn std::error::Error>),
}

/// A database that did not pass, as put to the person.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Damage {
    /// The newest copy that passed the check.
    pub copy: Option<BackupFile>,
    /// The conversations can still be listed, with some part unreadable.
    pub opens: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Choice {
    Restore,
    StartEmpty,
    OpenAnyway,
    Close,
}

/// Opens the database and puts back in order what the last close cut short.
/// `anyway`: the person chose to open a damaged file. That tidying reads
/// everything, so it may fail there, and must not keep the rest closed.
fn open(db: &Path, anyway: bool) -> Result<Store, StoreError> {
    if !anyway {
        let store = Store::open(db)?;
        tidy(&store)?;
        return Ok(store);
    }
    let store = Store::open_damaged(db)?;
    if let Err(e) = tidy(&store) {
        tracing::warn!(error = %e, "the damaged database could not be tidied up");
    }
    Ok(store)
}

fn tidy(store: &Store) -> Result<(), StoreError> {
    let recovered = store.recover_interrupted()?;
    if recovered > 0 {
        tracing::warn!(recovered, "marked interrupted generations as cancelled");
    }
    let (queued, interrupted) = store.recover_tasks()?;
    if queued + interrupted > 0 {
        tracing::warn!(queued, interrupted, "tasks cut by the last close");
    }
    Ok(())
}

/// [`open`], asking what to do when the file is damaged. Call it only with
/// the folder's lock held.
pub fn open_store(db: &Path, ask: &mut dyn FnMut(&Damage) -> Choice) -> Result<Store, StartError> {
    // The daily check flagged the file: opening it may well work, so ask
    // before trying.
    let mut ask_first = false;
    if backup::damage_flagged(db) {
        match backup::check(db) {
            Ok(()) => backup::clear_damage_flag(db),
            Err(e) => {
                tracing::error!(error = %e, "the database is damaged");
                ask_first = e.is_damaged();
            }
        }
    }
    let mut anyway = false;
    loop {
        if !ask_first {
            match open(db, anyway) {
                Ok(store) => return Ok(store),
                Err(e) if e.is_damaged() => tracing::error!(error = %e, "the database is damaged"),
                Err(e) => return Err(e.into()),
            }
        }
        let damage = Damage {
            copy: backup::newest_good(db),
            // Not offered again after it did not work.
            opens: !anyway && backup::readable(db),
        };
        ask_first = false;
        anyway = false;
        match (ask(&damage), &damage.copy) {
            (Choice::Restore, Some(copy)) => {
                backup::restore(db, copy)?;
                tracing::warn!(copy = %copy.taken_at, "database restored from a copy");
            }
            (Choice::StartEmpty, _) => {
                backup::set_aside(db)?;
                tracing::warn!("damaged database moved aside; starting empty");
            }
            (Choice::OpenAnyway, _) if damage.opens => anyway = true,
            _ => return Err(StartError::Declined),
        }
    }
}

fn day_and_time(at: DateTime<Utc>) -> String {
    at.with_timezone(&Local)
        .format("%d/%m/%Y às %H:%M")
        .to_string()
}

/// The text and the buttons for a damaged database, the safest one first.
fn damage_dialog(damage: &Damage, db: &Path) -> (String, Vec<(&'static str, Choice)>) {
    let mut text = if damage.opens {
        "O arquivo das suas conversas está com um defeito. Ele ainda abre, mas uma parte pode \
         faltar ou dar erro."
            .to_string()
    } else {
        "O arquivo das suas conversas está com defeito e não abre. Isso costuma acontecer depois \
         de uma queda de energia ou de o disco encher."
            .to_string()
    };
    let mut buttons = Vec::new();
    if let Some(copy) = &damage.copy {
        text.push_str(&format!(
            "\n\nExiste uma cópia boa, de {}. Ao restaurar, o que foi feito depois dessa data não \
             aparece mais no BURO.",
            day_and_time(copy.taken_at)
        ));
        buttons.push(("Restaurar a cópia", Choice::Restore));
    } else {
        text.push_str("\n\nNão existe uma cópia boa para restaurar.");
        if !damage.opens {
            text.push_str(" Você pode começar com o BURO vazio.");
            buttons.push(("Começar vazio", Choice::StartEmpty));
        }
    }
    if damage.opens {
        buttons.push(("Abrir assim mesmo", Choice::OpenAnyway));
    }
    buttons.push(("Fechar", Choice::Close));
    text.push_str(&format!(
        "\n\nNada é apagado: o arquivo com defeito fica guardado em {}.",
        backup::damaged_dir(db).display()
    ));
    (text, buttons)
}

#[cfg(not(target_os = "linux"))]
fn show(dialog: MessageDialog) -> MessageDialogResult {
    dialog.show()
}

/// On Linux the dialog is drawn by GTK's loop, and `setup` runs with that
/// loop owned by this thread: waiting for the answer without turning it
/// would hang BURO for good, with nothing on the screen.
#[cfg(target_os = "linux")]
fn show(dialog: MessageDialog) -> MessageDialogResult {
    let answer = std::thread::spawn(move || dialog.show());
    let gtk = glib::MainContext::default();
    while !answer.is_finished() {
        if !gtk.iteration(false) {
            std::thread::sleep(Duration::from_millis(10));
        }
    }
    answer.join().unwrap_or(MessageDialogResult::Cancel)
}

/// Blocks on the main thread, which is where `setup` runs and what macOS
/// asks for. Closing the dialog is the last button.
fn choose(text: &str, buttons: &[(&'static str, Choice)]) -> Choice {
    let label = |i: usize| buttons.get(i).map(|b| b.0.to_string()).unwrap_or_default();
    let kind = match buttons.len() {
        3 => MessageButtons::YesNoCancelCustom(label(0), label(1), label(2)),
        _ => MessageButtons::OkCancelCustom(label(0), label(1)),
    };
    let answer = show(
        MessageDialog::new()
            .set_level(MessageLevel::Warning)
            .set_title("BURO")
            .set_description(text)
            .set_buttons(kind),
    );
    let index = match &answer {
        MessageDialogResult::Custom(s) => buttons.iter().position(|b| b.0 == s),
        // Linux answers with the plain button instead of its label.
        MessageDialogResult::Ok | MessageDialogResult::Yes => Some(0),
        MessageDialogResult::No if buttons.len() == 3 => Some(1),
        _ => None,
    };
    index
        .and_then(|i| buttons.get(i))
        .map_or(Choice::Close, |b| b.1)
}

/// Asks about a damaged database in a native dialog. The window is hidden
/// meanwhile: its page has nothing to talk to yet.
pub fn ask(app: &AppHandle, db: &Path, damage: &Damage) -> Choice {
    if let Some(w) = app.get_webview_window("main") {
        let _ = w.hide();
    }
    let (text, buttons) = damage_dialog(damage, db);
    choose(&text, &buttons)
}

/// After [`ask`], with everything in place: the page loads again, because
/// what it asked for before got no answer.
pub fn show_again(app: &AppHandle) {
    if let Some(w) = app.get_webview_window("main") {
        let _ = w.reload();
        let _ = w.show();
        let _ = w.set_focus();
    }
}

/// Why BURO did not start, in the person's words. `None` when they already
/// know (they closed the dialog themselves).
fn explain(error: &StartError, log_dir: Option<&Path>) -> Option<String> {
    let text = match error {
        StartError::Declined => return None,
        StartError::Lock(LockError::Held) => {
            return Some(
                "O BURO já está aberto com esta pasta de dados. Use a janela que já está aberta. \
                 Se ela não aparece, espere alguns segundos e abra de novo."
                    .into(),
            )
        }
        StartError::Lock(LockError::Io(_)) => {
            "Não consegui usar a pasta de dados do BURO. Veja se o disco está conectado, se há \
             espaço livre e se você tem permissão para gravar nela."
        }
        StartError::Store(StoreError::FutureSchema(_)) => {
            "Suas conversas foram salvas por uma versão mais nova do BURO, e esta versão não sabe \
             abri-las. Instale a versão mais nova. Nada foi alterado nas conversas."
        }
        StartError::Store(StoreError::BackupFailed(_)) => {
            "Antes de atualizar o arquivo das conversas, o BURO faz uma cópia dele, e não \
             consegui fazer essa cópia. Veja se há espaço livre no disco e abra de novo. Nada foi \
             alterado nas conversas."
        }
        StartError::Store(_) => {
            "Não consegui abrir o arquivo das conversas. O disco pode estar cheio, ou outro \
             programa pode estar usando o arquivo. Nada foi apagado."
        }
        StartError::Other(_) => "Aconteceu um erro ao iniciar. Suas conversas não foram apagadas.",
    };
    Some(match log_dir {
        Some(d) => format!(
            "{text}\n\nOs detalhes estão no registro, em {}.",
            d.display()
        ),
        None => text.to_string(),
    })
}

/// Says why BURO cannot start and ends the process, before Tauri panics.
pub fn fail(app: &AppHandle, error: &StartError) -> ! {
    tracing::error!(%error, "BURO could not start");
    if let Some(text) = explain(error, app.path().app_log_dir().ok().as_deref()) {
        if let Some(w) = app.get_webview_window("main") {
            let _ = w.hide();
        }
        show(
            MessageDialog::new()
                .set_level(MessageLevel::Error)
                .set_title("O BURO não abriu")
                .set_description(text)
                .set_buttons(MessageButtons::Ok),
        );
    }
    // The next start must not find this one still "open".
    tauri_plugin_single_instance::destroy(app);
    std::process::exit(match error {
        StartError::Declined | StartError::Lock(LockError::Held) => 0,
        _ => 1,
    })
}

/// Once a day: a checked copy of the database, and old audit rows out to
/// their own file.
pub async fn housekeeping(app: AppHandle) {
    // Not while the person waits for the first answer.
    tokio::time::sleep(Duration::from_secs(120)).await;
    loop {
        let db = app.state::<AppState>().paths.db_path.clone();
        let done = tokio::task::spawn_blocking(move || backup::daily(&db)).await;
        match done {
            Ok(Ok(None)) => {}
            Ok(Ok(Some(_))) => {
                tracing::info!("daily copy of the database made");
                archive_audit(&app.state::<AppState>());
            }
            Ok(Err(e)) if e.is_damaged() => {
                tracing::error!(error = %e, "the daily check found a damaged database");
                crate::tasks::notify(
                    &app,
                    "O arquivo das conversas está com defeito",
                    "As cópias anteriores foram mantidas. Feche e abra o BURO para ver o que fazer.",
                );
                return;
            }
            Ok(Err(e)) => tracing::warn!(error = %e, "daily copy of the database failed"),
            Err(e) => tracing::warn!(error = %e, "daily copy of the database failed"),
        }
        tokio::time::sleep(Duration::from_secs(60 * 60)).await;
    }
}

fn archive_audit(state: &AppState) {
    let before = Utc::now() - chrono::Duration::days(AUDIT_KEPT_DAYS);
    let folder = state.paths.data_dir.join("audit-archive");
    let moved = state
        .store()
        .and_then(|s| Ok(s.archive_audit(before, &folder)?));
    match moved {
        Ok(0) => {}
        Ok(rows) => tracing::info!(rows, "old audit rows archived"),
        Err(e) => tracing::warn!(error = %e, "could not archive old audit rows"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    fn database(dir: &Path) -> PathBuf {
        let db = dir.join("buro.db");
        Store::open(&db)
            .unwrap()
            .create_conversation("Viagem")
            .unwrap();
        db
    }

    fn count(s: &Store) -> usize {
        s.list_conversations().unwrap().len()
    }

    #[test]
    fn a_sound_database_opens_without_questions() {
        let dir = tempfile::tempdir().unwrap();
        let db = database(dir.path());
        let s = open_store(&db, &mut |d| panic!("asked: {d:?}")).unwrap();
        assert_eq!(count(&s), 1);
    }

    #[test]
    fn a_damaged_database_is_restored_only_after_a_yes() {
        let dir = tempfile::tempdir().unwrap();
        let db = database(dir.path());
        let copy = backup::daily(&db).unwrap().unwrap();
        std::fs::write(&db, "not a database, sorry").unwrap();

        let refused = open_store(&db, &mut |d| {
            assert_eq!(d.copy.as_ref(), Some(&copy));
            assert!(!d.opens);
            Choice::Close
        });
        assert!(matches!(refused, Err(StartError::Declined)));
        assert_eq!(
            std::fs::read(&db).unwrap(),
            b"not a database, sorry",
            "a no changes nothing"
        );

        let s = open_store(&db, &mut |_| Choice::Restore).unwrap();
        assert_eq!(count(&s), 1);
        let kept: Vec<_> = std::fs::read_dir(backup::damaged_dir(&db))
            .unwrap()
            .collect();
        assert_eq!(kept.len(), 1);
    }

    #[test]
    fn without_a_copy_the_person_may_start_empty() {
        let dir = tempfile::tempdir().unwrap();
        let db = dir.path().join("buro.db");
        std::fs::write(&db, "not a database, sorry").unwrap();
        let s = open_store(&db, &mut |d| {
            assert_eq!(d.copy, None);
            let offered = damage_dialog(d, &db).1;
            assert_eq!(
                offered.iter().map(|b| b.1).collect::<Vec<_>>(),
                [Choice::StartEmpty, Choice::Close]
            );
            Choice::StartEmpty
        })
        .unwrap();
        assert_eq!(count(&s), 0);
        assert!(backup::damaged_dir(&db).exists());
    }

    #[test]
    fn a_newer_schema_and_a_busy_disk_never_offer_a_copy() {
        let dir = tempfile::tempdir().unwrap();
        let db = dir.path().join("buro.db");
        // The database path is a folder: it cannot be opened.
        std::fs::create_dir(&db).unwrap();
        let e = open_store(&db, &mut |d| panic!("asked: {d:?}")).err();
        assert!(matches!(e, Some(StartError::Store(_))), "{e:?}");
        let text = explain(&e.unwrap(), Some(Path::new("C:/logs"))).unwrap();
        assert!(text.contains("C:/logs"), "{text}");
        let newer = explain(&StoreError::FutureSchema(99).into(), None).unwrap();
        assert!(newer.contains("Instale a versão mais nova"), "{newer}");
        assert!(explain(&LockError::Held.into(), None)
            .unwrap()
            .contains("já está aberto"));
        assert_eq!(explain(&StartError::Declined, None), None);
    }

    #[test]
    fn a_defect_found_by_the_daily_check_is_offered_at_the_next_start() {
        let dir = tempfile::tempdir().unwrap();
        let db = database(dir.path());
        backup::daily(&db).unwrap().unwrap();
        // A flag left behind by a file that is fine again asks nothing.
        std::fs::write(backup::dir(&db).join("defeito-encontrado"), "").unwrap();
        open_store(&db, &mut |d| panic!("asked: {d:?}")).unwrap();
        assert!(!backup::damage_flagged(&db));

        let mut bytes = std::fs::read(&db).unwrap();
        let end = bytes.len();
        bytes[end - 4096..].fill(0xAA);
        std::fs::write(&db, bytes).unwrap();
        std::fs::write(backup::dir(&db).join("defeito-encontrado"), "").unwrap();
        let mut seen = Vec::new();
        let opened = open_store(&db, &mut |d| {
            seen.push(d.opens);
            Choice::OpenAnyway
        });
        assert_eq!(seen, [true]);
        drop(opened.unwrap());
        let s = open_store(&db, &mut |d| {
            let offered = damage_dialog(d, &db).1;
            assert_eq!(offered.len(), 3);
            Choice::Restore
        })
        .unwrap();
        assert_eq!(count(&s), 1);
        assert!(!backup::damage_flagged(&db));
    }

    #[test]
    fn a_file_that_can_still_be_read_never_leaves_only_starting_empty() {
        let dir = tempfile::tempdir().unwrap();
        let db = dir.path().join("buro.db");
        {
            let s = Store::open(&db).unwrap();
            let c = s.create_conversation("Viagem").unwrap();
            for i in 0..200 {
                s.add_message(
                    &c.id,
                    buro_conversations::Role::User,
                    &format!("{i} {}", "x".repeat(400)),
                    buro_conversations::MessageStatus::Complete,
                )
                .unwrap();
            }
        }
        // Messages are lost, so the tidying at start fails. No copy exists.
        let mut bytes = std::fs::read(&db).unwrap();
        let end = bytes.len();
        bytes[end - 40_960..].fill(0xAA);
        std::fs::write(&db, bytes).unwrap();
        let mut asked = 0;
        let s = open_store(&db, &mut |d| {
            asked += 1;
            assert_eq!(d.copy, None);
            let offered: Vec<_> = damage_dialog(d, &db).1.iter().map(|b| b.1).collect();
            assert_eq!(offered, [Choice::OpenAnyway, Choice::Close]);
            Choice::OpenAnyway
        })
        .unwrap();
        assert_eq!(asked, 1);
        assert_eq!(count(&s), 1);
    }

    #[test]
    fn the_dialog_says_the_date_of_the_copy() {
        let copy = BackupFile {
            path: PathBuf::from("x"),
            kind: backup::Kind::Daily,
            schema: 10,
            taken_at: "2026-12-21T15:30:00Z".parse().unwrap(),
        };
        let (text, _) = damage_dialog(
            &Damage {
                copy: Some(copy.clone()),
                opens: false,
            },
            Path::new("dados/buro.db"),
        );
        assert!(text.contains(&day_and_time(copy.taken_at)), "{text}");
        assert!(text.contains("depois dessa data"), "{text}");
        assert!(text.contains("damaged"), "{text}");
    }
}
