-- Storage constructor DDL from runtime/storage.ts at de1b590.
PRAGMA foreign_keys=ON;
PRAGMA journal_mode=WAL;
PRAGMA synchronous=FULL;
PRAGMA busy_timeout=5000;
CREATE TABLE IF NOT EXISTS projects (
  id TEXT PRIMARY KEY, body TEXT NOT NULL
) STRICT;
CREATE TABLE IF NOT EXISTS sessions (
  id TEXT PRIMARY KEY, project_id TEXT NOT NULL REFERENCES projects(id),
  body TEXT NOT NULL, UNIQUE(id, project_id)
) STRICT;
CREATE TABLE IF NOT EXISTS records (
  sequence INTEGER PRIMARY KEY AUTOINCREMENT,
  kind TEXT NOT NULL, id TEXT NOT NULL, project_id TEXT NOT NULL,
  session_id TEXT NOT NULL, run_id TEXT, body TEXT NOT NULL,
  UNIQUE(kind,id),
  FOREIGN KEY(session_id,project_id) REFERENCES sessions(id,project_id)
) STRICT;
CREATE INDEX IF NOT EXISTS records_scope ON records(session_id,kind,sequence);
CREATE TABLE IF NOT EXISTS receipts (
  session_id TEXT NOT NULL REFERENCES sessions(id), request_id TEXT NOT NULL,
  fingerprint TEXT NOT NULL, state TEXT NOT NULL, response TEXT NOT NULL,
  PRIMARY KEY(session_id,request_id)
) STRICT;
CREATE TABLE IF NOT EXISTS metadata (key TEXT PRIMARY KEY, body TEXT NOT NULL) STRICT;
INSERT OR IGNORE INTO metadata VALUES('revision','0');
