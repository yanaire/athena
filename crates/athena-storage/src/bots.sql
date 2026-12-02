CREATE TABLE IF NOT EXISTS bots (
    project TEXT NOT NULL REFERENCES desktop_projects(id),
    id TEXT NOT NULL,
    PRIMARY KEY (project, id)
) STRICT;
CREATE TABLE IF NOT EXISTS bot_profiles (
    project TEXT NOT NULL,
    bot TEXT NOT NULL,
    revision INTEGER NOT NULL CHECK (revision > 0),
    name TEXT NOT NULL,
    role TEXT NOT NULL CHECK (role IN ('overall', 'mission', 'worker', 'reviewer')),
    instructions TEXT NOT NULL,
    enabled INTEGER NOT NULL CHECK (enabled IN (0, 1)),
    PRIMARY KEY (project, bot, revision),
    FOREIGN KEY (project, bot) REFERENCES bots(project, id)
) STRICT;
CREATE TABLE IF NOT EXISTS bot_memory (
    project TEXT NOT NULL,
    bot TEXT NOT NULL,
    body TEXT NOT NULL,
    PRIMARY KEY (project, bot),
    FOREIGN KEY (project, bot) REFERENCES bots(project, id)
) STRICT;
CREATE TABLE IF NOT EXISTS bot_models (
    project TEXT NOT NULL,
    bot TEXT NOT NULL,
    model TEXT NOT NULL,
    tools INTEGER NOT NULL CHECK (tools IN (0, 1)),
    PRIMARY KEY (project, bot),
    FOREIGN KEY (project, bot) REFERENCES bots(project, id)
) STRICT;
CREATE TABLE IF NOT EXISTS bot_route_settings (
    project TEXT NOT NULL,
    bot TEXT NOT NULL,
    revision INTEGER NOT NULL,
    provider_profile_id TEXT,
    reasoning_level TEXT,
    PRIMARY KEY (project, bot, revision),
    FOREIGN KEY (project, bot, revision) REFERENCES bot_profiles(project, bot, revision)
) STRICT;
CREATE TABLE IF NOT EXISTS bot_deliveries (
    seq INTEGER PRIMARY KEY,
    task TEXT NOT NULL UNIQUE,
    project TEXT NOT NULL,
    session TEXT NOT NULL,
    target TEXT NOT NULL,
    profile_revision INTEGER NOT NULL,
    body TEXT NOT NULL,
    source_run TEXT REFERENCES runs(run),
    run TEXT UNIQUE REFERENCES runs(run),
    FOREIGN KEY (project, session) REFERENCES desktop_sessions(project, session),
    FOREIGN KEY (project, target, profile_revision) REFERENCES bot_profiles(project, bot, revision)
) STRICT;
CREATE INDEX IF NOT EXISTS bot_inbox ON bot_deliveries(project, session, target, seq);

CREATE INDEX IF NOT EXISTS bot_delivery_parent ON bot_deliveries(project,source_run);

CREATE TABLE IF NOT EXISTS bot_roster_initialized (
    project TEXT PRIMARY KEY REFERENCES desktop_projects(id)
) STRICT;
CREATE TABLE IF NOT EXISTS bot_retirements (
    project TEXT NOT NULL, bot TEXT NOT NULL,
    PRIMARY KEY(project,bot),
    FOREIGN KEY(project,bot) REFERENCES bots(project,id)
) STRICT;
CREATE TABLE IF NOT EXISTS bot_sessions (
    project TEXT NOT NULL, bot TEXT NOT NULL, session TEXT NOT NULL UNIQUE,
    PRIMARY KEY(project,bot),
    FOREIGN KEY(project,bot) REFERENCES bots(project,id),
    FOREIGN KEY(project,session) REFERENCES desktop_sessions(project,session)
) STRICT;
