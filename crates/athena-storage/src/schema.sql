PRAGMA application_id = 1096042561; -- 0x41544841 ('ATHA')
PRAGMA user_version = 1;
CREATE TABLE sessions (
    id INTEGER PRIMARY KEY,
    session TEXT NOT NULL UNIQUE
) STRICT;
CREATE TABLE runs (
    run TEXT PRIMARY KEY,
    session TEXT NOT NULL REFERENCES sessions(session),
    state TEXT NOT NULL CHECK (state IN ('running','run.completed','run.failed','run.cancelled','run.interrupted'))
) STRICT;
CREATE UNIQUE INDEX one_active_run ON runs(session) WHERE state = 'running';
CREATE INDEX session_runs ON runs(session);
CREATE TABLE messages (
    seq INTEGER PRIMARY KEY,
    run TEXT NOT NULL REFERENCES runs(run),
    body TEXT NOT NULL
) STRICT;
CREATE INDEX run_messages ON messages(run, seq);
CREATE TABLE events (
    session TEXT NOT NULL REFERENCES sessions(session),
    seq INTEGER NOT NULL CHECK (seq > 0),
    run TEXT NOT NULL REFERENCES runs(run),
    kind TEXT NOT NULL,
    payload TEXT NOT NULL,
    PRIMARY KEY (session, seq)
) STRICT;
CREATE VIEW context_messages AS
    SELECT m.seq, r.session, m.body FROM messages m JOIN runs r ON r.run=m.run
    WHERE r.state IN ('running','run.completed');
