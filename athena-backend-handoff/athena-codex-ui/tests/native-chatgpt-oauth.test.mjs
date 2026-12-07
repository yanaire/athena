import assert from 'node:assert/strict';
import { execFileSync } from 'node:child_process';
import { mkdtempSync, readFileSync, rmSync } from 'node:fs';
import { createRequire } from 'node:module';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { fileURLToPath } from 'node:url';
import { before, test } from 'node:test';

const require = createRequire(new URL('../qa/package.json', import.meta.url));
const { chromium } = require('playwright');
const uiSource = fileURLToPath(new URL('..', import.meta.url));
const csp = JSON.parse(readFileSync(new URL('../../../src-tauri/tauri.conf.json', import.meta.url))).app.security.csp;
const origin = 'http://tauri.localhost';
const project = { id: 'oauth-project', name: 'OAuth project', model: null, modelTools: false };
const session = { id: 'oauth-session', projectId: project.id, name: 'OAuth conversation' };
const catalog = ['gpt-6.2-astra', 'gpt-5.4', 'gpt-5.3-codex', 'o3', 'o4-mini'];
const efforts = ['low', 'medium', 'high', 'xhigh'];
const antigravity = {
  agy_cli_found: true, python_sdk_found: false, gemini_api_key_set: true, recommended_mode: 'cli_agy',
  summary: 'Antigravity CLI is installed. It manages sign-in and model access.',
};
const commandName = {
  status: 'chatgpt_oauth_status',
  login: 'chatgpt_oauth_login',
  logout: 'chatgpt_oauth_logout',
  turn: 'chatgpt_oauth_chat_turn',
  antigravity: 'antigravity_environment_status',
};

const accountStatus = (mode, models = catalog, reasoningEfforts = efforts) => ({
  installed: true, version: '0.144.1', logged_in: mode !== 'none', account_mode: mode,
  models: mode === 'none' ? [] : models, default_model: mode === 'none' ? null : models[0],
  reasoning_efforts: mode === 'none' ? [] : reasoningEfforts,
});
let assets;

before(() => {
  const staging = mkdtempSync(join(tmpdir(), 'athena-chatgpt-ui-test-'));
  try {
    // Build from the editable sources without overwriting the shipped bundles.
    execFileSync('python3', ['-c', String.raw`
from pathlib import Path
import runpy
import sys

source, staging = map(Path, sys.argv[1:])
root = staging / "athena-backend-handoff" / "athena-codex-ui"
root.mkdir(parents=True)
for name in ("app.html", "app.js", "app.css", "assets", "integrations", "motion", "ui", "vendor"):
    (root / name).symlink_to(source / name)
(staging / "examples").symlink_to(source.parents[1] / "examples")
tauri = staging / "src-tauri"
tauri.mkdir()
(tauri / "tauri.conf.json").symlink_to(source.parents[1] / "src-tauri" / "tauri.conf.json")
builders = runpy.run_path(str(source / "build.py"))
build = builders["build"]
build_native = builders["build_native"]
build.__globals__["ROOT"] = root
controller = "ui/native-chatgpt-oauth.js"
for scripts, entry in (
    (build.__globals__["JS_FILES"], "app.js"),
    (build_native.__globals__["NATIVE_SCRIPTS"], "integrations/native-desktop.js"),
):
    if controller not in scripts:
        scripts.insert(scripts.index(entry), controller)
build()
build_native()
override = "ui/athena-settings-redesign.css"
if override not in build_native.__globals__["CSS_FILES"]:
    stylesheet = tauri / "frontend" / "native-assets" / "workspace.css"
    with stylesheet.open("a", encoding="utf8") as css:
        css.write("\n" + (root / override).read_text(encoding="utf8"))
`, uiSource, staging]);
    const native = join(staging, 'src-tauri', 'frontend');
    const preview = join(staging, 'athena-backend-handoff', 'athena-codex-ui', 'athena-preview.html');
    assets = new Map([
      ['/native.html', ['text/html; charset=utf-8', readFileSync(join(native, 'native.html'))]],
      ['/native-assets/workspace.css', ['text/css; charset=utf-8', readFileSync(join(native, 'native-assets', 'workspace.css'))]],
      ['/native-assets/workspace.js', ['text/javascript; charset=utf-8', readFileSync(join(native, 'native-assets', 'workspace.js'))]],
      ['/preview.html', ['text/html; charset=utf-8', readFileSync(preview)]],
      ['/favicon.ico', ['image/x-icon', Buffer.alloc(0)]],
    ]);
  } finally {
    rmSync(staging, { recursive: true, force: true });
  }
});

async function fixture(t, {
  mode = 'none', activeProfile = false, hasSession = true, standalone = false,
  models = catalog, localModels = [], environment = antigravity, handle = () => undefined, width = 1440,
} = {}) {
  const browser = await chromium.launch({
    executablePath: process.env.ATHENA_TEST_CHROMIUM,
    // The macOS command sandbox blocks the renderer rendezvous.
    args: process.platform === 'darwin' ? ['--single-process'] : [],
  });
  const page = await browser.newPage({ viewport: { width, height: 900 }, reducedMotion: 'reduce' });
  page.setDefaultTimeout(4000);
  const errors = [], unknown = [], requests = [], commands = [], violations = [];
  t.after(async () => {
    await browser.close();
    assert.deepEqual({ errors, unknown, requests, violations }, { errors: [], unknown: [], requests: [], violations: [] });
  });
  page.on('pageerror', error => errors.push(error.message));
  await page.exposeFunction('reportOAuthCspViolation', violation => violations.push(violation));
  await page.addInitScript(() => {
    document.addEventListener('securitypolicyviolation', event => window.reportOAuthCspViolation({
      directive: event.effectiveDirective, resource: event.blockedURI,
    }));
    window.testOAuthSelections = [];
    window.addEventListener('athena:chatgpt-model-selected', event => window.testOAuthSelections.push(event.detail));
  });
  const profile = {
    id: 'api-profile', revision: 1, isActive: true, hasCredential: true, displayName: 'Fixture API',
    adapterId: 'openai-responses', endpoint: 'https://api.openai.com/v1/', authMode: 'api_key', credentialStatus: 'configured',
  };
  const nativeProject = { ...project, model: activeProfile ? 'fixture-api-model' : null };
  const snapshot = {
    engineKind: 'native', providerId: activeProfile ? profile.adapterId : 'ollama',
    activeProviderProfileId: activeProfile ? profile.id : null,
    capabilities: { modelSelection: true, nativeProviderSettings: true, projects: true, sessions: true, streaming: true, replay: true },
    ...(hasSession
      ? { projects: [nativeProject], sessions: [session], selectedProjectId: project.id, selectedSessionId: session.id }
      : { projects: [], sessions: [], selectedProjectId: null, selectedSessionId: null }),
  };
  const status = () => accountStatus(mode, models);
  const journal = [];
  function acceptRun(prompt) {
    const runId = 'fixture-run-' + (journal.length + 1);
    for (const [kind, payload] of [['run.started', { message: { role: 'user', content: prompt } }], ['run.completed', {}]]) {
      journal.push({ version: 1, session_id: session.id, run_id: runId, task_id: runId, bot_id: 'chief',
        seq: journal.length + 1, kind, payload });
    }
    return { runId };
  }

  if (!standalone) {
    await page.exposeFunction('testNativeCommand', async (command, args = {}) => {
      commands.push([command, args]);
      const override = handle(command, args);
      if (override !== undefined) return override;
      switch (command) {
        case 'native_bootstrap': return snapshot;
        case 'native_migration_detect': return { sources: [] };
        case 'native_list_models': return activeProfile ? [nativeProject.model] : localModels;
        case 'native_select_model': nativeProject.model = args.model; return snapshot;
        case 'native_replay': return { highWater: journal.length, events: journal.slice(args.after) };
        case 'native_provider_catalog': return activeProfile ? [{ adapterId: profile.adapterId, endpointMode: 'fixed' }] : [];
        case 'native_list_provider_profiles': return activeProfile ? [profile] : [];
        case 'native_discover_provider_models': return activeProfile ? [{ id: nativeProject.model }] : [];
        case 'native_send': return acceptRun(args.prompt);
        case 'native_sync_chat_history': return '/tmp/test-chat';
        case 'native_list_all_project_sessions': return { [nativeProject.id]: snapshot.sessions };
        case 'native_rename_session': return snapshot;
        case commandName.status: return status();
        case commandName.login: mode = 'chatgpt'; return status();
        case commandName.logout: mode = 'none'; return status();
        case commandName.turn: return {
          reply: 'Reply from fixture OAuth', model: args.model, reasoning_effort: args.reasoningEffort, exit_code: 0,
        };
        case commandName.antigravity: return environment;
        default:
          unknown.push(command);
          throw new Error('Unexpected native invoke ' + command);
      }
    });
    await page.addInitScript(() => {
      window.testNativeCompleted = [];
      const invoke = async (name, args) => {
        try { return await window.testNativeCommand(name, args); }
        finally { window.testNativeCompleted.push(name); }
      };
      window.__TAURI__ = { core: { invoke }, event: { listen: async () => () => {} } };
    });
  }

  await page.route('**/*', route => {
    const url = new URL(route.request().url());
    const asset = url.origin === origin && assets.get(url.pathname);
    if (!asset) {
      requests.push(url.href);
      return route.abort();
    }
    const headers = { 'content-type': asset[0] };
    if (url.pathname !== '/preview.html') headers['content-security-policy'] = csp;
    return route.fulfill({ headers, body: asset[1] });
  });
  await page.goto(origin + (standalone ? '/preview.html' : '/native.html'));
  const button = name => page.getByRole('button', { name, exact: true });
  const account = page.getByRole('region', { name: 'ChatGPT Account (GPT OAuth)', exact: true });
  const google = page.getByRole('region', { name: 'Google Antigravity', exact: true });
  const trigger = page.locator('#native-model-trigger');
  const input = page.locator('#ac-prompt-input');
  const root = page.locator('#athena-codex');
  const statusText = page.locator('#ac-pi-session-status');
  async function settings() {
    await button('Settings').click();
    await page.getByRole('tab', { name: 'Models & Providers', exact: true }).click();
    await account.waitFor();
  }
  const selected = () => page.evaluate(() => window.testOAuthSelections.at(-1));
  const waitForCalls = (names, count) => page.waitForFunction(({ names, count }) =>
    names.every(name => window.testNativeCompleted.filter(call => call === name).length >= count), { names, count });
  return { page, button, account, google, trigger, input, root, statusText, settings, commands, selected, waitForCalls };
}

test('Settings reads the native ChatGPT status and offers sign-in when disconnected', async t => {
  const { account, commands, settings } = await fixture(t, { hasSession: false });
  await settings();
  await account.getByText('Not signed in', { exact: true }).waitFor();
  assert.ok(await account.getByRole('button', { name: 'Sign in with ChatGPT', exact: true }).isEnabled());
  assert.deepEqual(commands.filter(([name]) => name === commandName.status), [[commandName.status, {}]]);
  assert.ok(!commands.some(([name]) => name === commandName.login));
});

test('Sign in invokes the native login and re-reads the account status', async t => {
  let finishLogin, signedIn = false;
  const pending = new Promise(resolve => { finishLogin = resolve; });
  const { account, commands, settings } = await fixture(t, {
    handle(command) {
      if (command === commandName.login) return pending.then(() => accountStatus('chatgpt'));
      if (command === commandName.status) return accountStatus(signedIn ? 'chatgpt' : 'none');
    },
  });
  await settings();
  await account.getByText('Not signed in', { exact: true }).waitFor();
  const signIn = account.getByRole('button', { name: 'Sign in with ChatGPT', exact: true });
  await signIn.click();
  assert.equal(await account.getByText('Connected via ChatGPT', { exact: true }).count(), 0);
  assert.equal(await signIn.isDisabled(), true);
  signedIn = true;
  finishLogin();
  await account.getByText('Connected via ChatGPT', { exact: true }).waitFor();
  assert.deepEqual(commands.filter(([name]) => [commandName.status, commandName.login].includes(name)),
    [[commandName.status, {}], [commandName.login, {}], [commandName.status, {}]]);
});

test('Sign out invokes the native logout, re-reads status, and removes the OAuth composer choice', async t => {
  const { account, button, commands, page, settings, trigger } = await fixture(t, { mode: 'chatgpt' });
  await settings();
  await account.getByText('Connected via ChatGPT', { exact: true }).waitFor();
  await account.getByRole('button', { name: 'Sign out', exact: true }).click();
  await account.getByText('Not signed in', { exact: true }).waitFor();
  assert.deepEqual(commands.filter(([name]) => [commandName.status, commandName.logout].includes(name)),
    [[commandName.status, {}], [commandName.logout, {}], [commandName.status, {}]]);
  await page.keyboard.press('Escape');
  await trigger.click();
  assert.equal(await button(catalog[0]).count(), 0);
});

test('Refresh reads ChatGPT and Antigravity status through native IPC', async t => {
  const { account, commands, google, settings, waitForCalls } = await fixture(t);
  await settings();
  await google.waitFor();
  const toRefresh = [commandName.status, commandName.antigravity];
  const statusCalls = () => commands.filter(([name]) => toRefresh.includes(name));
  await waitForCalls(toRefresh, 1);
  assert.deepEqual(statusCalls().map(([name]) => name).sort(), [...toRefresh].sort());
  await account.getByRole('button', { name: 'Refresh', exact: true }).click();
  await waitForCalls(toRefresh, 2);
  assert.deepEqual(statusCalls().map(([name]) => name).sort(), [...toRefresh, ...toRefresh].sort());
  assert.ok(commands.every(([name]) => name !== commandName.login && name !== commandName.logout));
});

test('Settings uses native catalog models and efforts and synchronizes choices to the composer', async t => {
  const { account, page, selected, settings, statusText, trigger } = await fixture(t, {
    mode: 'chatgpt', hasSession: false,
  });
  await settings();
  await account.getByText('Connected via ChatGPT', { exact: true }).waitFor();
  const model = account.getByRole('combobox', { name: 'Model', exact: true });
  const effort = account.getByRole('combobox', { name: 'Reasoning effort', exact: true });
  assert.deepEqual(await model.locator('option').evaluateAll(options => options.map(option => option.value)), catalog);
  assert.equal(await model.inputValue(), catalog[0]);
  assert.equal(await effort.inputValue(), 'high');
  assert.deepEqual(await effort.locator('option').evaluateAll(options => options.map(option => option.value)), efforts);
  await effort.selectOption('xhigh');
  assert.deepEqual(await selected(), { model: catalog[0], reasoningEffort: 'xhigh' });
  await model.selectOption(catalog[1]);
  const actualEffort = await effort.inputValue();
  assert.ok(efforts.includes(actualEffort));
  assert.deepEqual(await selected(), { model: catalog[1], reasoningEffort: actualEffort });
  await page.keyboard.press('Escape');
  assert.match(await trigger.innerText(), new RegExp(catalog[1] + '.*' + actualEffort));
  assert.doesNotMatch(await statusText.textContent(), /Choose a model to begin/);
});

test('The composer model menu selects an OAuth model and updates the Settings choice', async t => {
  const { account, page, settings, trigger } = await fixture(t, { mode: 'chatgpt' });
  await settings();
  await account.getByText('Connected via ChatGPT', { exact: true }).waitFor();
  await page.keyboard.press('Escape');
  await trigger.click();
  const menu = page.getByRole('dialog', { name: 'Select model', exact: true });
  const model = menu.getByRole('button', { name: new RegExp(catalog[1]) });
  await model.click();
  assert.match(await trigger.textContent(), new RegExp(catalog[1]));
  assert.equal(await menu.isVisible(), false);
  await settings();
  assert.equal(await account.getByRole('combobox', { name: 'Model', exact: true }).inputValue(), catalog[1]);
});

test('The OAuth sender uses the chosen model and supplies the prior exchange on follow-up', async t => {
  let turns = 0;
  const { button, commands, input, page, trigger } = await fixture(t, {
    mode: 'chatgpt',
    handle(name, args) {
      if (name === commandName.turn) return {
        reply: 'Reply from fixture OAuth ' + ++turns, model: args.model, reasoning_effort: args.reasoningEffort, exit_code: 0,
      };
    },
  });
  await trigger.getByText(/gpt-6\.2-astra/).waitFor();
  await input.fill('Fixture OAuth prompt');
  await input.press('Enter');
  const log = page.getByRole('log', { name: 'ChatGPT conversation', exact: true });
  await log.getByText('Reply from fixture OAuth 1', { exact: true }).waitFor();
  assert.equal(await input.inputValue(), '');
  const calls = () => commands.filter(([name]) => name === commandName.turn);
  assert.deepEqual(calls(), [[commandName.turn, {
    prompt: 'Fixture OAuth prompt', model: catalog[0], reasoningEffort: 'high',
  }]]);

  await input.fill('Fixture follow-up prompt');
  await button('Send message').click();
  await log.getByText('Reply from fixture OAuth 2', { exact: true }).waitFor();
  assert.equal(await input.inputValue(), '');
  assert.equal(calls().length, 2);
  const [, args] = calls()[1];
  assert.match(args.prompt, /Fixture OAuth prompt[\s\S]*Reply from fixture OAuth 1[\s\S]*Fixture follow-up prompt/);
  assert.equal(args.model, catalog[0]);
  assert.equal(args.reasoningEffort, 'high');
  assert.ok(!commands.some(([name]) => name === 'native_send'));
});

test('A failed OAuth turn shows a retry message and retains the composer draft', async t => {
  const prompt = 'Keep my unsent OAuth draft';
  const { button, commands, input, page, trigger } = await fixture(t, {
    mode: 'chatgpt',
    handle(name) {
      if (name === commandName.turn) throw new Error('Fixture bridge rejected the turn');
    },
  });
  await trigger.getByText(/gpt-6\.2-astra/).waitFor();
  await input.fill(prompt);
  const send = button('Send message');
  await send.click();
  const log = page.getByRole('log', { name: 'ChatGPT conversation', exact: true });
  await log.getByRole('alert').getByText(/draft is available to retry/i).waitFor();
  assert.equal(await input.inputValue(), prompt);
  assert.equal(await send.isEnabled(), true);
  assert.equal(await log.getByText(prompt, { exact: true }).count(), 0);
  assert.equal(commands.filter(([name]) => name === commandName.turn).length, 1);
});

test('An active API-key provider retains its model and native sender when ChatGPT is connected', async t => {
  const { button, commands, input, page, trigger } = await fixture(t, { mode: 'chatgpt', activeProfile: true });
  await trigger.getByText('fixture-api-model', { exact: true }).waitFor();
  await input.fill('Fixture API prompt');
  await button('Send message').click();
  await page.waitForFunction(() => !document.querySelector('#ac-prompt-input').value);
  assert.deepEqual(commands.filter(([name]) => name === 'native_send'), [['native_send', {
    projectId: project.id, sessionId: session.id, prompt: 'Fixture API prompt',
  }]]);
  assert.ok(!commands.some(([name]) => name === commandName.turn));
});

test('The mixed picker switches from ChatGPT to Ollama and back to ChatGPT', async t => {
  const localModel = 'fixture-local-model';
  const { button, commands, input, page, trigger } = await fixture(t, { mode: 'chatgpt', localModels: [localModel] });
  await trigger.getByText(/gpt-6\.2-astra/).waitFor();
  await trigger.click();
  const menu = page.getByRole('dialog', { name: 'Select model', exact: true });
  const firstChatGptOption = menu.getByRole('button', { name: 'ChatGPT · ' + catalog[0], exact: true });
  await firstChatGptOption.waitFor();
  assert.equal(await firstChatGptOption.isVisible(), true);
  await menu.getByRole('button', { name: 'Ollama · ' + localModel, exact: true }).click();
  await trigger.getByText(localModel, { exact: true }).waitFor();
  assert.deepEqual(commands.filter(([name]) => name === 'native_select_model'), [['native_select_model', {
    projectId: project.id, model: localModel,
  }]]);
  await input.fill('Use the local model');
  await button('Send message').click();
  await page.waitForFunction(() => !document.querySelector('#ac-prompt-input').value);
  assert.deepEqual(commands.filter(([name]) => name === 'native_send'), [['native_send', {
    projectId: project.id, sessionId: session.id, prompt: 'Use the local model',
  }]]);
  assert.ok(!commands.some(([name]) => name === commandName.turn));

  await page.waitForFunction(() => document.querySelector('#athena-codex').dataset.runStatus === 'succeeded');
  await trigger.click();
  const nextModel = catalog[1];
  await menu.getByRole('button', { name: 'ChatGPT · ' + nextModel, exact: true }).click();
  await trigger.getByText(nextModel + ' · high', { exact: true }).waitFor();
  await input.fill('Use the selected ChatGPT model');
  await button('Send message').click();
  await page.getByRole('log', { name: 'ChatGPT conversation', exact: true })
    .getByText('Reply from fixture OAuth', { exact: true }).waitFor();
  assert.deepEqual(commands.filter(([name]) => name === commandName.turn), [[commandName.turn, {
    prompt: 'Use the selected ChatGPT model', model: nextModel, reasoningEffort: 'high',
  }]]);
  assert.equal(commands.filter(([name]) => name === 'native_send').length, 1);
  assert.equal(commands.filter(([name]) => name === 'native_select_model').length, 1);
});

test('A Codex CLI API-key login does not expose OAuth models or enable unauthenticated chat', async t => {
  const { account, button, commands, input, page, settings, trigger } = await fixture(t, { mode: 'api_key', hasSession: false });
  await settings();
  await account.getByText('Not signed in', { exact: true }).waitFor();
  await page.keyboard.press('Escape');
  await trigger.click();
  assert.equal(await button(catalog[0]).count(), 0);
  await page.keyboard.press('Escape');
  await input.fill('Keep this draft');
  assert.equal(await button('Send message').isDisabled(), true);
  assert.ok(!commands.some(([name]) => name === commandName.turn));
});

test('Google Antigravity reports CLI, SDK, and Gemini key presence without setting credentials', async t => {
  const { commands, google, settings } = await fixture(t);
  await settings();
  await google.getByText(/\bagy\b/i).first().waitFor();
  assert.deepEqual(await google.locator('dt').allTextContents(), ['agy CLI', 'google-antigravity Python SDK', 'Gemini API key']);
  assert.deepEqual(await google.locator('dd').allTextContents(), ['Installed', 'Not installed', 'Configured']);
  assert.equal(await google.locator('input[type="password"], input[type="text"]').count(), 0);
  assert.deepEqual(commands.filter(([name]) => name === commandName.antigravity), [[commandName.antigravity, {}]]);
});

test('OAuth model labels and replies are rendered as literal text', async t => {
  const label = '<img src="/injected-test" onerror="window.injected=true">';
  const { account, input, page, settings, trigger } = await fixture(t, {
    mode: 'chatgpt', models: [label],
    handle(name, args) {
      if (name === commandName.turn) return { reply: label, model: args.model, reasoning_effort: args.reasoningEffort, exit_code: 0 };
    },
  });
  await settings();
  const model = account.getByRole('combobox', { name: 'Model', exact: true });
  await model.getByText(label, { exact: true }).waitFor({ state: 'attached' });
  assert.equal(await model.inputValue(), label);
  assert.equal(await account.locator('img, [onerror]').count(), 0);
  await page.keyboard.press('Escape');
  assert.ok((await trigger.textContent()).includes(label));
  await trigger.click();
  const menu = page.getByRole('dialog', { name: 'Select model', exact: true });
  await menu.getByText(label, { exact: true }).waitFor();
  assert.equal(await menu.locator('img, [onerror]').count(), 0);
  await page.keyboard.press('Escape');
  await input.fill('Fixture prompt for rendering untrusted text');
  await input.press('Enter');
  const log = page.getByRole('log', { name: 'ChatGPT conversation', exact: true });
  await log.getByText(label, { exact: true }).waitFor();
  assert.equal(await log.locator('img, [onerror]').count(), 0);
  assert.equal(await page.evaluate(() => window.injected), undefined);
});

test('Standalone preview keeps its disconnected model and settings surfaces', async t => {
  const { account, button, google, page, root, trigger } = await fixture(t, { standalone: true });
  await page.waitForFunction(() => Boolean(window.AthenaApp));
  assert.equal(await root.getAttribute('data-native-desktop'), null);
  assert.deepEqual(await page.evaluate(() => [typeof window.__TAURI__, typeof window.AthenaChatGptOAuth]), ['undefined', 'object']);
  await button('Settings').click();
  await page.getByRole('tab', { name: 'Models & connections', exact: true }).click();
  assert.equal(await account.count(), 0);
  assert.equal(await google.count(), 0);
  assert.equal(await trigger.count(), 0);
});

test('Settings and the account card follow Athena light and dark surface colors', async t => {
  const { account, page, settings } = await fixture(t);
  await page.emulateMedia({ colorScheme: 'light' });
  await settings();
  const light = await account.evaluate(card => ({
    background: getComputedStyle(card).backgroundColor, text: getComputedStyle(card).color,
  }));
  await page.emulateMedia({ colorScheme: 'dark' });
  await page.waitForFunction(() => document.querySelector('#athena-codex').dataset.theme === 'dark');
  const dark = await account.evaluate(card => {
    const style = getComputedStyle(card), sheet = getComputedStyle(card.closest('.ast-sheet'));
    return { background: style.backgroundColor, text: style.color, sheet: sheet.backgroundColor };
  });
  assert.notEqual(dark.background, light.background);
  assert.notEqual(dark.text, light.text);
  assert.equal(dark.background, dark.sheet);
});

test('The wide native workbench pushes the chat, resizes it while dragging, and restores the chat on close', async t => {
  const { button, page, root } = await fixture(t);
  const chat = page.getByRole('region', { name: 'Research conversation', exact: true });
  const pane = page.getByRole('complementary', { name: 'Engineering workbench', exact: true });
  const grip = page.getByRole('separator', { name: 'Resize workbench', exact: true });
  const width = () => root.evaluate(node => Number.parseFloat(getComputedStyle(node).getPropertyValue('--sv-width')));
  const closedChat = await chat.boundingBox();
  await button('Open side view').click();
  await pane.waitFor();
  await page.waitForFunction(() => document.querySelector('#ac-conversation').getBoundingClientRect().right <=
    document.querySelector('#athena-side-view').getBoundingClientRect().left + 1);
  assert.equal(await root.getAttribute('data-sv-open'), 'true');
  const openChat = await chat.boundingBox();
  const openPane = await pane.boundingBox();
  assert.ok(openChat.width < closedChat.width);
  assert.ok(openChat.x + openChat.width <= openPane.x + 1, 'chat and workbench overlap');
  assert.ok(Math.abs(openPane.width - await width()) <= 1);
  const originalWidth = await width();
  const handle = await grip.boundingBox();
  const x = handle.x + handle.width / 2, y = handle.y + handle.height / 2;
  await page.mouse.move(x, y);
  await page.mouse.down();
  await page.mouse.move(x + 100, y, { steps: 3 });
  assert.ok(await width() < originalWidth, 'drag should update the split before pointerup');
  assert.ok((await chat.boundingBox()).width > openChat.width);
  const composer = await page.locator('#ac-composer-slot').boundingBox();
  assert.ok(composer.x + composer.width <= (await pane.boundingBox()).x + 1, 'composer and workbench overlap during drag');
  await page.mouse.up();
  await button('Close workbench').click();
  await pane.waitFor({ state: 'hidden' });
  assert.equal(await root.getAttribute('data-sv-open'), 'false');
  assert.equal(await root.evaluate(node => node.style.getPropertyValue('--sv-width')), '');
  await page.waitForFunction(
    width => document.querySelector('#ac-conversation').getBoundingClientRect().width === width,
    closedChat.width,
  );
});

test('The narrow native workbench overlays the chat at a bounded width', async t => {
  const { button, page, root } = await fixture(t, { width: 860 });
  const chat = page.getByRole('region', { name: 'Research conversation', exact: true });
  const pane = page.getByRole('complementary', { name: 'Engineering workbench', exact: true });
  const closedChat = await chat.boundingBox();
  await button('Open side view').click();
  await pane.waitFor();
  assert.equal(await root.getAttribute('data-sv-open'), 'false');
  assert.equal(await root.evaluate(node => node.style.getPropertyValue('--sv-width')), '');
  assert.equal((await chat.boundingBox()).width, closedChat.width);
  const openPane = await pane.boundingBox();
  assert.ok(Math.abs(openPane.x + openPane.width - 860) <= 1);
  assert.ok(openPane.width <= 860);
  assert.ok(await page.evaluate(() => document.documentElement.scrollWidth <= innerWidth + 1));
});
