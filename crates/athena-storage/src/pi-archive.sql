CREATE TABLE IF NOT EXISTS pi_archive_branches (
    session TEXT PRIMARY KEY REFERENCES sessions(session),
    project TEXT NOT NULL,
    source_session TEXT NOT NULL,
    source_sha256 TEXT NOT NULL,
    leaf_sha256 TEXT NOT NULL,
    ordinal INTEGER NOT NULL CHECK (ordinal > 0),
    messages INTEGER NOT NULL CHECK (messages >= 0),
    UNIQUE (project, source_session, source_sha256, ordinal),
    FOREIGN KEY (project, session) REFERENCES desktop_sessions(project, session)
) STRICT;

CREATE TABLE IF NOT EXISTS pi_archive_entries (
    session TEXT NOT NULL REFERENCES pi_archive_branches(session),
    seq INTEGER NOT NULL CHECK (seq > 0),
    source_entry_sha256 TEXT NOT NULL,
    message TEXT NOT NULL,
    PRIMARY KEY (session, seq)
) STRICT;

CREATE TABLE IF NOT EXISTS pi_continuations (
    session TEXT PRIMARY KEY,
    project TEXT NOT NULL,
    archive TEXT NOT NULL UNIQUE REFERENCES pi_archive_branches(session),
    source_sha256 TEXT NOT NULL,
    FOREIGN KEY (project, session) REFERENCES desktop_sessions(project, session),
    FOREIGN KEY (project, archive) REFERENCES desktop_sessions(project, session)
) STRICT;
CREATE TABLE IF NOT EXISTS pi_continuation_messages (
    session TEXT NOT NULL REFERENCES pi_continuations(session) ON DELETE CASCADE,
    seq INTEGER NOT NULL CHECK (seq > 0),
    source_entry_sha256 TEXT NOT NULL,
    body TEXT NOT NULL,
    PRIMARY KEY (session, seq)
) STRICT;

-- Only the chief inherits the explicitly imported dialogue. Native worker histories stay scoped.
CREATE VIEW IF NOT EXISTS native_model_context AS
    SELECT session, NULL AS bot, 0 AS phase, seq, body FROM pi_continuation_messages
    UNION ALL
    SELECT r.session, a.bot, 1 AS phase, m.seq, m.body FROM messages m
    JOIN runs r ON r.run=m.run LEFT JOIN run_actors a ON a.run=r.run
    WHERE r.state IN ('running','run.completed');
