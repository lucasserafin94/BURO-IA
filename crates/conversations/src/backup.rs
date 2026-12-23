//! Copies of the database, so a power cut, a full disk or a bad update never
//! costs the person every conversation.
//!
//! A copy is made before the schema is updated and once a day. Each one is
//! checked before it counts, and only checked copies push older ones out.
//! Restoring is always the person's decision (the desktop asks, with the
//! date of the copy), and a damaged file is moved aside, where it stays for
//! [`DAMAGED_KEPT_DAYS`].
//!
//! The copies hold the same private data as the database and stay in the
//! same folder. A deleted conversation leaves them as they rotate out.

use crate::{schema_version, StoreError, StoreResult, BUSY_TIMEOUT, LATEST_SCHEMA};
use chrono::{DateTime, NaiveDateTime, Utc};
use rusqlite::backup::{Backup, StepResult};
use rusqlite::{Connection, OpenFlags};
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::time::Duration;

/// Daily copies kept.
pub const DAILY_KEPT: usize = 5;
/// Copies from before an update kept, for [`UPDATE_KEPT_DAYS`] at most.
pub const UPDATE_KEPT: usize = 2;
pub const UPDATE_KEPT_DAYS: i64 = 30;
/// Least days a damaged file stays in [`damaged_dir`].
pub const DAMAGED_KEPT_DAYS: i64 = 30;

const STAMP: &str = "%Y%m%dT%H%M%S%3fZ";
/// Beside the database while [`restore`] works.
const RESTORING: &str = ".restoring";
/// In the copies folder: the daily check found damage in the live file.
const DAMAGE_FLAG: &str = "defeito-encontrado";
/// In the copies folder: an older copy took the place of the database (see
/// [`just_restored`]).
const RESTORED_FLAG: &str = "copia-restaurada";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Daily,
    BeforeUpdate,
}

impl Kind {
    fn as_str(self) -> &'static str {
        match self {
            Kind::Daily => "diaria",
            Kind::BeforeUpdate => "antes-de-atualizar",
        }
    }
}

/// One copy: `buro-<kind>-v<schema>-<UTC time>.db`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BackupFile {
    pub path: PathBuf,
    pub kind: Kind,
    pub schema: i64,
    pub taken_at: DateTime<Utc>,
}

/// Where the copies of the database at `db` are.
pub fn dir(db: &Path) -> PathBuf {
    db.with_file_name("backups")
}

/// Where damaged files are moved to.
pub fn damaged_dir(db: &Path) -> PathBuf {
    db.with_file_name("damaged")
}

fn parse_name(path: PathBuf) -> Option<BackupFile> {
    let rest = path.file_name()?.to_str()?.strip_prefix("buro-")?;
    let rest = rest.strip_suffix(".db")?;
    let (kind, rest) = [Kind::Daily, Kind::BeforeUpdate]
        .into_iter()
        .find_map(|k| Some((k, rest.strip_prefix(k.as_str())?.strip_prefix("-v")?)))?;
    let (schema, stamp) = rest.split_once('-')?;
    Some(BackupFile {
        kind,
        schema: schema.parse().ok()?,
        taken_at: NaiveDateTime::parse_from_str(stamp, STAMP).ok()?.and_utc(),
        path,
    })
}

/// The copies of `db`, newest first. Not checked (see [`newest_good`]).
pub fn list(db: &Path) -> Vec<BackupFile> {
    let mut out: Vec<BackupFile> = std::fs::read_dir(dir(db))
        .into_iter()
        .flatten()
        .filter_map(|e| parse_name(e.ok()?.path()))
        .collect();
    out.sort_by_key(|b| std::cmp::Reverse(b.taken_at));
    out
}

/// SQLite's own check of every page (`quick_check`).
fn quick_check(conn: &Connection) -> StoreResult<()> {
    let first: String = conn.query_row("PRAGMA quick_check(1)", [], |r| r.get(0))?;
    if first == "ok" {
        Ok(())
    } else {
        // The text names a page or an index, never what is written in it.
        Err(StoreError::Damaged(first))
    }
}

/// Reads the whole file and tells whether it is sound.
pub fn check(path: &Path) -> StoreResult<()> {
    let conn = Connection::open_with_flags(
        path,
        OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )?;
    conn.busy_timeout(BUSY_TIMEOUT)?;
    quick_check(&conn)
}

/// The conversations in a damaged file can still be listed, so opening it
/// anyway is worth offering.
pub fn readable(db: &Path) -> bool {
    let count = || -> StoreResult<i64> {
        let conn = Connection::open_with_flags(
            db,
            OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_NO_MUTEX,
        )?;
        conn.busy_timeout(BUSY_TIMEOUT)?;
        // The title is only in the table, so this reads every row.
        Ok(conn.query_row("SELECT count(title) FROM conversations", [], |r| r.get(0))?)
    };
    count().is_ok()
}

/// Copies the open database into [`dir`]. The copy gets its final name only
/// after it was checked and written to the disk.
pub(crate) fn create(conn: &Connection, db: &Path, kind: Kind) -> StoreResult<BackupFile> {
    let schema = schema_version(conn)?;
    let taken_at = Utc::now();
    let folder = dir(db);
    std::fs::create_dir_all(&folder)?;
    remove_partials(&folder);
    let name = format!(
        "buro-{}-v{schema}-{}.db",
        kind.as_str(),
        taken_at.format(STAMP)
    );
    let path = folder.join(&name);
    let partial = folder.join(format!("{name}.partial"));
    let written = write_copy(conn, &partial).and_then(|()| Ok(std::fs::rename(&partial, &path)?));
    if let Err(e) = written {
        let _ = std::fs::remove_file(&partial);
        return Err(e);
    }
    rotate(db);
    // Read back, so what is returned is what `list` will find.
    parse_name(path).ok_or_else(|| StoreError::Invalid(name))
}

/// Copies cut half way (BURO closed meanwhile) are as big as the database
/// and nothing else would remove them. Only one BURO uses the folder.
fn remove_partials(folder: &Path) {
    for e in std::fs::read_dir(folder).into_iter().flatten().flatten() {
        let ours = e
            .file_name()
            .to_str()
            .is_some_and(|n| n.starts_with("buro-") && n.contains(".db.partial"));
        if ours {
            let _ = std::fs::remove_file(e.path());
        }
    }
}

fn write_copy(from: &Connection, to: &Path) -> StoreResult<()> {
    let _ = std::fs::remove_file(to);
    let mut copy = Connection::open(to)?;
    {
        let backup = Backup::new(from, &mut copy)?;
        // In one step: another connection writing meanwhile (an answer being
        // streamed) would make a copy done in pieces start over each time.
        let mut tries = 0;
        loop {
            match backup.step(-1)? {
                StepResult::Done => break,
                _ if tries < 50 => {
                    tries += 1;
                    std::thread::sleep(Duration::from_millis(100));
                }
                _ => {
                    return Err(StoreError::Io(std::io::Error::new(
                        std::io::ErrorKind::TimedOut,
                        "the database stayed busy",
                    )))
                }
            }
        }
    }
    // One plain file, with no -wal beside it.
    let _: String = copy.query_row("PRAGMA journal_mode = DELETE", [], |r| r.get(0))?;
    quick_check(&copy)?;
    copy.close().map_err(|(_, e)| StoreError::Sqlite(e))?;
    std::fs::OpenOptions::new()
        .write(true)
        .open(to)?
        .sync_all()?;
    Ok(())
}

/// Drops the copies that are no longer kept.
fn rotate(db: &Path) {
    let all = list(db);
    let expired = Utc::now() - chrono::Duration::days(UPDATE_KEPT_DAYS);
    let has_daily = all.iter().any(|b| b.kind == Kind::Daily);
    let daily = all
        .iter()
        .filter(|b| b.kind == Kind::Daily)
        .skip(DAILY_KEPT);
    let update = all
        .iter()
        .filter(|b| b.kind == Kind::BeforeUpdate)
        .enumerate()
        .filter(|(i, b)| *i >= UPDATE_KEPT || (has_daily && b.taken_at < expired))
        .map(|(_, b)| b);
    for old in daily.chain(update) {
        if let Err(e) = std::fs::remove_file(&old.path) {
            tracing::warn!(error = %e, "could not remove an old database copy");
        }
    }
}

/// Makes today's copy when there is none from the last 24 hours. Uses its own
/// connection, so the app keeps answering meanwhile. When the live file is
/// damaged, no copy is made, the older ones stay, and the next start offers
/// to restore one (see [`damage_flagged`]).
pub fn daily(db: &Path) -> StoreResult<Option<BackupFile>> {
    let day = chrono::Duration::hours(24);
    if list(db)
        .iter()
        // A clock that went back must not stop the copies for months.
        .any(|b| b.kind == Kind::Daily && (Utc::now() - b.taken_at).abs() < day)
    {
        return Ok(None);
    }
    let conn = Connection::open_with_flags(
        db,
        OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )?;
    conn.busy_timeout(BUSY_TIMEOUT)?;
    match create(&conn, db, Kind::Daily) {
        Ok(b) => {
            clear_damage_flag(db);
            Ok(Some(b))
        }
        Err(e) => {
            if e.is_damaged() {
                let _ = std::fs::create_dir_all(dir(db));
                let _ = std::fs::write(dir(db).join(DAMAGE_FLAG), "");
            }
            Err(e)
        }
    }
}

/// The last daily check found damage. The file may still open, so
/// [`crate::Store::open`] alone would not notice.
pub fn damage_flagged(db: &Path) -> bool {
    dir(db).join(DAMAGE_FLAG).exists()
}

pub fn clear_damage_flag(db: &Path) {
    let _ = std::fs::remove_file(dir(db).join(DAMAGE_FLAG));
}

/// The database is a copy put back by [`restore`], and what no longer holds in
/// it was not corrected yet. A mark on the disk: a power cut right after the
/// restore must not leave it out.
pub fn just_restored(db: &Path) -> bool {
    dir(db).join(RESTORED_FLAG).exists()
}

pub fn clear_restored(db: &Path) {
    let _ = std::fs::remove_file(dir(db).join(RESTORED_FLAG));
}

/// A 0-byte file where there used to be a database.
pub(crate) fn was_emptied(db: &Path) -> bool {
    std::fs::metadata(db).is_ok_and(|m| m.len() == 0) && !list(db).is_empty()
}

/// The newest copy that passes the check and that this version can open.
pub fn newest_good(db: &Path) -> Option<BackupFile> {
    list(db)
        .into_iter()
        .filter(|b| b.schema <= LATEST_SCHEMA)
        .find(|b| match check(&b.path) {
            Ok(()) => true,
            Err(e) => {
                tracing::warn!(error = %e, "a database copy did not pass the check");
                false
            }
        })
}

fn beside(db: &Path, suffix: &str) -> PathBuf {
    let mut name: OsString = db.as_os_str().to_owned();
    name.push(suffix);
    name.into()
}

/// Copies the damaged database, with no connection open, to a folder under
/// [`damaged_dir`] and returns it. The original stays in use.
pub(crate) fn keep_as_is(db: &Path) -> StoreResult<PathBuf> {
    let folder = damaged_dir(db).join(Utc::now().format(STAMP).to_string());
    std::fs::create_dir_all(&folder)?;
    for from in [db.to_path_buf(), beside(db, "-wal")] {
        let Some(name) = from.file_name() else {
            continue;
        };
        match std::fs::copy(&from, folder.join(name)) {
            Ok(_) => {}
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(e.into()),
        }
    }
    Ok(folder)
}

/// Moves the database and its -wal/-shm to a folder of their own under
/// [`damaged_dir`] and returns it. All or nothing: a -wal left behind would
/// be applied to the restored copy and break it too.
pub fn set_aside(db: &Path) -> StoreResult<PathBuf> {
    let folder = damaged_dir(db).join(Utc::now().format(STAMP).to_string());
    std::fs::create_dir_all(&folder)?;
    let mut moved: Vec<(PathBuf, PathBuf)> = Vec::new();
    for from in [beside(db, "-wal"), beside(db, "-shm"), db.to_path_buf()] {
        let Some(name) = from.file_name() else {
            continue;
        };
        let to = folder.join(name);
        match std::fs::rename(&from, &to) {
            Ok(()) => moved.push((from, to)),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => {
                for (from, to) in moved {
                    let _ = std::fs::rename(to, from);
                }
                return Err(e.into());
            }
        }
    }
    clear_damage_flag(db);
    clear_restored(db);
    Ok(folder)
}

/// Removes the damaged files kept for longer than [`DAMAGED_KEPT_DAYS`], and
/// [`damaged_dir`] itself after the last one. Only those older than the newest
/// copy: a copy is made only of a file that passed the check, so the person
/// has worked on a sound database since. Anything else in there stays.
pub fn remove_expired_damaged(db: &Path) {
    let Some(sound) = list(db).first().map(|b| b.taken_at) else {
        return;
    };
    if damage_flagged(db) {
        return;
    }
    let expired = Utc::now() - chrono::Duration::days(DAMAGED_KEPT_DAYS);
    let folder = damaged_dir(db);
    for e in std::fs::read_dir(&folder).into_iter().flatten().flatten() {
        let since = e
            .file_name()
            .to_str()
            .and_then(|n| NaiveDateTime::parse_from_str(n, STAMP).ok())
            .map(|t| t.and_utc());
        if since.is_some_and(|t| t < expired && t < sound) {
            if let Err(e) = std::fs::remove_dir_all(e.path()) {
                tracing::warn!(error = %e, "could not remove an old damaged database");
            }
        }
    }
    // Refused while something is left in it.
    let _ = std::fs::remove_dir(&folder);
}

/// Ends a restore cut (by a power cut, say) after the damaged file was moved
/// aside: otherwise the next start would find no database and begin empty.
pub(crate) fn finish_restore(db: &Path) -> StoreResult<()> {
    let incoming = beside(db, RESTORING);
    if !db.exists() && incoming.exists() {
        tracing::warn!("finishing a database restore that was cut short");
        put_in_place(db, &incoming)?;
    }
    Ok(())
}

/// The last step of a restore. The mark comes first, so there is no moment
/// with the older copy in use and nothing saying so.
fn put_in_place(db: &Path, incoming: &Path) -> StoreResult<()> {
    std::fs::create_dir_all(dir(db))?;
    std::fs::write(dir(db).join(RESTORED_FLAG), "")?;
    std::fs::rename(incoming, db)?;
    Ok(())
}

/// Puts a copy in the place of the database. The current files are moved
/// aside and the folder they went to is returned. Call it only after the
/// person said yes, with no connection open; what no longer holds in the copy
/// is the caller's to correct (see [`just_restored`]).
pub fn restore(db: &Path, from: &BackupFile) -> StoreResult<PathBuf> {
    check(&from.path)?;
    let incoming = beside(db, RESTORING);
    let copied = std::fs::copy(&from.path, &incoming).and_then(|_| {
        std::fs::OpenOptions::new()
            .write(true)
            .open(&incoming)?
            .sync_all()
    });
    if let Err(e) = copied {
        let _ = std::fs::remove_file(&incoming);
        return Err(e.into());
    }
    let aside = match set_aside(db) {
        Ok(f) => f,
        Err(e) => {
            let _ = std::fs::remove_file(&incoming);
            return Err(e);
        }
    };
    put_in_place(db, &incoming)?;
    Ok(aside)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{migrations::MIGRATIONS, Store};

    fn titles(db: &Path) -> Vec<String> {
        Store::open(db)
            .unwrap()
            .list_conversations()
            .unwrap()
            .into_iter()
            .map(|c| c.title)
            .collect()
    }

    /// A database as an older version left it.
    fn old_database(db: &Path, version: usize) {
        let conn = Connection::open(db).unwrap();
        for sql in &MIGRATIONS[..version] {
            conn.execute_batch(sql).unwrap();
        }
        conn.pragma_update(None, "user_version", version as i64)
            .unwrap();
        conn.execute(
            "INSERT INTO conversations (id, title, created_at, updated_at)
             VALUES ('c', 'Antiga', '2026-01-01T00:00:00+00:00', '2026-01-01T00:00:00+00:00')",
            [],
        )
        .unwrap();
    }

    #[test]
    fn an_update_copies_the_database_first() {
        let dir = tempfile::tempdir().unwrap();
        let db = dir.path().join("buro.db");
        old_database(&db, 9);
        assert_eq!(titles(&db), ["Antiga"]);
        let copies = list(&db);
        assert_eq!(copies.len(), 1);
        assert_eq!(copies[0].kind, Kind::BeforeUpdate);
        assert_eq!(copies[0].schema, 9);
        check(&copies[0].path).unwrap();
        let conn = Connection::open(&copies[0].path).unwrap();
        assert_eq!(schema_version(&conn).unwrap(), 9, "still the old schema");
        drop(conn);
        // Up to date now: no more copies, and a new database makes none.
        assert_eq!(titles(&db), ["Antiga"]);
        assert_eq!(list(&db).len(), 1);
        let new = dir.path().join("outra").join("buro.db");
        Store::open(&new).unwrap();
        assert!(list(&new).is_empty());
    }

    #[test]
    fn a_failed_migration_leaves_the_copy_and_the_data_intact() {
        let dir = tempfile::tempdir().unwrap();
        let db = dir.path().join("buro.db");
        old_database(&db, 9);
        // What the tenth migration adds is already there: it must fail.
        Connection::open(&db)
            .unwrap()
            .execute_batch("ALTER TABLE conversations ADD COLUMN parent_id TEXT")
            .unwrap();
        let e = Store::open(&db).err().expect("migration fails");
        assert!(!e.is_damaged(), "{e}");
        let copy = newest_good(&db).expect("the copy");
        let conn = Connection::open(&copy.path).unwrap();
        let title: String = conn
            .query_row("SELECT title FROM conversations", [], |r| r.get(0))
            .unwrap();
        assert_eq!(title, "Antiga");
        drop(conn);
        let live = Connection::open(&db).unwrap();
        assert_eq!(schema_version(&live).unwrap(), 9, "rolled back");
        check(&db).unwrap();
    }

    #[test]
    fn no_copy_no_update() {
        let dir = tempfile::tempdir().unwrap();
        let db = dir.path().join("buro.db");
        old_database(&db, 9);
        std::fs::write(super::dir(&db), "a file where the folder should be").unwrap();
        let e = Store::open(&db).err().expect("refused");
        assert!(matches!(e, StoreError::BackupFailed(_)), "{e}");
        assert!(!e.is_damaged());
        let live = Connection::open(&db).unwrap();
        assert_eq!(schema_version(&live).unwrap(), 9);
    }

    #[test]
    fn a_damaged_old_database_is_updated_only_when_accepted() {
        let dir = tempfile::tempdir().unwrap();
        let db = dir.path().join("buro.db");
        old_database(&db, 9);
        {
            let conn = Connection::open(&db).unwrap();
            conn.execute(
                "INSERT INTO settings (key, value) VALUES ('x', ?1)",
                [format!("\"{}\"", "x".repeat(20_000))],
            )
            .unwrap();
        }
        // The end of that long setting: everything else stays readable.
        let mut bytes = std::fs::read(&db).unwrap();
        let end = bytes.len();
        bytes[end - 12_288..].fill(0xAA);
        std::fs::write(&db, &bytes).unwrap();
        assert!(check(&db).unwrap_err().is_damaged());

        let e = Store::open(&db).err().expect("no good copy, no update");
        assert!(matches!(e, StoreError::BackupFailed(_)), "{e}");
        assert!(e.is_damaged());
        assert!(readable(&db));

        let s = Store::open_damaged(&db).unwrap();
        assert_eq!(s.schema_version().unwrap(), LATEST_SCHEMA);
        assert_eq!(s.list_conversations().unwrap()[0].title, "Antiga");
        assert!(list(&db).is_empty(), "never counted as a good copy");
        let kept: Vec<_> = std::fs::read_dir(damaged_dir(&db)).unwrap().collect();
        assert_eq!(kept.len(), 1);
        let kept = kept[0].as_ref().unwrap().path().join("buro.db");
        assert_eq!(std::fs::read(kept).unwrap(), bytes, "as it was");
    }

    #[test]
    fn a_newer_schema_is_refused_and_not_touched() {
        let dir = tempfile::tempdir().unwrap();
        let db = dir.path().join("buro.db");
        old_database(&db, 9);
        Connection::open(&db)
            .unwrap()
            .pragma_update(None, "user_version", 9999)
            .unwrap();
        let before = std::fs::read(&db).unwrap();
        let e = Store::open(&db).err().expect("refused");
        assert!(matches!(e, StoreError::FutureSchema(9999)));
        assert!(!e.is_damaged(), "updating BURO is the answer, not a copy");
        assert_eq!(std::fs::read(&db).unwrap(), before);
        assert!(list(&db).is_empty());
    }

    fn with_one_copy(dir: &Path) -> PathBuf {
        let db = dir.join("buro.db");
        let s = Store::open(&db).unwrap();
        let c = s.create_conversation("Viagem").unwrap();
        for i in 0..200 {
            s.add_message(
                &c.id,
                crate::Role::User,
                &format!("{i} {}", "x".repeat(400)),
                crate::MessageStatus::Complete,
            )
            .unwrap();
        }
        assert!(daily(&db).unwrap().is_some());
        db
    }

    #[test]
    fn garbage_truncated_and_empty_files_are_damaged_and_restorable() {
        for how in ["garbage", "truncated", "cut mid-page", "empty"] {
            let dir = tempfile::tempdir().unwrap();
            let db = with_one_copy(dir.path());
            let whole = std::fs::read(&db).unwrap();
            let broken = match how {
                "garbage" => vec![7u8; 5000],
                "truncated" => whole[..8192].to_vec(),
                "cut mid-page" => whole[..whole.len() / 2 + 100].to_vec(),
                _ => Vec::new(),
            };
            std::fs::write(&db, &broken).unwrap();
            let e = Store::open(&db).err().unwrap_or_else(|| panic!("{how}"));
            assert!(e.is_damaged(), "{how}: {e}");

            let copy = newest_good(&db).expect("a good copy");
            let aside = restore(&db, &copy).unwrap();
            assert_eq!(titles(&db), ["Viagem"], "{how}");
            assert_eq!(
                std::fs::read(aside.join("buro.db")).unwrap(),
                broken,
                "the damaged file is kept as it was"
            );
            assert!(copy.path.exists(), "the copy itself stays");
        }
    }

    #[test]
    fn a_stale_wal_never_reaches_the_restored_database() {
        let dir = tempfile::tempdir().unwrap();
        let db = with_one_copy(dir.path());
        std::fs::write(beside(&db, "-wal"), "old wal").unwrap();
        std::fs::write(beside(&db, "-shm"), "old shm").unwrap();
        let aside = restore(&db, &newest_good(&db).unwrap()).unwrap();
        assert!(!beside(&db, "-wal").exists());
        assert!(aside.join("buro.db-wal").exists());
        assert_eq!(titles(&db), ["Viagem"]);
    }

    #[test]
    fn a_restore_cut_half_way_is_finished_at_the_next_start() {
        let dir = tempfile::tempdir().unwrap();
        let db = with_one_copy(dir.path());
        std::fs::copy(&newest_good(&db).unwrap().path, beside(&db, RESTORING)).unwrap();
        set_aside(&db).unwrap();
        assert!(!db.exists());
        assert!(!just_restored(&db));
        assert_eq!(titles(&db), ["Viagem"]);
        assert!(!beside(&db, RESTORING).exists());
        assert!(just_restored(&db), "it is an older copy all the same");
    }

    #[test]
    fn a_restored_copy_is_marked_until_it_is_settled_or_replaced() {
        let dir = tempfile::tempdir().unwrap();
        let db = with_one_copy(dir.path());
        assert!(!just_restored(&db));
        restore(&db, &newest_good(&db).unwrap()).unwrap();
        assert!(just_restored(&db));
        clear_restored(&db);
        assert!(!just_restored(&db));
        restore(&db, &newest_good(&db).unwrap()).unwrap();
        // "Começar vazio" after that: the new database is no copy.
        set_aside(&db).unwrap();
        assert!(!just_restored(&db));
    }

    #[test]
    fn a_damaged_file_goes_a_month_later_when_a_sound_one_was_copied_since() {
        let dir = tempfile::tempdir().unwrap();
        let db = with_one_copy(dir.path());
        let damaged = damaged_dir(&db);
        let kept_for = |days: i64| {
            let since = Utc::now() - chrono::Duration::days(days);
            damaged.join(since.format(STAMP).to_string())
        };
        let (old, recent, theirs) = (kept_for(31), kept_for(29), damaged.join("meus"));
        for folder in [&old, &recent, &theirs] {
            std::fs::create_dir_all(folder).unwrap();
            std::fs::write(folder.join("buro.db"), "x").unwrap();
        }
        // Every copy is from before the damage: nothing sound came after it.
        let copy = list(&db).remove(0).path;
        let earlier = super::dir(&db).join("buro-diaria-v10-20200101T000000000Z.db");
        std::fs::rename(&copy, &earlier).unwrap();
        remove_expired_damaged(&db);
        assert!(old.exists());

        std::fs::rename(&earlier, &copy).unwrap();
        remove_expired_damaged(&db);
        assert!(!old.exists());
        assert!(recent.exists(), "its month is not over");
        assert!(theirs.exists(), "not BURO's folder");

        std::fs::remove_dir_all(&theirs).unwrap();
        std::fs::rename(&recent, kept_for(40)).unwrap();
        remove_expired_damaged(&db);
        assert!(!damaged.exists(), "gone with the last one");
    }

    #[test]
    fn a_damaged_copy_is_never_offered() {
        let dir = tempfile::tempdir().unwrap();
        let db = with_one_copy(dir.path());
        let good = list(&db).remove(0);
        let newer = super::dir(&db).join("buro-diaria-v10-20990101T000000000Z.db");
        std::fs::write(&newer, "not a database").unwrap();
        assert_eq!(list(&db)[0].path, newer);
        assert_eq!(newest_good(&db).unwrap(), good);
        let future = super::dir(&db).join("buro-diaria-v9999-20990102T000000000Z.db");
        std::fs::copy(&good.path, future).unwrap();
        assert_eq!(newest_good(&db).unwrap(), good, "this version cannot open");
    }

    #[test]
    fn daily_copies_once_a_day_and_keeps_five() {
        let dir = tempfile::tempdir().unwrap();
        let db = with_one_copy(dir.path());
        assert!(daily(&db).unwrap().is_none(), "one a day");
        let today = list(&db).remove(0);
        let folder = super::dir(&db);
        std::fs::rename(
            &today.path,
            folder.join("buro-diaria-v10-20260107T100000000Z.db"),
        )
        .unwrap();
        for d in 1..=6 {
            std::fs::write(
                folder.join(format!("buro-diaria-v10-2026010{d}T100000000Z.db")),
                "x",
            )
            .unwrap();
        }
        let old_update = folder.join("buro-antes-de-atualizar-v9-20260101T100000000Z.db");
        std::fs::write(&old_update, "x").unwrap();
        std::fs::write(folder.join("minhas-notas.txt"), "x").unwrap();
        // BURO was closed in the middle of a copy.
        std::fs::write(
            folder.join("buro-diaria-v10-20260107T100000000Z.db.partial"),
            "x",
        )
        .unwrap();
        // The app is open and writing while the copy is made.
        let live = Store::open(&db).unwrap();
        live.create_conversation("Nova").unwrap();
        assert!(daily(&db).unwrap().is_some());
        let left = list(&db);
        assert_eq!(left.len(), DAILY_KEPT);
        assert!(!folder
            .join("buro-diaria-v10-20260103T100000000Z.db")
            .exists());
        assert!(folder
            .join("buro-diaria-v10-20260104T100000000Z.db")
            .exists());
        assert!(!old_update.exists(), "an old one from before an update");
        assert!(folder.join("minhas-notas.txt").exists());
        assert!(!std::fs::read_dir(&folder).unwrap().any(|e| e
            .unwrap()
            .path()
            .extension()
            .is_some_and(|x| x == "partial")));
    }

    #[test]
    fn damage_found_by_the_daily_check_keeps_the_older_copies() {
        let dir = tempfile::tempdir().unwrap();
        let db = with_one_copy(dir.path());
        let good = list(&db).remove(0);
        let folder = super::dir(&db);
        let older = folder.join("buro-diaria-v10-20260101T100000000Z.db");
        std::fs::rename(&good.path, &older).unwrap();
        // Break the last pages (messages): the file still opens.
        let mut bytes = std::fs::read(&db).unwrap();
        let end = bytes.len();
        bytes[end - 8192..].fill(0xAA);
        std::fs::write(&db, bytes).unwrap();
        assert!(Store::open(&db).is_ok(), "opening alone does not notice");
        assert!(!damage_flagged(&db));

        assert!(daily(&db).unwrap_err().is_damaged());
        assert!(damage_flagged(&db));
        assert_eq!(list(&db).len(), 1, "no bad copy, and the good one stays");
        assert!(older.exists());
        restore(&db, &newest_good(&db).unwrap()).unwrap();
        assert!(!damage_flagged(&db));
        check(&db).unwrap();
    }
}
