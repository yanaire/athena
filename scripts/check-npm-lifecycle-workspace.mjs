import assert from 'node:assert/strict';
import { DatabaseSync } from 'node:sqlite';

const [path, mode] = process.argv.slice(2);
assert.ok(path && ['seed', 'read'].includes(mode), 'Expected the isolated test database and seed or read.');
const db = new DatabaseSync(path, { readOnly: mode === 'read' });
try {
  assert.equal(db.prepare('PRAGMA quick_check').get().quick_check, 'ok');
  assert.equal(db.prepare("SELECT count(*) AS n FROM sqlite_schema WHERE type = 'table' AND name = 'desktop_projects'").get().n, 1);
  if (mode === 'seed') {
    db.exec('CREATE TABLE npm_lifecycle_validation (value TEXT NOT NULL)');
    db.prepare('INSERT INTO npm_lifecycle_validation VALUES (?)').run('synthetic research sentinel');
  }
  assert.equal(db.prepare('SELECT value FROM npm_lifecycle_validation').get().value, 'synthetic research sentinel');
} finally { db.close(); }
