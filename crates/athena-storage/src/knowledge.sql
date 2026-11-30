CREATE TABLE IF NOT EXISTS project_memory (
    project TEXT PRIMARY KEY REFERENCES desktop_projects(id),
    body TEXT NOT NULL
) STRICT;
CREATE TABLE IF NOT EXISTS knowledge_notes (
    id INTEGER PRIMARY KEY,
    request_id TEXT NOT NULL,
    project TEXT NOT NULL REFERENCES desktop_projects(id),
    bot TEXT,
    session TEXT NOT NULL,
    title TEXT NOT NULL,
    body TEXT NOT NULL,
    source TEXT,
    pinned INTEGER NOT NULL DEFAULT 0 CHECK(pinned IN (0,1)),
    revision INTEGER NOT NULL DEFAULT 1,
    created_at INTEGER NOT NULL DEFAULT(unixepoch()),
    UNIQUE(project,request_id),
    FOREIGN KEY(project,session) REFERENCES desktop_sessions(project,session),
    FOREIGN KEY(project,bot) REFERENCES bots(project,id)
) STRICT;
CREATE INDEX IF NOT EXISTS knowledge_scope ON knowledge_notes(project,bot,id);
