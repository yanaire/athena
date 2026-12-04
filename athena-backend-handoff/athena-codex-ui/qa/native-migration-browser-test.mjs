// Exercise the packaged native app with a controlled Tauri migration bridge.
import assert from 'node:assert/strict';
import { createServer } from 'node:http';
import { readFile } from 'node:fs/promises';
import { chromium } from 'playwright';

const frontend = new URL('../../../src-tauri/frontend/', import.meta.url);
const { app } = JSON.parse(await readFile(new URL('../tauri.conf.json', frontend), 'utf8'));
const assets = new Map(await Promise.all([
  ['native.html', 'text/html'], ['native-assets/workspace.js', 'text/javascript'], ['native-assets/workspace.css', 'text/css'],
].map(async ([name, type]) => ['/' + name, { type, bytes: await readFile(new URL(name, frontend)) }])));
const server = createServer((request, response) => {
  const asset = assets.get(request.url);
  if (!asset) return response.writeHead(404).end();
  response.writeHead(200, { 'Content-Type': asset.type, 'Content-Security-Policy': app.security.csp });
  response.end(asset.bytes);
});
await new Promise(resolve => server.listen(0, '127.0.0.1', resolve));
const entry = 'http://127.0.0.1:' + server.address().port + '/native.html';
const browser = await chromium.launch(process.env.ATHENA_TEST_CHROMIUM ? { executablePath: process.env.ATHENA_TEST_CHROMIUM } : {});

const sourceDir = '/test/previous-workspace';
const sourceLabel = 'Previous research workspace';
const sourceFingerprint = 'e'.repeat(64);
const emptySelection = { projects: [], sessions: [], selectedProjectId: null, selectedSessionId: null };
const importedSelection = {
  projects: [{ id: 'project-1', name: 'Imported research', model: null, modelTools: false }],
  sessions: [{ id: 'session-1', projectId: 'project-1', name: 'Imported conversation' }],
  selectedProjectId: 'project-1', selectedSessionId: 'session-1',
};
const snapshot = {
  ...emptySelection, engineKind: 'native', capabilities: { projects: true, sessions: true, replay: true },
};
const warnings = ['Some records are available as read-only archives.'];
const counts = { projects: 1, conversations: 1, branches: 2, bots: 3, memory: 4, provider_profiles: 1, artifacts: 6,
  extensions: 1, permission_grants: 1, schedules: 1, legacy_archive: 26, reauth_required: 1 };
const reauth_required = [{ provider_id: 'openai', profile_name: 'Research account', reason: 'Sign in again locally.' }];
const reapproval_required = [
  { item_kind: 'extension', item_key: 'ext-1', label: 'Research extension', status: 'disabled_pending_approval' },
  { item_kind: 'permission_grant', item_key: 'grant-1', label: 'Dataset tool access', status: 'disabled_pending_approval' },
  { item_kind: 'schedule', item_key: 'schedule-1', label: 'Daily research reminder', status: 'disabled_pending_approval' },
];
const plan = { plan_sha256: 'a'.repeat(64), source_snapshot_sha256: 'b'.repeat(64), counts, warnings, reauth_required, reapproval_required };
const receipt = { migration_id: 'migration-1', source_dir_label: sourceLabel, source_snapshot_sha256: plan.source_snapshot_sha256,
  source_fingerprint: sourceFingerprint,
  plan_sha256: plan.plan_sha256, backup_path: '/test/native/migration-backups/source.snapshot', backup_sha256: 'c'.repeat(64),
  foreign_key_ok: true, quick_check_ok: true, already_migrated: false, duplicates_created: 0, status: 'completed', counts, reauth_required, reapproval_required };
const archive = Array.from({ length: 26 }, (_, index) => ({ seq: index + 1, category: 'workflow', source_id: `archive-${index + 1}`,
  reason: 'Preserved for reference', redacted_body: `Redacted record ${index + 1} <button>literal</button>`, source_sha256: 'd'.repeat(64) }));

async function launch(handle, bootstrap = snapshot) {
  const page = await browser.newPage({ viewport: { width: 1160, height: 850 }, reducedMotion: 'reduce' });
  page.setDefaultTimeout(6500);
  const commands = [], failures = [];
  page.on('pageerror', error => failures.push(error.message));
  await page.exposeFunction('testNativeCommand', (command, args) => {
    commands.push([command, args]);
    if (command === 'native_bootstrap') return bootstrap;
    if (command === 'native_list_models') return [];
    if (command === 'native_replay') {
      assert.equal(args.projectId, importedSelection.selectedProjectId);
      assert.equal(args.sessionId, importedSelection.selectedSessionId);
      return { highWater: 0, events: [] };
    }
    return handle(command, args);
  });
  await page.addInitScript(() => {
    window.__TAURI__ = {
      core: { invoke: (command, args) => window.testNativeCommand(command, args) },
      event: { listen: async () => () => {} },
    };
  });
  await page.goto(entry);
  await page.getByRole('heading', {name:'What are we researching?', exact:true}).waitFor();
  return { page, commands, failures };
}

async function openFiles(page) {
  await page.getByRole('button', { name: 'Settings', exact: true }).click();
  await page.getByRole('tab', { name: 'Files & Storage', exact: true }).click();
}

try {
  let finishBootstrap;
  const pendingBootstrap = new Promise(resolve => { finishBootstrap = resolve; });
  let finishDetection;
  const pendingDetection = new Promise(resolve => { finishDetection = resolve; });
  let detectionResolved = false;
  const fresh = await launch((command, args) => {
    if (command === 'native_migration_detect') {
      assert.deepEqual(args, {});
      return pendingDetection.then(value => { detectionResolved = true; return value; });
    }
    assert.equal(command, 'native_migration_status');
    assert.deepEqual(args, { offset: 0, limit: 25 });
    return { runs: [], reauth_required: [], reapproval_required: [], legacy_archive_count: 0, legacy_archive: null };
  }, pendingBootstrap);
  assert.equal(await fresh.page.locator('#anm-notice').isVisible(), false);
  assert.equal(await fresh.page.getByRole('dialog').count(), 0);
  const addProject = fresh.page.getByRole('button', { name: 'Add project' });
  assert.equal(await addProject.isEnabled(), false);
  finishBootstrap(snapshot);
  await addProject.locator(':scope:enabled').waitFor({state:'visible'});
  assert.equal(detectionResolved, false);
  await openFiles(fresh.page);
  await fresh.page.getByText('Checking for a previous workspace…', { exact: true }).waitFor();
  assert.ok(fresh.commands.some(([command]) => command === 'native_migration_detect'));
  assert.equal(detectionResolved, false);
  finishDetection({ detected: false, source_dir: sourceDir, source_dir_label: sourceLabel });
  await fresh.page.getByText('No legacy workspace detected.', { exact: true }).waitFor();
  await fresh.page.keyboard.press('Escape');
  assert.equal(await fresh.page.getByRole('dialog').count(), 0);
  assert.equal(await fresh.page.locator('#anm-notice').isVisible(), false);
  assert.deepEqual(fresh.commands.filter(([command]) => command.startsWith('native_migration_')),
    [['native_migration_detect', {}], ['native_migration_status', { offset: 0, limit: 25 }]]);
  assert.deepEqual(fresh.failures, []);
  await fresh.page.close();

  let current = null, rejectRollback = true;
  const previous = await launch((command, args) => {
    switch (command) {
      case 'native_migration_detect':
        assert.deepEqual(args, {});
        return { detected: true, source_dir: sourceDir, source_dir_label: sourceLabel, source_fingerprint: sourceFingerprint };
      case 'native_migration_plan':
        assert.deepEqual(args, { sourceDir });
        return plan;
      case 'native_migration_execute':
        assert.deepEqual(args, { sourceDir, planSha256: plan.plan_sha256, approve: true });
        assert.equal(current, null);
        current = receipt;
        return { ...current, selection: importedSelection };
      case 'native_migration_status': {
        const { migrationId, offset, limit } = args;
        assert.ok(migrationId === undefined || migrationId === receipt.migration_id);
        assert.ok(limit === 25 || limit === 1 && migrationId === undefined);
        const rows = current?.status === 'completed' ? archive : [];
        return { runs: current ? [current] : [], reauth_required, reapproval_required, legacy_archive_count: rows.length,
          legacy_archive: current ? { items: rows.slice(offset, offset + limit), total: rows.length, offset, limit } : null };
      }
      case 'native_migration_rollback':
        assert.deepEqual(args, { migrationId: receipt.migration_id, approve: true });
        if (rejectRollback) {
          rejectRollback = false;
          throw Error('Imported records are in use.');
        }
        current = { ...receipt, status: 'rolled_back', reauth_required: [], reapproval_required: [] };
        return { ...current, selection: emptySelection };
      default: throw Error('Unexpected command ' + command);
    }
  });
  const { page } = previous;
  const notice = page.getByRole('region', { name: 'Workspace migration available' });
  const assistant = page.getByRole('region', { name: 'Workspace migration', exact: true });
  await notice.waitFor();
  assert.equal(await page.getByRole('dialog').count(), 0);
  await page.getByRole('button', { name: 'Add project' }).locator(':scope:enabled').waitFor({state:'visible'});
  const review = notice.getByRole('button', { name: 'Review migration' });
  await review.focus();
  await page.keyboard.press('Enter');
  await assistant.getByText('Source workspace · ' + sourceLabel, { exact: true }).waitFor();
  await assistant.getByText('The dry run reads the source workspace.', { exact: false }).waitFor();
  await page.keyboard.press('Escape');
  assert.equal(await review.evaluate(el => document.activeElement === el), true);
  await notice.getByRole('button', { name: 'Dismiss' }).click();
  assert.equal(await notice.isVisible(), false);
  assert.equal(await page.locator('#ac-prompt-input').evaluate(el => document.activeElement === el), true);
  await openFiles(page);

  const operations = () => previous.commands.filter(([command]) => ['native_migration_execute', 'native_migration_rollback'].includes(command));
  const dryRun = assistant.getByRole('button', { name: 'Inspect legacy workspace (Dry-run)', exact: true });
  await dryRun.click();
  const inventory = assistant.getByRole('region', { name: 'Dry-run inventory' });
  await inventory.getByText(warnings[0], { exact: true }).waitFor();
  assert.deepEqual(await inventory.locator('dl').nth(1).locator('dd').allTextContents(), Object.values(counts).map(String));
  await inventory.getByText(plan.plan_sha256, { exact: true }).waitFor();
  await inventory.getByText('Research account', { exact: true }).waitFor();
  assert.equal(await inventory.getByText(/· Disabled$/).count(), 3);
  assert.deepEqual(operations(), []);
  const start = inventory.getByRole('button', { name: 'Start verified migration' });
  const consent = inventory.getByRole('checkbox', { name: /I confirm creating a backup/ });
  assert.equal(await start.isDisabled(), true);
  await start.dispatchEvent('click');
  assert.deepEqual(operations(), []);
  await consent.focus();
  await page.keyboard.press('Space');
  assert.equal(await start.isEnabled(), true);
  await inventory.getByRole('button', { name: 'Open Models & connections' }).click();
  assert.equal(await page.getByRole('tab', { name: 'Models & Providers' }).getAttribute('aria-selected'), 'true');
  await page.getByRole('tab', { name: 'Files & Storage' }).click();
  await inventory.getByText(plan.plan_sha256, { exact: true }).waitFor();
  assert.equal(await consent.isChecked(), false);
  assert.equal(await start.isDisabled(), true);
  await consent.check();
  await start.click();

  const recorded = assistant.getByRole('region', { name: 'Migration receipt' });
  await recorded.getByText(receipt.backup_path, { exact: true }).waitFor();
  await recorded.getByText(receipt.backup_sha256, { exact: true }).waitFor();
  assert.equal(await recorded.getByText('Passed', { exact: true }).count(), 2);
  await recorded.getByText('Completed', { exact: true }).waitFor();
  await page.waitForFunction(() => window.AthenaApp.getState().sessionId === 'session-1');
  assert.deepEqual(operations(), [['native_migration_execute', { sourceDir, planSha256: plan.plan_sha256, approve: true }]]);

  const reopened = await launch((command, args) => {
    if (command === 'native_migration_detect') return {
      detected: true, source_dir: sourceDir, source_dir_label: sourceLabel, source_fingerprint: sourceFingerprint,
    };
    assert.equal(command, 'native_migration_status');
    assert.ok(args.limit === 1 || args.limit === 25);
    return { runs: [receipt], legacy_archive_count: 0, legacy_archive: null };
  });
  await openFiles(reopened.page);
  await reopened.page.getByText('Source workspace · ' + sourceLabel, { exact: true }).waitFor();
  await reopened.page.getByRole('region', { name: 'Migration receipt' }).getByText('Completed', { exact: true }).waitFor();
  assert.equal(await reopened.page.locator('#anm-notice').isVisible(), false);
  assert.deepEqual(reopened.failures, []);
  await reopened.page.close();

  await page.setViewportSize({ width: 390, height: 780 });
  for (const theme of ['dark', 'light']) {
    await page.emulateMedia({ colorScheme: theme });
    await page.waitForFunction(value => document.getElementById('athena-codex').dataset.theme === value, theme);
    assert.equal(await recorded.evaluate(el => el.scrollWidth <= el.clientWidth + 1), true);
    assert.equal(await page.locator('.ast-content').evaluate(el => el.scrollWidth <= el.clientWidth + 1), true);
  }
  await page.setViewportSize({ width: 1160, height: 850 });

  const archived = assistant.getByRole('region', { name: 'Read-only archive' });
  await archived.getByText('Showing 1–25 of 26.', { exact: true }).waitFor();
  await archived.getByText('workflow · archive-1', { exact: true }).click();
  await archived.getByText(archive[0].redacted_body, { exact: true }).waitFor();
  assert.equal(await archived.getByRole('button', { name: 'literal' }).count(), 0);
  assert.equal(await archived.locator('input,textarea,[contenteditable]').count(), 0);
  await archived.getByRole('button', { name: 'Next archive page' }).click();
  await archived.getByText('Showing 26–26 of 26.', { exact: true }).waitFor();
  assert.deepEqual(previous.commands.filter(([command]) => command === 'native_migration_status').at(-1),
    ['native_migration_status', { migrationId: receipt.migration_id, offset: 25, limit: 25 }]);

  const undo = recorded.getByRole('button', { name: 'Roll back migration' });
  await undo.click();
  const cancel = recorded.getByRole('button', { name: 'Cancel rollback' });
  assert.equal(await cancel.evaluate(el => document.activeElement === el), true);
  await cancel.click();
  assert.equal(operations().length, 1);
  await undo.click();
  await page.keyboard.press('Escape');
  await openFiles(page);
  const confirm = recorded.getByRole('button', { name: 'Confirm rollback' });
  assert.equal(await confirm.count(), 0);
  await undo.click();
  await confirm.click();
  await assistant.getByRole('alert').getByText('Imported records are in use.', { exact: true }).waitFor();
  assert.equal(await page.evaluate(() => window.AthenaApp.getState().sessionId), 'session-1');
  await undo.click();
  await confirm.click();
  await recorded.getByText('Rolled back', { exact: true }).waitFor();
  await archived.getByText('No archive entries for this migration.', { exact: true }).waitFor();
  assert.equal(await undo.count(), 0);
  await page.waitForFunction(() => window.AthenaApp.getState().projectId === null);
  assert.deepEqual(operations().slice(1), [
    ['native_migration_rollback', { migrationId: receipt.migration_id, approve: true }],
    ['native_migration_rollback', { migrationId: receipt.migration_id, approve: true }],
  ]);
  assert.deepEqual(previous.failures, []);
  await page.close();

  const unavailable = await launch((command, args) => {
    if (command === 'native_migration_detect') throw Error('Controlled detection failure');
    assert.equal(command, 'native_migration_status');
    assert.deepEqual(args, { offset: 0, limit: 25 });
    return { runs: [], reauth_required: [], reapproval_required: [], legacy_archive_count: 0, legacy_archive: null };
  });
  assert.equal(await unavailable.page.locator('#anm-notice').isVisible(), false);
  assert.equal(await unavailable.page.getByRole('dialog').count(), 0);
  await openFiles(unavailable.page);
  await unavailable.page.getByRole('alert').getByText(/Controlled detection failure/).waitFor();
  assert.equal(await unavailable.page.getByRole('button', { name: 'Check for a workspace again' }).isEnabled(), true);
  assert.equal(await unavailable.page.getByRole('button', { name: 'Start verified migration' }).count(), 0);
  assert.deepEqual(unavailable.failures, []);
  await unavailable.page.close();
  console.log('Native migration browser acceptance passed.');
} finally {
  await browser.close();
  await new Promise(resolve => server.close(resolve));
}
