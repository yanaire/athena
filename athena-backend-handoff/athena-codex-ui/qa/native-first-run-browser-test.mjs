// Generated native frontend with a controlled Tauri boundary, not a live backend.
import assert from 'node:assert/strict';
import { createServer } from 'node:http';
import { readFile } from 'node:fs/promises';
import { chromium } from 'playwright';

const frontend = new URL('../../../src-tauri/frontend/', import.meta.url);
const { app } = JSON.parse(await readFile(new URL('../tauri.conf.json', frontend), 'utf8'));
const assets = new Map(await Promise.all([
  ['native.html', 'text/html'], ['native-assets/workspace.js', 'text/javascript'],
  ['native-assets/workspace.css', 'text/css']
].map(async ([name, type]) => ['/' + name, { type, bytes: await readFile(new URL(name, frontend)) }])));
const server = createServer((req, res) => {
  const asset = assets.get(new URL(req.url, 'http://localhost').pathname);
  if (!asset) return res.writeHead(404).end();
  res.writeHead(200, { 'Content-Type': asset.type, 'Content-Security-Policy': app.security.csp });
  res.end(asset.bytes);
});
await new Promise(resolve => server.listen(0, '127.0.0.1', resolve));
const browser = await chromium.launch(process.env.ATHENA_TEST_CHROMIUM ? { executablePath: process.env.ATHENA_TEST_CHROMIUM } : {});
const entry = `http://127.0.0.1:${server.address().port}/native.html`;
async function launch() {
  const page = await browser.newPage({ viewport: { width: 1280, height: 900 }, reducedMotion: 'reduce' });
  const calls = [], errors = [];
  let project = null, failCreate = false, failPreferences = false;
  let preferences = { theme: 'system', textSize: 'default', reducedMotion: false, defaultSideView: 'home', sendKey: 'enter' };
  const snapshot = () => ({ engineKind: 'native', capabilities: { projects: true, sessions: true, workspaceShell: true, appearancePreferences: true },
    projects: project ? [project] : [], sessions: [], selectedProjectId: project?.id ?? null, selectedSessionId: null });
  page.on('pageerror', error => errors.push(error.message));
  await page.exposeFunction('testInvoke', (command, args) => {
    calls.push([command, args]);
    if (command === 'native_bootstrap') return snapshot();
    if (command === 'native_list_models') return [];
    if (command === 'native_load_appearance_preferences') return preferences;
    if (command === 'native_save_appearance_preferences') {
      if (failPreferences) throw Error('Preferences storage unavailable');
      preferences = args.preferences;
      return null;
    }
    if (command === 'native_create_project') {
      if (failCreate) throw Error('Project storage unavailable');
      project = { id: 'created', name: args.name, model: null, modelTools: false };
      return snapshot();
    }
    if (command === 'native_workspace_state_load') return null;
    if (command === 'native_workspace_state_save') return null;
    if (['native_notebook_list', 'native_compute_list_targets', 'native_blob_list', 'native_engineering_v2_capabilities', 'native_engineering_v2_receipts'].includes(command)) return [];
    if (command === 'native_migration_detect') return { detected: false };
    if (command === 'native_migration_status') return { runs: [], reauth_required: [], reapproval_required: [], legacy_archive_count: 0, legacy_archive: null };
    throw Error('Unexpected invocation: ' + command);
  });
  await page.addInitScript(() => { window.__TAURI__ = { core: { invoke: (cmd, args) => window.testInvoke(cmd, args) }, event: { listen: async () => () => {} } }; });
  await page.goto(entry);
  await page.getByRole('heading', { name: 'Start a research project' }).waitFor();
  return { page, calls, errors, setFail: value => { failCreate = value; }, setFailPreferences: value => { failPreferences = value; } };
}
try {
  const initial = await launch();
  const { page } = initial;
  assert.equal(await page.getByLabel('Switch project').count(), 0);
  await page.getByText('Getting-started guide', { exact: true }).click();
  await page.getByText('Create or open a local project. A model connection is optional.').waitFor();
  for (const width of [760, 1280]) for (const colorScheme of ['light', 'dark']) {
    await page.setViewportSize({ width, height: 900 });
    await page.emulateMedia({ colorScheme });
    assert.ok(await page.evaluate(() => document.documentElement.scrollWidth <= innerWidth + 1));
  }
  await page.getByRole('button', { name: /Configure AI model/ }).click();
  await page.getByRole('tab', { name: 'Models & connections', exact: true }).waitFor();
  await page.getByRole('tab', { name: 'Appearance & notifications', exact: true }).click();
  await page.getByRole('radio', { name: 'Dark', exact: true }).click();
  await page.waitForFunction(() => document.querySelector('#athena-codex').dataset.themePreference === 'dark');
  await page.waitForFunction(() => document.querySelector('[data-ast-storage]').textContent === 'Saved on this device');
  assert.equal(initial.calls.filter(([cmd]) => cmd === 'native_save_appearance_preferences').at(-1)[1].preferences.theme, 'dark');
  initial.setFailPreferences(true);
  await page.getByRole('radio', { name: 'Light', exact: true }).click();
  await page.getByText('Device preferences could not be saved or restored. Reopen Appearance to retry.').waitFor();
  assert.equal(await page.locator('[data-ast-storage]').textContent(), 'Current session only');
  initial.setFailPreferences(false);
  await page.getByRole('tab', { name: 'Models & connections', exact: true }).click();
  await page.getByRole('tab', { name: 'Appearance & notifications', exact: true }).click();
  await page.waitForFunction(() => document.querySelector('[data-ast-storage]').textContent === 'Saved on this device');
  assert.equal(initial.calls.filter(([cmd]) => cmd === 'native_save_appearance_preferences').at(-1)[1].preferences.theme, 'light');
  await page.keyboard.press('Escape');
  await page.reload();
  await page.waitForFunction(() => document.querySelector('#athena-codex').dataset.themePreference === 'light');
  await page.getByRole('button', { name: /Open existing project/ }).click();
  await page.getByRole('tab', { name: 'Files & history', exact: true }).waitFor();
  await page.keyboard.press('Escape');
  initial.setFail(true);
  await page.getByLabel('New project name').fill('Failed project');
  await page.getByRole('button', { name: 'Create project', exact: true }).click();
  await page.getByText('Project storage unavailable', { exact: true }).waitFor();
  assert.equal(await page.getByRole('button', { name: 'Create project', exact: true }).isEnabled(), true);
  assert.deepEqual(initial.errors, []);
  await page.close();

  for (const [action, expected] of [['Import research bundle', 'bundle'], ['Import scientific data', 'dataset']]) {
    const fixture = await launch();
    await fixture.page.getByRole('button', { name: new RegExp(action) }).click();
    await fixture.page.getByLabel('New project name').fill('Signal lab');
    await fixture.page.getByText('Project options', { exact: true }).click();
    await fixture.page.getByLabel('Research description (optional)').fill('Measured data');
    await fixture.page.getByLabel('Project template').selectOption('research');
    await fixture.page.getByRole('button', { name: /^Create and open/ }).click();
    if (expected === 'bundle') await fixture.page.getByRole('button', { name: 'Choose bundle to preview' }).waitFor();
    else await fixture.page.getByRole('heading', { name: 'Scientific Datasets' }).waitFor();
    assert.deepEqual(fixture.calls.find(([command]) => command === 'native_create_project')[1],
      { name: 'Signal lab', description: 'Measured data', template: 'research' });
    assert.deepEqual(fixture.errors, []);
    await fixture.page.close();
  }
  console.log('Native first-run browser flows verified with controlled IPC.');
} finally {
  await browser.close();
  await new Promise(resolve => server.close(resolve));
}
