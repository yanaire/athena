CREATE TABLE IF NOT EXISTS native_engineering_policies (
    project TEXT NOT NULL REFERENCES desktop_projects(id),
    plugin TEXT NOT NULL,
    revision INTEGER NOT NULL CHECK (revision > 0),
    policy TEXT NOT NULL,
    PRIMARY KEY(project, plugin)
) STRICT;
CREATE TABLE IF NOT EXISTS native_engineering_executions (
    id TEXT PRIMARY KEY,
    project TEXT NOT NULL,
    session TEXT NOT NULL,
    run TEXT NOT NULL REFERENCES runs(run),
    idempotency_key TEXT NOT NULL,
    intent TEXT NOT NULL,
    result TEXT NOT NULL,
    UNIQUE(project, session, idempotency_key),
    FOREIGN KEY(project, session) REFERENCES desktop_sessions(project, session)
) STRICT;
