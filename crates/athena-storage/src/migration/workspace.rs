//! Plan and apply an explicitly approved, additive legacy workspace import.

mod source;
mod write;

use super::{artifact, snapshot_with_acl, verified_snapshot};
use crate::{decode_error, files, sql_error, DesktopStore, Result};
use athena_core::EngineError;
use rusqlite::{params, Connection, OptionalExtension, TransactionBehavior};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeMap,
    fs::OpenOptions,
    path::{Path, PathBuf},
    time::{SystemTime, UNIX_EPOCH},
};

#[derive(Debug, Serialize)]
pub struct LegacyWorkspaceDetection {
    pub detected: bool,
    pub source_dir: String,
    pub source_dir_label: String,
    pub source_fingerprint: Option<String>,
    pub inventory: BTreeMap<String, usize>,
}

#[derive(Clone, Debug, Default, Deserialize, PartialEq, Eq, Serialize)]
pub struct MigrationCounts {
    pub projects: usize,
    pub conversations: usize,
    pub branches: usize,
    pub bots: usize,
    pub memory: usize,
    pub provider_profiles: usize,
    pub artifacts: usize,
    pub extensions: usize,
    pub permission_grants: usize,
    pub schedules: usize,
    pub legacy_archive: usize,
    pub reauth_required: usize,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Eq, Serialize)]
pub struct ReauthItem {
    pub provider_id: String,
    pub profile_name: String,
    pub reason: String,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Eq, Serialize)]
pub struct ReapprovalItem {
    pub item_kind: String,
    pub item_key: String,
    pub label: String,
    pub status: String,
}

#[derive(Debug, Serialize)]
pub struct WorkspaceMigrationPlan {
    pub source_dir_label: String,
    pub source_snapshot_sha256: String,
    pub plan_sha256: String,
    pub counts: MigrationCounts,
    pub warnings: Vec<String>,
    pub reauth_required: Vec<ReauthItem>,
    pub reapproval_required: Vec<ReapprovalItem>,
}

#[derive(Debug, Serialize)]
pub struct WorkspaceMigrationReceipt {
    pub migration_id: String,
    pub source_dir_label: String,
    pub source_fingerprint: String,
    pub source_snapshot_sha256: String,
    pub backup_path: String,
    pub backup_sha256: String,
    pub plan_sha256: String,
    pub status: String,
    pub already_migrated: bool,
    pub duplicates_created: usize,
    pub counts: MigrationCounts,
    pub foreign_key_ok: bool,
    pub quick_check_ok: bool,
    pub reauth_required: Vec<ReauthItem>,
    pub reapproval_required: Vec<ReapprovalItem>,
}

#[derive(Debug, Serialize)]
pub struct MigrationStatusSummary {
    pub runs: Vec<WorkspaceMigrationReceipt>,
    pub reauth_required: Vec<ReauthItem>,
    pub reapproval_required: Vec<ReapprovalItem>,
    pub legacy_archive_count: usize,
}

#[derive(Debug, Serialize)]
pub struct LegacyArchiveItem {
    pub seq: i64,
    pub category: String,
    pub source_id: String,
    pub reason: String,
    pub redacted_body: String,
    pub source_sha256: String,
}

#[derive(Debug, Serialize)]
pub struct LegacyArchivePage {
    pub items: Vec<LegacyArchiveItem>,
    pub total: usize,
    pub offset: usize,
    pub limit: usize,
}

#[derive(Deserialize, Serialize)]
struct Summary {
    counts: MigrationCounts,
    backup_sha256: String,
    source_fingerprint: String,
    foreign_key_ok: bool,
    quick_check_ok: bool,
}

fn approval(approve: bool) -> Result<()> {
    if approve {
        return Ok(());
    }
    Err(EngineError::new(
        "migration_approval_required",
        "Explicit approval is required to change the native workspace.",
    ))
}

fn stale() -> EngineError {
    EngineError::new(
        "migration_plan_stale",
        "The legacy workspace changed. Inspect a new plan before migrating.",
    )
}

fn missing() -> EngineError {
    EngineError::new("migration_not_found", "Workspace migration was not found.")
}

fn integrity() -> EngineError {
    EngineError::new(
        "migration_integrity",
        "The workspace failed migration integrity verification.",
    )
}

fn backup_error() -> EngineError {
    EngineError::new(
        "migration_backup_path",
        "Choose a private backup directory outside the legacy workspace.",
    )
}

fn hash(bytes: impl AsRef<[u8]>) -> String {
    format!("{:x}", Sha256::digest(bytes))
}

fn source_fingerprint(canonical_path: &Path) -> String {
    hash(canonical_path.as_os_str().as_encoded_bytes())
}

pub fn detect_legacy_workspace(data_dir: &Path) -> Result<LegacyWorkspaceDetection> {
    source::detect(data_dir)
}

pub fn plan_workspace_migration(source_dir: &Path) -> Result<WorkspaceMigrationPlan> {
    Ok(source::read(source_dir)?.plan)
}

pub fn execute_workspace_migration(
    store: &DesktopStore,
    source_dir: &Path,
    backup_dir: &Path,
    expected_plan_sha256: &str,
    approve: bool,
) -> Result<WorkspaceMigrationReceipt> {
    approval(approve)?;
    let reviewed = plan_workspace_migration(source_dir)?;
    if reviewed.plan_sha256 != expected_plan_sha256 {
        return Err(stale());
    }
    let canonical_source = source_dir.canonicalize().map_err(super::io_error)?;

    let journal = store.journal();
    if journal.path.starts_with(&canonical_source) {
        return Err(backup_error());
    }
    let mut state = journal.state()?;
    let tx = state
        .db
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .map_err(sql_error)?;
    let completed: Option<String> = tx
        .query_row(
            "SELECT migration_id FROM migration_runs
             WHERE source_snapshot_sha256=?1 AND plan_sha256=?2 AND status='completed'",
            params![reviewed.source_snapshot_sha256, reviewed.plan_sha256],
            |row| row.get(0),
        )
        .optional()
        .map_err(sql_error)?;
    if let Some(id) = completed {
        let mut receipt = read_run(&tx, &id)?;
        receipt.already_migrated = true;
        return Ok(receipt);
    }

    let backup_dir = prepare_backup_dir(backup_dir, &canonical_source, journal)?;
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(|_| backup_error())?;
    let migration_id = format!(
        "workspace-{}-{}-{}",
        now.as_nanos(),
        std::process::id(),
        &reviewed.plan_sha256[..16]
    );
    let backup = backup_dir.join(format!("{migration_id}.sqlite"));
    let snapshot = snapshot_with_acl(
        &canonical_source.join("workspace.sqlite"),
        &backup,
        journal.windows_acl_helper.as_deref(),
    )?;
    protect_backup(&backup, &backup_dir)?;
    let staged = artifact::stage_snapshot(journal, &backup)?;
    let captured = verified_snapshot(staged.path(), &snapshot.sha256, |db, _| {
        source::capture(db, source_dir)
    })?;
    if captured.plan.plan_sha256 != expected_plan_sha256
        || captured.plan.source_snapshot_sha256 != reviewed.source_snapshot_sha256
    {
        return Err(stale());
    }

    let summary = Summary {
        counts: captured.plan.counts.clone(),
        backup_sha256: snapshot.sha256,
        source_fingerprint: source_fingerprint(&canonical_source),
        foreign_key_ok: true,
        quick_check_ok: true,
    };
    tx.execute(
        "INSERT INTO migration_runs VALUES (?1,?2,?3,?4,?5,'completed',?6,?7)",
        params![
            migration_id,
            captured.plan.source_dir_label,
            captured.plan.source_snapshot_sha256,
            backup.to_str().ok_or_else(backup_error)?,
            captured.plan.plan_sha256,
            serde_json::to_string(&summary).map_err(decode_error)?,
            i64::try_from(now.as_millis()).map_err(|_| backup_error())?,
        ],
    )
    .map_err(sql_error)?;
    write::import(&tx, &migration_id, captured)?;
    integrity_gate(&tx)?;
    write::verify_editions(&tx, &migration_id)?;
    let receipt = read_run(&tx, &migration_id)?;
    tx.commit().map_err(sql_error)?;
    Ok(receipt)
}

fn prepare_backup_dir(path: &Path, source: &Path, journal: &crate::Store) -> Result<PathBuf> {
    let path = std::path::absolute(path).map_err(|_| backup_error())?;
    let leaf = path.file_name().ok_or_else(backup_error)?;
    let parent = path
        .parent()
        .ok_or_else(backup_error)?
        .canonicalize()
        .map_err(|_| backup_error())?;
    let candidate = parent.join(leaf);
    if candidate.starts_with(source) {
        return Err(backup_error());
    }
    let directory =
        files::private_directory(&candidate, true, journal.windows_acl_helper.as_deref())?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        if directory
            .metadata()
            .map_err(super::io_error)?
            .permissions()
            .mode()
            & 0o077
            != 0
        {
            return Err(backup_error());
        }
    }
    if directory.starts_with(source) {
        return Err(backup_error());
    }
    Ok(directory)
}

fn protect_backup(backup: &Path, directory: &Path) -> Result<()> {
    let file = OpenOptions::new()
        .read(true)
        .write(true)
        .open(backup)
        .map_err(super::io_error)?;
    let mut permissions = file.metadata().map_err(super::io_error)?.permissions();
    permissions.set_readonly(true);
    file.set_permissions(permissions).map_err(super::io_error)?;
    file.sync_all().map_err(super::io_error)?;
    #[cfg(unix)]
    {
        std::fs::File::open(directory)
            .and_then(|dir| dir.sync_all())
            .map_err(super::io_error)?;
        std::fs::File::open(directory.parent().ok_or_else(backup_error)?)
            .and_then(|dir| dir.sync_all())
            .map_err(super::io_error)?;
    }
    #[cfg(not(unix))]
    let _ = directory;
    Ok(())
}

fn integrity_gate(db: &Connection) -> Result<()> {
    let orphans: bool = db
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM pragma_foreign_key_check)",
            [],
            |r| r.get(0),
        )
        .map_err(sql_error)?;
    let quick_check: String = db
        .query_row("PRAGMA quick_check", [], |r| r.get(0))
        .map_err(sql_error)?;
    if orphans || quick_check != "ok" {
        return Err(integrity());
    }
    Ok(())
}

pub fn verify_workspace_migration(
    store: &DesktopStore,
    migration_id: &str,
) -> Result<WorkspaceMigrationReceipt> {
    let journal = store.journal();
    let mut state = journal.state()?;
    let tx = state.db.transaction().map_err(sql_error)?;
    let receipt = read_run(&tx, migration_id)?;
    let staged = artifact::stage_snapshot(journal, Path::new(&receipt.backup_path))?;
    super::validate(staged.path(), &receipt.backup_sha256)?;
    integrity_gate(&tx)?;
    if receipt.status == "completed" {
        write::verify_editions(&tx, migration_id)?;
    }
    Ok(receipt)
}

pub fn rollback_workspace_migration(
    store: &DesktopStore,
    migration_id: &str,
    approve: bool,
) -> Result<WorkspaceMigrationReceipt> {
    approval(approve)?;
    let mut state = store.journal().state()?;
    let tx = state
        .db
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .map_err(sql_error)?;
    let prior = read_run(&tx, migration_id)?;
    if prior.status == "rolled_back" {
        return Ok(prior);
    }
    if prior.status != "completed" {
        return Err(EngineError::new(
            "migration_not_completed",
            "Only a completed migration can be rolled back.",
        ));
    }

    write::undo(&tx, migration_id)?;
    tx.execute(
        "UPDATE migration_runs SET status='rolled_back' WHERE migration_id=?1",
        [migration_id],
    )
    .map_err(sql_error)?;
    integrity_gate(&tx)?;
    let receipt = read_run(&tx, migration_id)?;
    tx.commit().map_err(sql_error)?;
    Ok(receipt)
}

fn rows<T>(
    db: &Connection,
    sql: &str,
    args: impl rusqlite::Params,
    read: impl FnMut(&rusqlite::Row<'_>) -> rusqlite::Result<T>,
) -> Result<Vec<T>> {
    let mut stmt = db.prepare(sql).map_err(sql_error)?;
    let result = stmt.query_map(args, read).map_err(sql_error)?;
    result.collect::<rusqlite::Result<_>>().map_err(sql_error)
}

fn reauth(db: &Connection, id: Option<&str>) -> Result<Vec<ReauthItem>> {
    rows(
        db,
        "SELECT provider_id,profile_name,reason FROM migration_reauth_items
         WHERE resolved=0 AND (?1 IS NULL OR migration_id=?1) ORDER BY migration_id,provider_id,profile_name",
        [id],
        |row| Ok(ReauthItem { provider_id: row.get(0)?, profile_name: row.get(1)?, reason: row.get(2)? }),
    )
}

fn reapproval(db: &Connection, id: Option<&str>) -> Result<Vec<ReapprovalItem>> {
    rows(
        db,
        "SELECT item_kind,item_key,label,status FROM migration_reapproval_items
         WHERE (?1 IS NULL OR migration_id=?1) ORDER BY migration_id,item_kind,item_key",
        [id],
        |row| {
            Ok(ReapprovalItem {
                item_kind: row.get(0)?,
                item_key: row.get(1)?,
                label: row.get(2)?,
                status: row.get(3)?,
            })
        },
    )
}

fn read_run(db: &Connection, migration_id: &str) -> Result<WorkspaceMigrationReceipt> {
    let (source_dir_label, source_snapshot_sha256, backup_path, plan_sha256, status, summary): (
        String, String, String, String, String, String,
    ) = db.query_row(
        "SELECT source_dir_label,source_snapshot_sha256,backup_path,plan_sha256,status,summary_json
         FROM migration_runs WHERE migration_id=?1",
        [migration_id],
        |row| Ok((row.get(0)?,row.get(1)?,row.get(2)?,row.get(3)?,row.get(4)?,row.get(5)?)),
    ).optional().map_err(sql_error)?.ok_or_else(missing)?;
    let summary: Summary = serde_json::from_str(&summary).map_err(decode_error)?;
    Ok(WorkspaceMigrationReceipt {
        migration_id: migration_id.to_owned(),
        source_dir_label,
        source_fingerprint: summary.source_fingerprint,
        source_snapshot_sha256,
        backup_path,
        backup_sha256: summary.backup_sha256,
        plan_sha256,
        status,
        already_migrated: false,
        duplicates_created: 0,
        counts: summary.counts,
        foreign_key_ok: summary.foreign_key_ok,
        quick_check_ok: summary.quick_check_ok,
        reauth_required: reauth(db, Some(migration_id))?,
        reapproval_required: reapproval(db, Some(migration_id))?,
    })
}

pub fn migration_status(store: &DesktopStore) -> Result<MigrationStatusSummary> {
    let mut state = store.journal().state()?;
    let tx = state.db.transaction().map_err(sql_error)?;
    let ids: Vec<String> = rows(
        &tx,
        "SELECT migration_id FROM migration_runs ORDER BY created_at_ms DESC,migration_id DESC",
        [],
        |row| row.get(0),
    )?;
    let runs = ids
        .iter()
        .map(|id| read_run(&tx, id))
        .collect::<Result<_>>()?;
    Ok(MigrationStatusSummary {
        runs,
        reauth_required: reauth(&tx, None)?,
        reapproval_required: reapproval(&tx, None)?,
        legacy_archive_count: usize::try_from(
            tx.query_row("SELECT count(*) FROM migration_legacy_archive", [], |r| {
                r.get::<_, i64>(0)
            })
            .map_err(sql_error)?,
        )
        .map_err(|_| integrity())?,
    })
}

pub fn list_legacy_archive(
    store: &DesktopStore,
    migration_id: &str,
    offset: usize,
    limit: usize,
) -> Result<LegacyArchivePage> {
    let error = || {
        EngineError::new(
            "migration_archive_page",
            "Archive pages contain between 1 and 100 records.",
        )
    };
    let sql_offset = i64::try_from(offset).map_err(|_| error())?;
    if !(1..=100).contains(&limit) {
        return Err(error());
    }
    let mut state = store.journal().state()?;
    let tx = state.db.transaction().map_err(sql_error)?;
    if !tx
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM migration_runs WHERE migration_id=?1)",
            [migration_id],
            |r| r.get::<_, bool>(0),
        )
        .map_err(sql_error)?
    {
        return Err(missing());
    }
    let total = tx
        .query_row(
            "SELECT count(*) FROM migration_items WHERE migration_id=?1 AND category='archive'",
            [migration_id],
            |r| r.get::<_, i64>(0),
        )
        .map_err(sql_error)?;
    let items = rows(
        &tx,
        "SELECT a.seq,a.category,a.source_id,a.reason,a.redacted_body,a.source_sha256
         FROM migration_items i JOIN migration_legacy_archive a ON a.seq=CAST(i.native_ref AS INTEGER)
         WHERE i.migration_id=?1 AND i.category='archive' ORDER BY a.seq LIMIT ?2 OFFSET ?3",
        params![migration_id, limit as i64, sql_offset],
        |row| Ok(LegacyArchiveItem {
            seq: row.get(0)?, category: row.get(1)?, source_id: row.get(2)?,
            reason: row.get(3)?, redacted_body: row.get(4)?, source_sha256: row.get(5)?,
        }),
    )?;
    Ok(LegacyArchivePage {
        items,
        total: usize::try_from(total).map_err(|_| integrity())?,
        offset,
        limit,
    })
}
