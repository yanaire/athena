CREATE TABLE IF NOT EXISTS migration_runs (
    migration_id TEXT PRIMARY KEY,
    source_dir_label TEXT NOT NULL,
    source_snapshot_sha256 TEXT NOT NULL,
    backup_path TEXT NOT NULL,
    plan_sha256 TEXT NOT NULL,
    status TEXT NOT NULL CHECK (status IN ('completed', 'rolled_back', 'failed')),
    summary_json TEXT NOT NULL,
    created_at_ms INTEGER NOT NULL
) STRICT;
CREATE UNIQUE INDEX IF NOT EXISTS migration_completed_plan
    ON migration_runs(source_snapshot_sha256, plan_sha256) WHERE status = 'completed';

CREATE TABLE IF NOT EXISTS migration_items (
    migration_id TEXT NOT NULL REFERENCES migration_runs(migration_id),
    source_key TEXT NOT NULL,
    category TEXT NOT NULL,
    native_ref TEXT NOT NULL,
    sha256 TEXT,
    PRIMARY KEY (migration_id, source_key)
) STRICT;

CREATE TABLE IF NOT EXISTS migration_reauth_items (
    id TEXT PRIMARY KEY,
    migration_id TEXT NOT NULL REFERENCES migration_runs(migration_id),
    provider_id TEXT NOT NULL,
    profile_name TEXT NOT NULL,
    reason TEXT NOT NULL,
    resolved INTEGER NOT NULL DEFAULT 0 CHECK (resolved IN (0, 1))
) STRICT;

CREATE TABLE IF NOT EXISTS migration_reapproval_items (
    id TEXT PRIMARY KEY,
    migration_id TEXT NOT NULL REFERENCES migration_runs(migration_id),
    item_kind TEXT NOT NULL,
    item_key TEXT NOT NULL,
    label TEXT NOT NULL,
    status TEXT NOT NULL DEFAULT 'disabled_pending_approval'
        CHECK (status IN ('disabled_pending_approval', 'approved', 'rejected'))
) STRICT;

-- Legacy extensions stay outside the loader's executable package registry.
CREATE TABLE IF NOT EXISTS migration_quarantined_extensions (
    id TEXT PRIMARY KEY REFERENCES migration_reapproval_items(id) ON DELETE CASCADE,
    enabled INTEGER NOT NULL DEFAULT 0 CHECK (enabled = 0)
) STRICT;

CREATE TABLE IF NOT EXISTS migration_legacy_archive (
    seq INTEGER PRIMARY KEY AUTOINCREMENT,
    migration_id TEXT NOT NULL REFERENCES migration_runs(migration_id),
    category TEXT NOT NULL,
    source_id TEXT NOT NULL,
    reason TEXT NOT NULL,
    redacted_body TEXT NOT NULL,
    source_sha256 TEXT NOT NULL,
    UNIQUE (source_id, source_sha256)
) STRICT;
