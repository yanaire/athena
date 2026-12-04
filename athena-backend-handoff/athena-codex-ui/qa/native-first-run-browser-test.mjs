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
async function launch({ notebooks = false, replay = true, chatSend = false } = {}) {
  const page = await browser.newPage({ viewport: { width: 1280, height: 900 }, reducedMotion: 'reduce' });
  page.setDefaultTimeout(6500);
  const calls = [], errors = [];
  let project = null, session = null, failCreate = false, failPreferences = false;
  let preferences = { theme: 'system', textSize: 'default', reducedMotion: false, defaultSideView: 'home', sendKey: 'enter' };
  const snapshot = () => ({ engineKind: 'native', capabilities: { projects: true, sessions: true, replay, streaming:chatSend, modelSelection:chatSend, workspaceShell: true, appearancePreferences: true },
    projects: project ? [project] : [], sessions: session ? [session] : [], selectedProjectId: project?.id ?? null, selectedSessionId: session?.id ?? null });
  page.on('pageerror', error => errors.push(error.message));
  await page.exposeFunction('testInvoke', (command, args) => {
    calls.push([command, args]);
    if (command === 'native_bootstrap') return snapshot();
    if (command === 'native_list_models') return chatSend ? ['local-fixture'] : [];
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
    if (command === 'native_create_session') {
      session = { id: 'conversation', projectId: args.projectId, name: args.name };
      return snapshot();
    }
    if (command === 'native_select_model') { project.model = args.model; return snapshot(); }
    if (command === 'native_send') return {runId:'fixture-run'};
    if (command === 'native_replay') return { highWater: 0, events: [] };
    if (command === 'native_workspace_state_load') return null;
    if (command === 'native_workspace_state_save') return null;
    if (command === 'native_notebook_list') return notebooks ? [{ projectId: args.projectId, notebookId: '123e4567-e89b-12d3-a456-426614174000', version: 1, sha256: 'a'.repeat(64) }] : [];
    if (['native_compute_list_targets', 'native_blob_list', 'native_engineering_v2_capabilities', 'native_engineering_v2_receipts'].includes(command)) return [];
    if (command === 'native_migration_detect') return { detected: false };
    if (command === 'native_migration_status') return { runs: [], reauth_required: [], reapproval_required: [], legacy_archive_count: 0, legacy_archive: null };
    throw Error('Unexpected invocation: ' + command);
  });
  await page.addInitScript(() => { window.__TAURI__ = { core: { invoke: (cmd, args) => window.testInvoke(cmd, args) }, event: { listen: async () => () => {} } }; });
  await page.goto(entry);
  await page.locator('#athena-codex[data-desktop-view="conversation"]').waitFor();
  await page.getByRole('heading', {name:'What are we researching?', exact:true}).waitFor();
  if (!chatSend) {
    await page.locator('#ac-sidebar').getByRole('button', {name:'Workspace', exact:true}).click();
    await page.getByRole('heading', { name: 'Start a research project' }).waitFor();
  }
  return { page, calls, errors, setFail: value => { failCreate = value; }, setFailPreferences: value => { failPreferences = value; } };
}
try {
  const initial = await launch();
  const { page } = initial;
  assert.equal(await page.getByLabel('Switch project').count(), 0);
  await page.getByText('Getting-started guide', { exact: true }).click();
  await page.getByText('Create or open a local project. A model connection is optional.').waitFor();
  for (const [width, height] of [[760, 900], [1024, 684], [1280, 800], [1440, 900], [1920, 1080]]) for (const colorScheme of ['light', 'dark']) {
    await page.setViewportSize({ width, height });
    await page.emulateMedia({ colorScheme });
    assert.ok(await page.evaluate(() => document.documentElement.scrollWidth <= innerWidth + 1));
    const cta = page.getByRole('button', { name: /Import scientific data/ });
    await cta.scrollIntoViewIfNeeded();
    assert.equal(await cta.isVisible(), true);
    assert.ok(await cta.evaluate(node => { const r = node.getBoundingClientRect(); return r.top >= 0 && r.bottom <= innerHeight; }));
  }
  await page.getByRole('button', { name: /Configure AI model/ }).click();
  await page.getByRole('tab', { name: 'Models & connections', exact: true }).waitFor();
  await page.getByRole('tab', { name: 'Appearance & notifications', exact: true }).click();
  await page.getByRole('radio', { name: 'Dark', exact: true }).click();
  await page.getByRole('radio', { name: 'Dark', exact: true }).press('ArrowLeft');
  assert.equal(await page.getByRole('radio', { name: 'Light', exact: true }).getAttribute('aria-checked'), 'true');
  assert.equal(await page.getByRole('radio', { name: 'Light', exact: true }).evaluate(node => node === document.activeElement), true);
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
  await page.locator('#ac-sidebar').getByRole('button', {name:'Workspace', exact:true}).click();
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
  const sidebar = await launch({ notebooks: true });
  await sidebar.page.getByLabel('New project name').fill('Sidebar lab');
  await sidebar.page.getByText('Project options', { exact: true }).click();
  await sidebar.page.getByLabel('Research description (optional)').fill('Sidebar description');
  await sidebar.page.getByLabel('Project template').selectOption('research');
  await sidebar.page.getByRole('button', { name: 'Create project', exact: true }).click();
  await sidebar.page.locator('#athena-codex[data-desktop-view="workspace"]').waitFor();
  assert.deepEqual(sidebar.calls.find(([cmd]) => cmd === 'native_create_project')[1],
    { name: 'Sidebar lab', description: 'Sidebar description', template: 'research' });
  await sidebar.page.getByRole('button', { name: 'Datasets', exact: true }).click();
  await sidebar.page.getByRole('button', { name: 'Notebook 1', exact: true }).waitFor();
  assert.equal(await sidebar.page.getByText('123e4567-e89b-12d3-a456-426614174000', { exact: true }).count(), 0);
  await sidebar.page.getByRole('button', { name: 'Plugins', exact: true }).click();
  await sidebar.page.getByText('Plugin execution is unavailable in this desktop runtime.').waitFor({ state: 'attached' });
  await sidebar.page.getByRole('button', { name: 'Back to conversation', exact: true }).click();
  await sidebar.page.getByRole('button', {name:'Research projects', exact:true}).click();
  const addProject = sidebar.page.getByRole('button', {name:'Add project', exact:true});
  await addProject.click();
  const dialog = sidebar.page.getByRole('dialog', {name:'New project'});
  const projectName = dialog.getByLabel('Project name');
  await projectName.waitFor();
  assert.equal(await dialog.evaluate(node => node.matches(':modal')), true);
  assert.equal(await projectName.evaluate(node => node === document.activeElement), true);
  assert.equal(await dialog.evaluate(node => Boolean(node.closest('[inert], [aria-hidden="true"]'))), false);
  const cdp = await sidebar.page.context().newCDPSession(sidebar.page);
  const ax = (await cdp.send('Accessibility.getFullAXTree')).nodes.filter(node => !node.ignored);
  assert.ok(ax.some(node => node.role?.value === 'dialog' && node.name?.value === 'New project'));
  assert.ok(ax.some(node => node.role?.value === 'textbox' && node.name?.value === 'Project name'));
  await sidebar.page.keyboard.press('Escape');
  await dialog.waitFor({ state: 'hidden' });
  assert.equal(await addProject.evaluate(node => node === document.activeElement), true);
  const newConversation = sidebar.page.getByRole('button', { name: 'New chat', exact: true });
  await newConversation.click();
  await sidebar.page.waitForFunction(() => document.querySelector('#ac-prompt-input') === document.activeElement).catch(async error => {
    throw new Error(`${error.message}; calls=${JSON.stringify(sidebar.calls.slice(-8))}; errors=${JSON.stringify(sidebar.errors)}; active=${await sidebar.page.evaluate(() => document.activeElement?.outerHTML)}`);
  });
  assert.deepEqual(sidebar.calls.find(([cmd]) => cmd === 'native_create_session')[1],
    { projectId: 'created', name: 'New conversation' });
  assert.deepEqual(sidebar.errors, []);
  await sidebar.page.close();
  const unsupported = await launch({replay:false});
  await unsupported.page.getByLabel('New project name').fill('Offline lab');
  await unsupported.page.getByRole('button', {name:'Create project', exact:true}).click();
  await unsupported.page.getByRole('button', {name:'Back to conversation', exact:true}).click();
  await unsupported.page.getByRole('button', {name:'New chat', exact:true}).click();
  await unsupported.page.getByText('Conversation history is unavailable.', {exact:false}).first().waitFor();
  assert.equal(await unsupported.page.locator('#ac-prompt-input').evaluate(node => node === document.activeElement), true);
  assert.ok(unsupported.calls.some(([command]) => command === 'native_create_session'));
  assert.ok(!unsupported.calls.some(([command]) => command === 'native_replay'));
  assert.deepEqual(unsupported.errors, []);
  await unsupported.page.close();
  const unbound = await launch({chatSend:true});
  await unbound.page.getByRole('button', {name:'Select model', exact:true}).click();
  await unbound.page.getByRole('button', {name:'local-fixture', exact:true}).click();
  const longPrompt = '🧬'.repeat(80) + '\nAnalyze these measurements.';
  await unbound.page.locator('#ac-prompt-input').fill(longPrompt);
  await unbound.page.getByRole('button', {name:'Send message', exact:true}).click();
  for (let attempt = 0; attempt < 100 && !unbound.calls.some(([command]) => command === 'native_send'); attempt++) {
    await new Promise(resolve => setTimeout(resolve, 50));
  }
  const created = unbound.calls.find(([command]) => command === 'native_create_session')[1];
  const submitted = unbound.calls.find(([command]) => command === 'native_send')[1];
  assert.ok(Buffer.byteLength(created.name, 'utf8') <= 256);
  assert.doesNotMatch(created.name, /[\r\n]/);
  assert.equal(submitted.prompt, longPrompt);
  assert.deepEqual(unbound.errors, []);
  await unbound.page.close();
  console.log('Native first-run browser flows verified with controlled IPC.');
} finally {
  await browser.close();
  await new Promise(resolve => server.close(resolve));
}
