CREATE TABLE IF NOT EXISTS native_reminder_schedules (
    id TEXT PRIMARY KEY,
    project TEXT NOT NULL REFERENCES desktop_projects(id),
    message TEXT NOT NULL,
    interval_seconds INTEGER NOT NULL CHECK (interval_seconds > 0),
    next_due_at INTEGER NOT NULL CHECK (next_due_at >= 0),
    enabled INTEGER NOT NULL DEFAULT 1 CHECK (enabled IN (0, 1))
) STRICT;
CREATE INDEX IF NOT EXISTS native_reminder_due
    ON native_reminder_schedules(next_due_at, id) WHERE enabled=1;
CREATE INDEX IF NOT EXISTS native_reminder_scope ON native_reminder_schedules(project, id);
CREATE TABLE IF NOT EXISTS native_reminder_occurrences (
    seq INTEGER PRIMARY KEY,
    schedule TEXT NOT NULL REFERENCES native_reminder_schedules(id),
    due_at INTEGER NOT NULL CHECK (due_at >= 0),
    recorded_at INTEGER NOT NULL CHECK (recorded_at >= due_at),
    UNIQUE(schedule, due_at)
) STRICT;
