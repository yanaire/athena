CREATE TABLE IF NOT EXISTS desktop_projects (
    seq INTEGER PRIMARY KEY,
    id TEXT NOT NULL UNIQUE,
    name TEXT NOT NULL,
    model TEXT,
    model_tools INTEGER NOT NULL DEFAULT 0 CHECK (model_tools IN (0, 1)),
    active_session TEXT,
    FOREIGN KEY (id, active_session) REFERENCES desktop_sessions(project, session)
) STRICT;
CREATE TABLE IF NOT EXISTS desktop_sessions (
    seq INTEGER PRIMARY KEY,
    session TEXT NOT NULL UNIQUE REFERENCES sessions(session),
    project TEXT NOT NULL REFERENCES desktop_projects(id),
    name TEXT NOT NULL,
    UNIQUE (project, session)
) STRICT;
CREATE TABLE IF NOT EXISTS desktop_selection (
    singleton INTEGER PRIMARY KEY CHECK (singleton = 1),
    project TEXT REFERENCES desktop_projects(id)
) STRICT;
INSERT OR IGNORE INTO desktop_selection(singleton) VALUES (1);

CREATE TABLE IF NOT EXISTS desktop_model_bindings (
    project TEXT PRIMARY KEY REFERENCES desktop_projects(id),
    binding TEXT NOT NULL
) STRICT;
CREATE TABLE IF NOT EXISTS desktop_project_reasoning (
    project TEXT PRIMARY KEY REFERENCES desktop_model_bindings(project) ON DELETE CASCADE,
    reasoning_level TEXT NOT NULL
) STRICT;

CREATE TABLE IF NOT EXISTS desktop_project_descriptions (
    project TEXT PRIMARY KEY REFERENCES desktop_projects(id) ON DELETE CASCADE,
    description TEXT NOT NULL
) STRICT;
CREATE TABLE IF NOT EXISTS desktop_appearance_preferences (
    singleton INTEGER PRIMARY KEY CHECK (singleton = 1),
    preferences TEXT NOT NULL
) STRICT;

-- Internal worker journals retain their runtime receipts outside the user's conversation list.
CREATE TABLE IF NOT EXISTS desktop_internal_sessions (
    session TEXT PRIMARY KEY REFERENCES desktop_sessions(session),
    parent_run TEXT REFERENCES runs(run)
) STRICT;
