// Exercise actual legacy result publication, SQLite backup and native migration in private temporary directories.
import assert from 'node:assert/strict';
import { spawnSync } from 'node:child_process';
import { createHash } from 'node:crypto';
import { mkdtemp, mkdir, readFile, rm } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import { join, resolve } from 'node:path';
import { DatabaseSync } from 'node:sqlite';
import { AnalysisFiles } from '../runtime/analysis-files.ts';
import { artifactRef } from '../runtime/orchestration.ts';
import { Storage } from '../runtime/storage.ts';

const binary = resolve(process.argv[2] || 'target/release/athena-native');
const scratch = await mkdtemp(join(tmpdir(), 'athena-legacy-result-'));
const sha = bytes => createHash('sha256').update(bytes).digest('hex');
function invoke(args, input, expectedError) {
  const result = spawnSync(binary, args, { input, encoding: 'utf8', timeout: 30_000 });
  if (result.error) throw result.error;
  if (expectedError) {
    assert.notEqual(result.status, 0);
    assert.equal(result.stdout, '');
    assert.equal(JSON.parse(result.stderr).code, expectedError);
    return;
  }
  assert.equal(result.status, 0, result.stderr);
  return JSON.parse(result.stdout);
}
try {
  const legacyDir = join(scratch, 'legacy');
  const copies = join(scratch, 'snapshot');
  await mkdir(copies, { mode: 0o700 });
  const snapshot = join(copies, 'workspace.sqlite');
  const db = join(scratch, 'native', 'store.db');
  const projectId = 'instrument-study';
  const sessionId = 'operator';
  const scope = { projectId, sessionId, taskId: 'statistics', attemptId: 'attempt' };
  const csv = Buffer.from('condition,score\nbaseline,43\nactive,87\n');
  const files = new AnalysisFiles(legacyDir);
  const storage = new Storage(legacyDir);
  let file, revised, staged;
  try {
    storage.putProject({ id: projectId, name: 'Instrument study' });
    storage.putSession({ id: sessionId, projectId, title: 'Operator', sessionDir: scratch, sessionFile: join(scratch, 'operator.jsonl') });
    async function publish(attempt, bytes) {
      const [result] = await files.publish(attempt, ['score.csv'], [{name:'score.csv', bytes}]);
      const ref = artifactRef(result);
      storage.putRecord('artifact', { ...attempt, id: result.id, runId: 'measurement', version: ref.version, file: result,
        title: ref.name, status: 'ready', kind: 'csv', parentTaskId: null, agentSessionId: sessionId,
        toolId: 'analysis', processId: attempt.attemptId, review: {status:'unreviewed',version:ref.version}, evidence:[] });
      return result;
    }
    file = await publish(scope, csv);
    revised = await publish({...scope, attemptId:'second-attempt'}, Buffer.from('condition,score\nbaseline,43\nactive,86\n'));
    staged = invoke(['migration', 'snapshot', '--source', join(legacyDir, 'workspace.sqlite'), '--destination', snapshot]);
  } finally { storage.close(); }
  const downloaded = await files.download(file);
  const pin = ['--db', db, '--source-project', projectId, '--snapshot-sha256', staged.sha256];
  const args = ['migration', 'import-artifact', ...pin, '--snapshot', snapshot, '--artifact-id', file.id];
  const undo = ['migration', 'undo-artifact-project', ...pin, '--approve'];
  invoke(args, downloaded, 'legacy_import_approval_required');
  invoke([...args, '--approve'], Buffer.from('changed'), 'legacy_artifact_digest_mismatch');
  invoke([...args.map(value => value === projectId ? 'other-project' : value), '--approve'], downloaded, 'legacy_artifact_invalid');
  invoke([...args.map(value => value === staged.sha256 ? '0'.repeat(64) : value), '--approve'], downloaded, 'snapshot_digest_mismatch');
  const load = () => invoke([...args, '--approve'], downloaded);
  const first = load();
  assert.deepEqual(load(), first);
  assert.equal(first.publication.sha256, sha(csv));
  assert.equal(first.sourceVersion, file.versionId);
  const second = invoke([...args.map(value => value === file.id ? revised.id : value), '--approve'], await files.download(revised));
  assert.equal(second.publication.project, first.publication.project);
  assert.equal(second.publication.version, first.publication.version + 1);
  assert.equal(second.publication.sha256, revised.sha256);
  assert.deepEqual(load(), first);
  function verifyPublished() {
    const read = new DatabaseSync(db, { readOnly: true });
    try {
      const row = read.prepare('SELECT bytes FROM native_publications WHERE project=? AND name=? AND version=?').get(first.publication.project, file.name, first.publication.version);
      assert.deepEqual(Buffer.from(row.bytes), csv);
      assert.equal(read.prepare('SELECT name FROM desktop_projects WHERE id=?').get(first.publication.project).name, 'Instrument study');
    } finally { read.close(); }
  }
  verifyPublished();
  assert.deepEqual(invoke(undo), { removedProject: first.publication.project });
  assert.deepEqual(load(), first);
  invoke(['bot', 'session', '--db', db, '--project', first.publication.project, '--name', 'Follow-up work']);
  invoke(undo, undefined, 'legacy_import_in_use');
  verifyPublished();
  assert.equal(sha(await readFile(snapshot)), staged.sha256);
  assert.deepEqual(await files.download(file), downloaded);
  console.log(JSON.stringify({ fixture: 'Real Node Storage and AnalysisFiles in a temporary project',
    platform: process.platform, node: process.version, nativeBinarySha256: sha(await readFile(binary)),
    snapshotSha256: staged.sha256, artifactSha256: file.sha256, bytes: file.bytes, nativeReceipt: first,
    checks: ['approval', 'wrong project', 'wrong file', 'wrong snapshot', 'repeat import', 'byte-exact native publication',
      'two selected results with the same name', 'unused project undo', 'repeat after undo', 'refuse undo with native session', 'source snapshot and original download retained'] }, null, 2));
} finally { await rm(scratch, { recursive: true, force: true }); }
