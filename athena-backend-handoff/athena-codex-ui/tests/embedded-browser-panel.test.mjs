import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { createRequire } from 'node:module';
import { test } from 'node:test';

const require = createRequire(new URL('../qa/package.json', import.meta.url));
const { chromium } = require('playwright');
const read = path => readFileSync(new URL(path, import.meta.url), 'utf8');
const csp = JSON.parse(read('../../../src-tauri/tauri.conf.json')).app.security.csp;
const origin = 'http://tauri.localhost';

async function fixture(t, options = {}) {
  const browser = await chromium.launch({ executablePath: process.env.ATHENA_TEST_CHROMIUM,
    args: process.platform === 'darwin' ? ['--single-process'] : [] });
  const page = await browser.newPage({viewport: {width: 1440, height: 900}, reducedMotion: 'reduce'});
  page.setDefaultTimeout(3000);
  const errors = [], violations = [], unexpected = [];
  page.on('pageerror', e => errors.push(e.message));
  await page.addInitScript(() => {
    window.calls = []; window.handlers = {}; window.pending = {};
    window.scope = {projectId: 'project-1', sessionId: 'session-1'};
    window.AthenaApp = {getState: () => ({workspace: window.scope})};
    window.__TAURI__ = {
      core: {invoke: async (command, args) => {
        window.calls.push({command, args});
        if (window.pending[command]) return new Promise(resolve => { window.pending[command].resolve = resolve; });
        if (command === 'browser_use_execute_action') return window.actionResult || {ok: true, url: args.request.url, title: 'Page', screenshotBase64: 'iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVQIHWP4z8DwHwAFgAI/ScLttAAAAABJRU5ErkJggg=='};
        if (command === 'computer_use_status') return {enabled_for_approved_apps: true, requires_user_approval: true,
          os: 'darwin', screen_recording_ready: true, accessibility_ready: true, default_approved_apps: ['FreeCAD']};
        if (command === 'computer_use_resolve_route') return args.installedPlugins.includes('freecad') ?
          {mode: 'plugin', plugin_id: 'freecad', reason: 'An installed engineering plugin is available.'} :
          {mode: 'computer_use', target_app: 'FreeCAD'};
        return {};
      }},
      event: {listen: async (name, handler) => { window.handlers[name] = handler; return () => delete window.handlers[name]; }}
    };
    document.addEventListener('securitypolicyviolation', e => window.violations.push([e.effectiveDirective, e.blockedURI]));
    window.violations = [];
  });
  const html = `<!doctype html><html><head><link rel="stylesheet" href="/side-view-workbench.css"><link rel="stylesheet" href="/paper-reader-translate.css"><script defer src="/side-view-workbench.js"></script><script defer src="/computer-use-panel.js"></script><script defer src="/paper-reader-translate.js"></script><script defer src="/embedded-browser-panel.js"></script></head><body><main id="athena-codex" data-project-id="project-1" data-session-id="session-1"><button data-side-view-toggle>Workbench</button></main></body></html>`;
  await page.route('**/*', route => {
    const url = new URL(route.request().url());
    if (url.origin !== origin) { unexpected.push(url.href); return route.abort(); }
    try {
      const body = url.pathname === '/' ? html : read('../ui/' + url.pathname.slice(1));
      return route.fulfill({headers: {'content-type': url.pathname === '/' ? 'text/html; charset=utf-8' : url.pathname.endsWith('.css') ? 'text/css; charset=utf-8' : 'text/javascript; charset=utf-8', 'content-security-policy': csp}, body});
    } catch { unexpected.push(url.href); return route.abort(); }
  });
  t.after(async () => {
    try {
      violations.push(...await page.evaluate(() => window.violations));
      assert.deepEqual(errors, []); assert.deepEqual(violations, []); assert.deepEqual(unexpected, []);
    } finally { await browser.close(); }
  });
  await page.goto(origin);
  await page.evaluate(options => {
    window.AthenaSideView.mount(document.querySelector('#athena-codex'));
    window.AthenaSideView.open('browser');
    const browser = document.querySelector('#sv-browser');
    for (const child of [...browser.children]) child.hidden = true;
    const slot = document.createElement('div'); slot.id = 'embedded-slot'; browser.append(slot);
    window.panel = window.AthenaEmbeddedBrowser.mount(slot, options.route ? {toolName: 'FreeCAD', installedPlugins: options.plugins || []} : {});
  }, options);
  return {page, slot: page.locator('#embedded-slot')};
}
const calls = page => page.evaluate(() => window.calls);
const command = async (page, name) => (await calls(page)).filter(call => call.command === name);
async function open(page, slot, url = 'https://example.com/path') {
  await slot.getByLabel('URL', {exact: true}).fill(url);
  await slot.getByRole('button', {name: 'Open', exact: true}).click();
}
async function mode(slot, value) { await slot.getByLabel('Browser mode').selectOption(value); }
async function waitCommand(page, name, count = 1) { await page.waitForFunction(([name, count]) => window.calls.filter(c => c.command === name).length >= count, [name, count]); }

test('interactive open passes public URL, scoped identity and viewport geometry', async t => {
  const {page, slot} = await fixture(t);
  await open(page, slot);
  await waitCommand(page, 'embedded_browser_open');
  const {args} = (await command(page, 'embedded_browser_open'))[0];
  assert.equal(args.url, 'https://example.com/path');
  assert.equal(args.scopeId, JSON.stringify(['project-1', 'session-1']));
  const rect = await slot.locator('[data-browser-viewport]').boundingBox();
  assert.ok(rect && rect.width > 0 && rect.height > 0);
  for (const k of ['x', 'y', 'width', 'height']) assert.ok(Math.abs(args.bounds[k] - rect[k]) < 2, `${k}: ${args.bounds[k]} vs ${rect[k]}`);
});

test('opening a second address navigates the existing native view', async t => {
  const {page, slot} = await fixture(t);
  await open(page, slot); await waitCommand(page, 'embedded_browser_open');
  await open(page, slot, 'https://example.org/next'); await waitCommand(page, 'embedded_browser_navigate');
  const nav = (await command(page, 'embedded_browser_navigate')).at(-1).args;
  assert.equal(nav.url, 'https://example.org/next');
  assert.ok(nav.navigationId != null);
  assert.notEqual(nav.navigationId, (await command(page, 'embedded_browser_open'))[0].args.navigationId);
});

test('rejects unsafe schemes, credentials and loopback aliases before native IPC', async t => {
  const {page, slot} = await fixture(t);
  for (const url of ['file:///etc/passwd', 'javascript:alert(1)', 'http://127.1/', 'http://[::1]/', 'https://user:pass@example.com/']) await open(page, slot, url);
  assert.equal((await command(page, 'embedded_browser_open')).length, 0);
  assert.equal((await command(page, 'embedded_browser_navigate')).length, 0);
});

test('workbench splitter and scrolling send clipped viewport geometry', async t => {
  const {page, slot} = await fixture(t);
  await page.evaluate(() => {
    const spacer = document.createElement('div'); spacer.style.height = '120px';
    document.querySelector('#sv-browser').prepend(spacer);
  });
  await open(page, slot); await waitCommand(page, 'embedded_browser_open');
  const grip = page.getByRole('separator', {name: 'Resize workbench'});
  await grip.focus(); await page.keyboard.press('ArrowLeft');
  await waitCommand(page, 'embedded_browser_resize');
  const before = (await command(page, 'embedded_browser_resize')).at(-1).args.bounds;
  const count = (await command(page, 'embedded_browser_resize')).length;
  await page.locator('#sv-browser').evaluate(node => { node.scrollTop = 100; });
  await waitCommand(page, 'embedded_browser_resize', count + 1);
  const bounds = (await command(page, 'embedded_browser_resize')).at(-1).args.bounds;
  const expected = await page.evaluate(() => {
    const r = document.querySelector('[data-browser-viewport]').getBoundingClientRect();
    const p = document.querySelector('#sv-browser').getBoundingClientRect();
    const x = Math.max(0, r.left, p.left), y = Math.max(0, r.top, p.top);
    return {x, y, width: Math.min(innerWidth, r.right, p.right) - x, height: Math.min(innerHeight, r.bottom, p.bottom) - y};
  });
  assert.notDeepEqual(bounds, before);
  for (const k of ['x','y','width','height']) assert.ok(Math.abs(bounds[k] - expected[k]) < 2, `${k}: ${bounds[k]} vs ${expected[k]}`);
});

test('literal localhost and 127.0.0.1 HTTP addresses are allowed', async t => {
  const {page, slot} = await fixture(t);
  await open(page, slot, 'http://localhost:8080/'); await waitCommand(page, 'embedded_browser_open');
  await open(page, slot, 'http://127.0.0.1:8080/'); await waitCommand(page, 'embedded_browser_navigate');
  assert.equal((await command(page, 'embedded_browser_open'))[0].args.url, 'http://localhost:8080/');
  assert.equal((await command(page, 'embedded_browser_navigate'))[0].args.url, 'http://127.0.0.1:8080/');
});

test('switching tab hides the native view and returning restores it', async t => {
  const {page, slot} = await fixture(t);
  await open(page, slot); await waitCommand(page, 'embedded_browser_open');
  await page.getByRole('tab', {name: 'Paper', exact: true}).click(); await waitCommand(page, 'embedded_browser_hide');
  await page.getByRole('tab', {name: 'Browser Use'}).click(); await waitCommand(page, 'embedded_browser_open', 2);
});

test('closing and reopening workbench hides and restores native view', async t => {
  const {page, slot} = await fixture(t);
  await open(page, slot); await waitCommand(page, 'embedded_browser_open');
  await page.getByRole('button', {name: 'Close workbench'}).click(); await waitCommand(page, 'embedded_browser_hide');
  await page.locator('[data-side-view-toggle]').click(); await waitCommand(page, 'embedded_browser_open', 2);
});

test('switching to AI hides the interactive native view', async t => {
  const {page, slot} = await fixture(t);
  await open(page, slot); await waitCommand(page, 'embedded_browser_open');
  await mode(slot, 'ai'); await waitCommand(page, 'embedded_browser_hide');
  assert.equal(await slot.getByLabel('Action', {exact: true}).inputValue(), 'navigate');
});

test('AI click and type actions pass only explicit selector and text to BrowserSkill', async t => {
  const {page, slot} = await fixture(t);
  await mode(slot, 'ai'); await slot.getByLabel('URL', {exact: true}).fill('https://arxiv.org/');
  await slot.getByLabel('Action', {exact: true}).selectOption('click');
  await slot.getByLabel('CSS selector').fill('#search');
  await slot.getByRole('button', {name: 'Run action'}).click(); await waitCommand(page, 'browser_use_execute_action');
  await slot.getByLabel('Action', {exact: true}).selectOption('type');
  await slot.getByLabel('CSS selector').fill('#search'); await slot.getByLabel('Text to enter').fill('hello');
  await slot.getByRole('button', {name: 'Run action'}).click(); await waitCommand(page, 'browser_use_execute_action', 2);
  const requests = (await command(page, 'browser_use_execute_action')).map(c => c.args.request);
  assert.equal(requests[0].action, 'click'); assert.equal(requests[0].selector, '#search');
  assert.equal(requests[1].action, 'type'); assert.equal(requests[1].selector, '#search'); assert.equal(requests[1].text, 'hello');
});

test('screenshot stream starts and stops issuing BrowserSkill screenshot calls', async t => {
  const {page, slot} = await fixture(t);
  await mode(slot, 'ai'); await slot.getByLabel('URL', {exact: true}).fill('https://arxiv.org/');
  await slot.getByRole('button', {name: 'Start live screenshots'}).click(); await waitCommand(page, 'browser_use_execute_action');
  assert.equal((await command(page, 'browser_use_execute_action'))[0].args.request.action, 'screenshot');
  await waitCommand(page, 'browser_use_execute_action', 2);
  await slot.getByRole('button', {name: 'Stop live screenshots'}).click();
  const count = (await command(page, 'browser_use_execute_action')).length;
  await page.waitForTimeout(2200);
  assert.equal((await command(page, 'browser_use_execute_action')).length, count);
});

test('CUA mode mounts real approved-app controls and resolves requested route', async t => {
  const {page, slot} = await fixture(t, {route: true});
  await mode(slot, 'cua'); await waitCommand(page, 'computer_use_resolve_route');
  assert.equal(await slot.getByRole('region', {name: 'Approved-App Computer Use Fallback'}).count(), 1);
  await waitCommand(page, 'computer_use_status');
  assert.deepEqual((await command(page, 'computer_use_resolve_route'))[0].args, {toolName: 'FreeCAD', installedPlugins: []});
  assert.equal(await slot.locator('select[name="app"]').inputValue(), 'FreeCAD');
  assert.equal((await command(page, 'computer_use_execute_step')).length, 0);
});

test('an installed engineering plugin takes precedence over CUA', async t => {
  const {page, slot} = await fixture(t, {route:true, plugins:['freecad']});
  await mode(slot, 'cua');
  await slot.getByText('An installed engineering plugin is available.').waitFor();
  assert.equal((await command(page, 'computer_use_status')).length, 0);
  assert.equal((await command(page, 'computer_use_execute_step')).length, 0);
});

test('native location events update the address without executing markup', async t => {
  const {page, slot} = await fixture(t);
  await open(page, slot); await waitCommand(page, 'embedded_browser_open');
  await page.waitForFunction(() => window.handlers['athena-embedded-browser-location']);
  await page.evaluate(() => window.handlers['athena-embedded-browser-location']({payload: {url: 'https://example.com/%3Cimg%20src=x%20onerror=alert(1)%3E', scopeId: JSON.stringify(['project-1', 'session-1']), navigationId: window.calls.find(c => c.command === 'embedded_browser_open').args.navigationId, sequence: 1}}));
  assert.equal(await slot.getByLabel('URL', {exact: true}).inputValue(), 'https://example.com/%3Cimg%20src=x%20onerror=alert(1)%3E');
  assert.equal(await slot.locator('img[onerror]').count(), 0);
});

test('late location events from a different scope cannot replace the current address', async t => {
  const {page, slot} = await fixture(t);
  await open(page, slot); await waitCommand(page, 'embedded_browser_open');
  await page.waitForFunction(() => window.handlers['athena-embedded-browser-location']);
  await page.evaluate(() => window.handlers['athena-embedded-browser-location']({payload: {url: 'https://evil.example/', scopeId: JSON.stringify(['other', 'session']), navigationId: window.calls.find(c => c.command === 'embedded_browser_open').args.navigationId, sequence: 1}}));
  assert.equal(await slot.getByLabel('URL', {exact: true}).inputValue(), 'https://example.com/path');
});

test('late location from a prior navigation in the same scope is ignored', async t => {
  const {page, slot} = await fixture(t);
  await open(page, slot); await waitCommand(page, 'embedded_browser_open');
  await open(page, slot, 'https://example.org/next'); await waitCommand(page, 'embedded_browser_navigate');
  await page.waitForFunction(() => window.handlers['athena-embedded-browser-location']);
  await page.evaluate(() => {
    const first = window.calls.find(c => c.command === 'embedded_browser_open').args;
    const second = window.calls.find(c => c.command === 'embedded_browser_navigate').args;
    window.handlers['athena-embedded-browser-location']({payload: {url: 'https://example.org/redirect', scopeId: first.scopeId, navigationId: second.navigationId, sequence: 2}});
    window.handlers['athena-embedded-browser-location']({payload: {url: 'https://example.com/stale', scopeId: first.scopeId, navigationId: first.navigationId, sequence: 1}});
  });
  assert.equal(await slot.getByLabel('URL', {exact: true}).inputValue(), 'https://example.org/redirect');
});

test('an in-flight native open is hidden after switching mode', async t => {
  const {page, slot} = await fixture(t);
  await page.evaluate(() => { window.pending.embedded_browser_open = {}; });
  await open(page, slot); await waitCommand(page, 'embedded_browser_open');
  await mode(slot, 'ai');
  await page.waitForFunction(() => window.pending.embedded_browser_open.resolve);
  await page.evaluate(() => window.pending.embedded_browser_open.resolve({}));
  await waitCommand(page, 'embedded_browser_hide');
});

test('extraction publishes a scoped discovery to the existing paper shelf', async t => {
  const {page, slot} = await fixture(t);
  await page.evaluate(() => {
    window.discoveries = [];
    window.addEventListener('athena:paper-discovered', e => window.discoveries.push(e.detail));
    window.actionResult = {ok: true, url: 'https://arxiv.org/paper', paper: {title: 'Scope test paper', url: 'https://arxiv.org/paper', abstract: 'A study.'}};
  });
  await open(page, slot); await waitCommand(page, 'embedded_browser_open');
  await page.waitForFunction(() => window.handlers['athena-embedded-browser-location']);
  await page.evaluate(() => {
    const args = window.calls.find(c => c.command === 'embedded_browser_open').args;
    window.handlers['athena-embedded-browser-location']({payload: {url: 'https://arxiv.org/paper', scopeId: args.scopeId, navigationId: args.navigationId, sequence: 1}});
  });
  await slot.getByRole('button', {name: 'Extract Paper → Paper Shelf'}).click();
  await page.waitForFunction(() => window.discoveries.length);
  assert.equal((await command(page, 'browser_use_execute_action'))[0].args.request.url, 'https://arxiv.org/paper');
  const detail = await page.evaluate(() => window.discoveries[0]);
  assert.equal(detail.projectId, 'project-1'); assert.equal(detail.sessionId, 'session-1');
  assert.equal(detail.paper.title, 'Scope test paper');
  await page.getByRole('tab', {name: 'Paper', exact: true}).click();
  assert.ok(await page.getByText('Scope test paper', {exact: false}).count());
});

test('a late extraction after scope changes is never sent to the new shelf', async t => {
  const {page, slot} = await fixture(t);
  await page.evaluate(() => { window.discoveries = []; window.addEventListener('athena:paper-discovered', e => window.discoveries.push(e.detail)); window.pending.browser_use_execute_action = {}; });
  await mode(slot, 'ai'); await slot.getByLabel('URL', {exact: true}).fill('https://arxiv.org/paper');
  await slot.getByRole('button', {name: 'Extract Paper → Paper Shelf'}).click();
  await waitCommand(page, 'browser_use_execute_action');
  await page.waitForFunction(() => window.pending.browser_use_execute_action.resolve);
  await page.evaluate(() => {
    window.scope = {projectId: 'project-2', sessionId: 'session-2'};
    const root = document.querySelector('#athena-codex'); root.dataset.projectId = 'project-2'; root.dataset.sessionId = 'session-2';
    window.pending.browser_use_execute_action.resolve({ok:true, url:'https://arxiv.org/paper',
      paper:{title:'Stale paper', url:'https://arxiv.org/paper', abstract:'Previous workspace'}});
  });
  await page.waitForTimeout(150);
  assert.deepEqual(await page.evaluate(() => window.discoveries), []);
});

test('BrowserSkill results render untrusted titles as text under shipped CSP', async t => {
  const {page, slot} = await fixture(t);
  await page.evaluate(() => { window.actionResult = {ok: true, title: '<img src=x onerror="window.exploited=1">', url: 'https://arxiv.org/', screenshotBase64: 'iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVQIHWP4z8DwHwAFgAI/ScLttAAAAABJRU5ErkJggg=='}; });
  await mode(slot, 'ai'); await slot.getByLabel('URL', {exact: true}).fill('https://arxiv.org/');
  await slot.getByLabel('Action', {exact: true}).selectOption('screenshot');
  await slot.getByRole('button', {name: 'Run action'}).click(); await waitCommand(page, 'browser_use_execute_action');
  await page.waitForTimeout(100);
  assert.equal(await page.evaluate(() => window.exploited), undefined);
  assert.equal(await slot.locator('[onerror]').count(), 0);
  assert.ok(await slot.getByText('<img src=x onerror="window.exploited=1">', {exact: true}).count());
});

test('closing the workbench cancels the live screenshot loop', async t => {
  const {page, slot} = await fixture(t);
  await mode(slot, 'ai'); await slot.getByLabel('URL', {exact: true}).fill('https://arxiv.org/');
  await slot.getByRole('button', {name: 'Start live screenshots'}).click();
  await waitCommand(page, 'browser_use_execute_action');
  await page.getByRole('button', {name: 'Close workbench'}).click();
  const count = (await command(page, 'browser_use_execute_action')).length;
  await page.waitForTimeout(2200);
  assert.equal((await command(page, 'browser_use_execute_action')).length, count);
});
