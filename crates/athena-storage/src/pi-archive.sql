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
