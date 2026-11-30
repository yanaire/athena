CREATE TABLE IF NOT EXISTS native_measurement_schedules (
    id TEXT PRIMARY KEY,
    project TEXT NOT NULL REFERENCES desktop_projects(id),
    plan_version INTEGER NOT NULL CHECK (plan_version > 0),
    plan_sha256 TEXT NOT NULL CHECK (length(plan_sha256) = 64),
    interval_seconds INTEGER NOT NULL CHECK (interval_seconds > 0),
    next_due_at INTEGER NOT NULL CHECK (next_due_at >= 0),
    enabled INTEGER NOT NULL DEFAULT 1 CHECK (enabled IN (0, 1))
) STRICT;
CREATE INDEX IF NOT EXISTS native_measurement_due
    ON native_measurement_schedules(next_due_at,id) WHERE enabled=1;
CREATE INDEX IF NOT EXISTS native_measurement_scope
    ON native_measurement_schedules(project,id);
CREATE TABLE IF NOT EXISTS native_measurement_occurrences (
    seq INTEGER PRIMARY KEY,
    schedule TEXT NOT NULL REFERENCES native_measurement_schedules(id),
    due_at INTEGER NOT NULL CHECK (due_at >= 0),
    recorded_at INTEGER NOT NULL CHECK (recorded_at >= due_at),
    outcome TEXT NOT NULL,
    UNIQUE(schedule,due_at)
) STRICT;
