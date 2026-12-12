//! One-way, offline import of a single project. Work only on disposable copies.
//! The destination appears only after every edition has been checked.
use anyhow::{Context, Result, ensure};
use athena_panel::host::ResearchSession;
use athena_storage::{
    DesktopStore,
    publication::{MAX_PUBLICATION_BYTES, Publication},
};
use clap::Parser;
use rusqlite::{Connection, OpenFlags, params};
use sha2::{Digest, Sha256};
use std::{
    fs,
    path::{Path, PathBuf},
    time::SystemTime,
};
use t3_server::{NativeHost, Options};

#[derive(Parser)]
#[command(about = "Copy one project from a stopped Athena web profile to a new native profile")]
struct Args {
    /// Athena web --base-dir, e.g. ~/.athena-t3
    #[arg(long)]
    from: PathBuf,
    /// The existing project's actual working directory
    #[arg(long)]
    project: PathBuf,
    /// A new, nonexistent profile outside the web profile
    #[arg(long)]
    into: PathBuf,
    /// Optional .athenashelf file from this project's browser bookshelf
    #[arg(long)]
    books: Option<PathBuf>,
    /// Validate the entire migration without keeping the native copy
    #[arg(long)]
    check: bool,
}

const PROJECT: &str = "lab";
const CHAT: &str = "chat";

fn private_dir(path: &Path) -> Result<()> {
    let mut builder = fs::DirBuilder::new();
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        builder.mode(0o700);
    }
    builder.create(path)?;
    Ok(())
}

fn stamp(path: &Path) -> Result<Option<(u64, SystemTime)>> {
    ensure!(
        !path.is_symlink(),
        "Profile files cannot be symbolic links."
    );
    if !path.try_exists()? {
        return Ok(None);
    }
    let meta = path.metadata()?;
    ensure!(meta.is_file(), "Expected a profile file.");
    Ok(Some((meta.len(), meta.modified()?)))
}

type Stamp = (PathBuf, Option<(u64, SystemTime)>);
fn unchanged(files: &[Stamp]) -> Result<()> {
    for (path, before) in files {
        ensure!(
            stamp(path)? == *before,
            "The source changed. Stop the web application and retry."
        );
    }
    Ok(())
}

/// SQLite is never opened against the original. In particular, it cannot
/// checkpoint the source WAL or create a shared-memory file beside it.
fn snapshot(source: &Path, dest: &Path, watched: &mut Vec<Stamp>) -> Result<()> {
    let start = watched.len();
    for ext in ["", "-wal", "-journal"] {
        let mut name = source.as_os_str().to_os_string();
        name.push(ext);
        let src = PathBuf::from(name);
        let before = stamp(&src)?;
        ensure!(
            !ext.is_empty() || before.is_some(),
            "Missing source database."
        );
        watched.push((src, before));
    }
    for (src, meta) in &watched[start..] {
        if meta.is_none() {
            continue;
        }
        let filename = src.file_name().context("Missing SQLite name")?;
        let path = dest.with_file_name(filename);
        fs::copy(src, &path)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(path, fs::Permissions::from_mode(0o600))?;
        }
    }
    unchanged(&watched[start..])?;
    let db = Connection::open_with_flags(dest, OpenFlags::SQLITE_OPEN_READ_WRITE)?;
    db.execute_batch(
        "PRAGMA trusted_schema=OFF; PRAGMA wal_checkpoint(TRUNCATE); PRAGMA journal_mode=DELETE;",
    )?;
    let check: String = db.query_row("PRAGMA quick_check", [], |r| r.get(0))?;
    ensure!(check == "ok", "The source snapshot is not consistent.");
    Ok(())
}

fn read_only(path: &Path) -> Result<Connection> {
    // macOS temp folders may live under /var -> /private/var. Resolve only
    // the parent. SQLite still refuses to follow a link at the database name.
    let file = path
        .parent()
        .context("Missing parent.")?
        .canonicalize()?
        .join(path.file_name().context("Missing database name.")?);
    let db = Connection::open_with_flags(
        file,
        OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NOFOLLOW,
    )?;
    db.execute_batch("PRAGMA trusted_schema=OFF; PRAGMA query_only=ON;")?;
    Ok(db)
}

fn has_table(db: &Connection, name: &str) -> Result<bool> {
    Ok(db.query_row(
        "SELECT EXISTS(SELECT 1 FROM sqlite_schema WHERE type='table' AND name=?)",
        [name],
        |r| r.get(0),
    )?)
}

/// Start with a fresh store. Copy only published editions, the chat binding of
/// explicitly selected inputs and minimal historical producer identifiers.
/// No plugin policies, provider settings, schedules or running jobs migrate.
fn copy_research(backup: &Path, dest: &Path) -> Result<usize> {
    let src = read_only(backup)?;
    let id: i64 = src.query_row("PRAGMA application_id", [], |row| row.get(0))?;
    let version: i64 = src.query_row("PRAGMA user_version", [], |row| row.get(0))?;
    ensure!(
        id == 0x4154_4841 && version == 1,
        "Unsupported Athena store."
    );
    let valid: bool = src.query_row(
        "SELECT EXISTS(SELECT 1 FROM desktop_sessions WHERE project=? AND session=?)",
        [PROJECT, CHAT],
        |r| r.get(0),
    )?;
    ensure!(valid, "This is not an Athena chat store.");
    if !has_table(&src, "native_publications")? {
        return Ok(0);
    }
    let attachments = has_table(&src, "native_chat_attachments")?;
    let store = DesktopStore::open(dest, None)?;
    store.create_project_with_setup(PROJECT, PROJECT, None, Some((CHAT, CHAT)))?;
    let db = Connection::open_with_flags(dest, OpenFlags::SQLITE_OPEN_READ_WRITE)?;
    db.execute_batch("PRAGMA foreign_keys=ON; PRAGMA trusted_schema=OFF;")?;
    let mut query = src.prepare(
        "SELECT name, version, media_type, digest,
        CASE WHEN length(bytes)<=? THEN bytes END, session, run, created_at
        FROM native_publications WHERE project=? ORDER BY name,version",
    )?;
    let mut rows = query.query(params![MAX_PUBLICATION_BYTES as i64, PROJECT])?;
    let mut count = 0;
    while let Some(row) = rows.next()? {
        let name: String = row.get(0)?;
        let version: i64 = row.get(1)?;
        let media: String = row.get(2)?;
        let hash: String = row.get(3)?;
        let bytes: Vec<u8> = row
            .get::<_, Option<_>>(4)?
            .context("Oversize publication.")?;
        let session: Option<String> = row.get(5)?;
        let run: Option<String> = row.get(6)?;
        let created: i64 = row.get(7)?;
        let selected = attachments
            && src.query_row(
                "SELECT EXISTS(
            SELECT 1 FROM native_chat_attachments
            WHERE project=? AND session=? AND name=? AND version=?)",
                params![PROJECT, CHAT, &name, version],
                |r| r.get::<_, bool>(0),
            )?;
        let edition = if selected {
            ensure!(
                session.is_none() && run.is_none(),
                "An attachment cannot be an execution."
            );
            store.publish_chat_attachment(
                PROJECT,
                CHAT,
                Publication {
                    name: &name,
                    media_type: &media,
                    bytes: &bytes,
                },
            )?
        } else {
            store.publish(PROJECT, &name, &media, None, &bytes)?
        };
        ensure!(
            edition.sha256 == hash && edition.version == u64::try_from(version)?,
            "An edition is missing or changed. Migration stopped."
        );
        // Recreate only the non-runnable history referenced by this edition.
        // Receipts contain the original run identity and must match exactly.
        if let Some(id) = run.as_deref() {
            ensure!(
                session.as_deref() == Some(CHAT),
                "Unknown producer session."
            );
            let state: String = src.query_row(
                "SELECT state FROM runs WHERE run=? AND session=?",
                [id, CHAT],
                |row| row.get(0),
            )?;
            let state = if state == "running" {
                "run.interrupted"
            } else {
                &state
            };
            db.execute(
                "INSERT OR IGNORE INTO runs(run,session,state) VALUES(?,?,?)",
                [id, CHAT, state],
            )?;
        } else {
            ensure!(session.is_none(), "Missing producer run.");
        }
        let changed = db.execute(
            "UPDATE native_publications SET session=?,run=?,created_at=?
            WHERE project=? AND name=? AND version=? AND digest=?",
            params![session, run, created, PROJECT, name, version, hash],
        )?;
        ensure!(changed == 1, "Missing restored edition.");
        count += 1;
    }
    Ok(count)
}

async fn migrate(args: Args) -> Result<()> {
    let project = args
        .project
        .canonicalize()
        .context("Choose an existing project.")?;
    ensure!(project.is_dir(), "Choose a project directory.");
    let source = args.from.canonicalize()?;
    let userdata = source.join("userdata");
    ensure!(
        userdata.is_dir() && !userdata.is_symlink(),
        "Select an Athena web profile."
    );
    let absolute = std::path::absolute(&args.into)?;
    let parent = absolute
        .parent()
        .context("Missing destination parent.")?
        .canonicalize()?;
    let into = parent.join(absolute.file_name().context("Missing destination name.")?);
    ensure!(
        !into.starts_with(&source) && !source.starts_with(&into),
        "Use separate profiles."
    );
    ensure!(
        !into.is_symlink() && !into.try_exists()?,
        "The destination must not already exist."
    );
    if let Some(home) = std::env::home_dir() {
        for name in [".t3", ".t3-rust"] {
            let dir = home.join(name);
            let dir = dir.canonicalize().unwrap_or(dir);
            ensure!(
                !source.starts_with(&dir) && !into.starts_with(&dir),
                "Use dedicated Athena profiles."
            );
        }
    }
    let tmp = tempfile::Builder::new()
        .prefix(".athena-import-")
        .tempdir_in(&parent)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(tmp.path(), fs::Permissions::from_mode(0o700))?;
    }
    let stage = tmp.path().join("profile");
    let mut watched = Vec::new();
    let db = tmp.path().join("statev2.sqlite");
    snapshot(&userdata.join("statev2.sqlite"), &db, &mut watched)?;
    let mut options = Options::new(project.clone(), stage.clone());
    options.import_t3 = Some(db);
    let host = NativeHost::start(options).await?;
    let project_id = host.workspace().initial()["bootstrapProjectId"]
        .as_str()
        .context("Missing imported project.")?
        .to_owned();
    host.stop().await?;
    // Native T3 defines the set of threads actually retained by the importer.
    let threads = {
        let db = read_only(&stage.join("t3-code.sqlite"))?;
        let mut q =
            db.prepare("SELECT id FROM threads WHERE project=? AND summary->>'deletedAt' IS NULL")?;
        q.query_map([&project_id], |r| r.get::<_, String>(0))?
            .collect::<rusqlite::Result<Vec<_>>>()?
    };
    let data = stage.join("userdata");
    private_dir(&data)?;
    let mut studies = 0;
    let mut editions = 0;
    let mut outputs = 0;
    for thread in &threads {
        let dir = format!("athena-chat-{:x}", Sha256::digest(thread.as_bytes()));
        let existing = userdata.join(&dir);
        ensure!(
            !existing.is_symlink(),
            "A conversation cannot be a symbolic link."
        );
        let old = existing.join("native.db");
        if !old.try_exists()? {
            watched.push((old, None));
            continue;
        }
        let scratch = tempfile::tempdir_in(tmp.path())?;
        let backup = scratch.path().join("native.db");
        snapshot(&old, &backup, &mut watched)?;
        let dest = data.join(&dir);
        private_dir(&dest)?;
        editions += copy_research(&backup, &dest.join("native.db"))?;
        let session = ResearchSession::from_t3_home(&stage, thread)?;
        let index = session.outputs().await?;
        for receipt in &index.outputs {
            session.open(receipt).await?;
            outputs += 1;
        }
        studies += usize::from(index.study.is_some());
    }
    if let Some(path) = args.books {
        let shelf = athena_t3_native::views::Shelf::new(&stage, &project_id)?;
        let count = shelf.import_archive(&path)?;
        println!(
            "서재 {count}권 확인 · 같은 문서는 책갈피를 합쳐 {}권 보관",
            shelf.entries()?.len()
        );
    }
    unchanged(&watched)?;
    println!(
        "대화 {}개 · 연구 {studies}건 · 결과물 {outputs}개 · 입력과 체크포인트 포함 {editions}개 버전 확인",
        threads.len()
    );
    if args.check {
        println!("검사를 마쳤습니다. 새 프로필은 아직 저장하지 않았습니다.");
        return Ok(());
    }
    ensure!(
        !into.is_symlink() && !into.try_exists()?,
        "The destination appeared during the import."
    );
    fs::rename(&stage, &into)?;
    println!("저장 위치 {}", into.display());
    println!("프로젝트 {}", project.display());
    Ok(())
}

#[tokio::main]
async fn main() -> Result<()> {
    migrate(Args::parse()).await
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn selected_inputs_and_receipts_survive_but_grants_and_live_runs_do_not() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let original = tmp.path().join("web.db");
        let restored = tmp.path().join("rust.db");
        let store = DesktopStore::open(&original, None)?;
        store.create_project_with_setup(PROJECT, PROJECT, None, Some((CHAT, CHAT)))?;
        let selected = store.publish_chat_attachment(
            PROJECT,
            CHAT,
            Publication {
                name: "observations.csv",
                media_type: "text/csv",
                bytes: b"t,x\n0,5\n1,9",
            },
        )?;
        let one = store.publish(PROJECT, "answer.txt", "text/plain", None, b"initial")?;
        let two = store.publish(PROJECT, "answer.txt", "text/plain", None, b"measured")?;
        drop(store);
        let db = Connection::open(&original)?;
        db.execute_batch(
            "INSERT INTO native_engineering_policies VALUES ('lab','example',1,'{}');
            INSERT INTO runs VALUES ('test-run','chat','running');
            UPDATE native_publications SET session='chat',run='test-run'
              WHERE name='answer.txt' AND version=2;",
        )?;
        drop(db);
        assert_eq!(copy_research(&original, &restored)?, 3);
        let new = DesktopStore::open_existing(&restored)?;
        assert_eq!(
            new.chat_attachment_receipt(PROJECT, CHAT, &selected.name, 1, &selected.sha256)?,
            selected
        );
        assert_eq!(new.publication(PROJECT, &one.name, one.version)?.0, one);
        let (saved, bytes) = new.publication(PROJECT, &two.name, two.version)?;
        assert_eq!(bytes, b"measured");
        assert_eq!(saved.sha256, two.sha256);
        assert_eq!(saved.run.as_deref(), Some("test-run"));
        let db = read_only(&restored)?;
        let state: String = db.query_row("SELECT state FROM runs", [], |row| row.get(0))?;
        assert_eq!(state, "run.interrupted");
        let count: i64 = db.query_row(
            "SELECT COUNT(*) FROM native_engineering_policies",
            [],
            |row| row.get(0),
        )?;
        assert_eq!(count, 0);
        Ok(())
    }

    #[test]
    fn rejects_changed_bytes_and_unrelated_databases() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let original = tmp.path().join("web.db");
        let store = DesktopStore::open(&original, None)?;
        store.create_project_with_setup(PROJECT, PROJECT, None, Some((CHAT, CHAT)))?;
        store.publish(PROJECT, "test.txt", "text/plain", None, b"result")?;
        drop(store);
        let db = Connection::open(&original)?;
        db.execute_batch("UPDATE native_publications SET bytes=x'0001';")?;
        assert!(copy_research(&original, &tmp.path().join("attempt1.db")).is_err());
        db.execute_batch("PRAGMA application_id=0;")?;
        assert!(copy_research(&original, &tmp.path().join("attempt2.db")).is_err());
        Ok(())
    }

    #[cfg(unix)]
    #[test]
    fn linked_database_is_not_an_import_source() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let db = tmp.path().join("database.sqlite");
        let link = tmp.path().join("link.sqlite");
        drop(Connection::open(&db)?);
        std::os::unix::fs::symlink(db, &link)?;
        assert!(read_only(&link).is_err() && stamp(&link).is_err());
        Ok(())
    }
    #[test]
    fn offline_snapshot_keeps_wal_rows_and_rejects_later_changes() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let path = tmp.path().join("statev2.sqlite");
        let db = Connection::open(&path)?;
        db.execute_batch(
            "PRAGMA journal_mode=WAL; CREATE TABLE test(v INTEGER); INSERT INTO test VALUES (42);",
        )?;
        let isolated = tempfile::tempdir_in(tmp.path())?;
        let copy = isolated.path().join("statev2.sqlite");
        let mut files = Vec::new();
        snapshot(&path, &copy, &mut files)?;
        let value: i64 = read_only(&copy)?.query_row("SELECT v FROM test", [], |row| row.get(0))?;
        assert_eq!(value, 42);
        db.execute_batch("INSERT INTO test VALUES(7);")?;
        assert!(unchanged(&files).is_err());
        Ok(())
    }
}
