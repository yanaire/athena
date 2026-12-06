import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { createRequire } from 'node:module';
import { test } from 'node:test';

const require = createRequire(new URL('../qa/package.json', import.meta.url));
const { chromium } = require('playwright');
const read = relativePath => readFileSync(new URL(relativePath, import.meta.url), 'utf8');
const csp = JSON.parse(read('../../../src-tauri/tauri.conf.json')).app.security.csp;
const scope = { projectId: 'workbench-project', sessionId: 'workbench-session' };
const connectedPi = { piConnected: true, piRuntime: { connected: true, capabilities: { bash: { available: true } } } };

async function fixture(t, studyEvents = []) {
  const browser = await chromium.launch({ executablePath: process.env.ATHENA_TEST_CHROMIUM,
    // The macOS command sandbox blocks Chromium's renderer process rendezvous.
    args: process.platform === 'darwin' ? ['--single-process'] : [] });
  t.after(() => browser.close());
  const page = await browser.newPage({ viewport: { width: 1440, height: 900 } });
  page.setDefaultTimeout(2500);
  const errors = [];
  const policyViolations = [];
  const unexpectedRequests = [];
  page.on('pageerror', error => errors.push(error.message));
  await page.exposeFunction('reportWorkbenchCspViolation', violation => { policyViolations.push(violation); });
  await page.addInitScript(({ activeScope, studyEvents }) => {
    document.addEventListener('securitypolicyviolation', event => window.reportWorkbenchCspViolation({
      directive: event.effectiveDirective, resource: event.blockedURI
    }));
    window.workbenchCalls = [];
    window.terminalCalls = [];
    window.openConfirmed = true;
    window.workbenchScope = { ...activeScope, piConnected: false };
    Object.defineProperty(navigator, 'clipboard', { value: { async writeText(text) { window.copiedText = text; } } });
    window.AthenaApp = {
      getState: () => window.workbenchScope,
      executePi: async (...args) => {
        window.terminalCalls.push(args);
        if (window.deferTerminal) return new Promise(resolve => { window.resolveTerminal = resolve; });
        return { output: 'Output from the tool', exitCode: 0 };
      }
    };
    window.mockWorkbenchInvoke = async (command, args) => {
      window.workbenchCalls.push([command, args]);
      switch (command.replace(/^native_/, '')) {
        case 'browser_open':
          if (window.deferBrowserOpen) return new Promise(resolve => { window.resolveBrowserOpen = resolve; });
          return window.openConfirmed;
        case 'browser_references':
          return [{ index: 0, title: 'Archived research reference',
            address: 'https://doi.org/10.1234/workbench', pdf_available: true }];
        case 'browser_acquire_pdf':
          return { files: [
            { project: activeScope.projectId, name: 'captured.pdf', version: 1, sha256: 'cd'.repeat(32), size: 4096, media_type: 'application/pdf' },
            { project: activeScope.projectId, name: 'source.json', version: 1, sha256: 'de'.repeat(32), size: 260, media_type: 'application/json' }
          ] };
        case 'study_events': return studyEvents;
        default: throw new Error('Unexpected bridge command: ' + command);
      }
    };
    window.workbenchListeners = {};
    window.__TAURI__ = { core: { invoke: window.mockWorkbenchInvoke }, event: {
      async listen(name, callback) { window.workbenchListeners[name] = callback; }
    } };
  }, { activeScope: scope, studyEvents });
  const origin = 'http://tauri.localhost';
  const assets = new Map([
    ['/', ['text/html; charset=utf-8', `<!doctype html><html lang="en"><head>
      <link rel="stylesheet" href="/workbench.css"><script src="/engineering-renderers.js" defer></script>
      <script src="/workbench.js" defer></script>
      </head><body><main id="athena-codex"><button id="ac-panel-toggle">Side View</button>
      <button data-side-view-toggle>Show workbench</button></main></body></html>`]],
    ['/workbench.css', ['text/css; charset=utf-8', read('../ui/side-view-workbench.css')]],
    ['/workbench.js', ['text/javascript; charset=utf-8', read('../ui/side-view-workbench.js')]],
    ['/engineering-renderers.js', ['text/javascript; charset=utf-8', read('../ui/engineering-renderers.js')]]
  ]);
  await page.route('**/*', route => {
    const url = new URL(route.request().url());
    const asset = url.origin === origin && assets.get(url.pathname);
    if (asset) return route.fulfill({ headers: { 'content-type': asset[0], 'content-security-policy': csp }, body: asset[1] });
    unexpectedRequests.push(url.href);
    return route.abort();
  });
  t.after(() => {
    assert.deepEqual(errors, []);
    assert.deepEqual(policyViolations, [], 'Workbench violated the shipped Content Security Policy');
    assert.deepEqual(unexpectedRequests, []);
  });
  async function mount() {
    await page.evaluate(() => {
      window.workbench = window.AthenaSideView.mount(document.querySelector('main'));
    });
  }
  await page.goto(origin);
  await mount();
  const tab = name => page.getByRole('tab', { name, exact: true });
  const button = name => page.getByRole('button', { name, exact: true });
  const publishWorkspace = (workspace, pi = {}) => page.evaluate(({ workspace, pi }) => {
    window.workbenchScope = { ...window.workbenchScope, ...pi, workspace };
    const { projectId, sessionId, run } = workspace;
    Object.assign(document.querySelector('main').dataset, { projectId, sessionId, runId: run?.id || '' });
  }, { workspace, pi });
  return { page, tab, button, mount, publishWorkspace };
}

test('mount, open, setTab, close and toggle expose a single five-tab workbench', async t => {
  const { page, tab, mount } = await fixture(t);
  const tabs = page.getByRole('tablist');
  assert.equal(await tabs.isVisible(), false);
  await mount();
  await page.evaluate(() => window.workbench.open('workflow'));
  assert.equal(await tabs.count(), 1);
  assert.deepEqual(await tabs.getByRole('tab').allTextContents().then(labels => labels.map(label => label.trim())),
    ['Browser Use', 'Paper', 'Workflow', 'Terminal', 'Canvas']);
  assert.equal(await tab('Workflow').getAttribute('aria-selected'), 'true');
  assert.equal(await page.getByRole('tabpanel').count(), 1);
  await page.evaluate(() => window.workbench.setTab('terminal'));
  assert.equal(await tab('Terminal').getAttribute('aria-selected'), 'true');
  await tab('Canvas').click();
  assert.equal(await tab('Canvas').getAttribute('aria-selected'), 'true');
  await tab('Canvas').press('ArrowRight');
  assert.equal(await tab('Browser Use').getAttribute('aria-selected'), 'true');
  assert.equal(await tab('Browser Use').evaluate(el => el === document.activeElement), true);
  await page.evaluate(() => window.workbench.close());
  assert.equal(await tabs.isVisible(), false);
  await page.evaluate(() => window.workbench.toggle());
  assert.equal(await tabs.isVisible(), true);
  await page.evaluate(() => window.workbench.toggle());
  assert.equal(await tabs.isVisible(), false);
  await page.locator('#ac-panel-toggle').click();
  assert.equal(await tabs.isVisible(), true);
  await page.locator('[data-side-view-toggle]').click();
  assert.equal(await tabs.isVisible(), false);
});

test('Browser Use validates schemes, retains confirmed navigation, and scopes native dispatch', async t => {
  const { page, button } = await fixture(t);
  await page.evaluate(() => window.workbench.open('browser'));
  const address = page.getByLabel('URL', { exact: true });
  const open = button('Open Native');
  const calls = () => page.evaluate(() => window.workbenchCalls);
  for (const blocked of ['javascript:alert(1)', 'file:///tmp/private', 'data:text/html,unsafe', 'https://tauri.localhost/']) {
    await address.fill(blocked);
    await address.press('Enter');
    assert.deepEqual(await calls(), []);
  }
  const first = 'https://doi.org/10.1234/workbench';
  const cancelled = 'https://doi.org/10.1234/cancelled';
  const second = 'https://arxiv.org/abs/2401.12345';
  async function dispatch(control, url) {
    const count = (await calls()).length;
    await control.click();
    await page.waitForFunction(expected => window.workbenchCalls.length === expected, count + 1);
    assert.deepEqual((await calls()).at(-1), ['native_browser_open', {
      projectId: scope.projectId, target: { kind: 'typed', address: url }
    }]);
  }
  async function go(url) {
    await address.fill(url);
    await dispatch(open, url);
  }
  await go(first);
  await page.evaluate(() => { window.openConfirmed = false; });
  await go(cancelled);
  assert.equal(await button('Back').isDisabled(), true);
  await page.evaluate(() => { window.openConfirmed = true; });
  await go(second);
  await dispatch(button('Back'), first);
  assert.equal(await address.inputValue(), first);
  assert.equal(await button('Back').isDisabled(), true);
  await dispatch(button('Forward'), second);
  assert.equal(await address.inputValue(), second);
  await dispatch(button('Reload'), second);
  assert.equal(await page.locator('iframe').count(), 0);
  const edition = { name: 'search-results.json', version: 2, sha256: 'ca'.repeat(32) };
  await page.evaluate(edition => window.workbench.open('browser', { edition }), edition);
  assert.deepEqual((await calls()).at(-1), ['native_browser_references', { projectId: scope.projectId, ...edition }]);
  await button('Open reference').click();
  assert.deepEqual((await calls()).at(-1), ['native_browser_open', {
    projectId: scope.projectId, target: { kind: 'saved', ...edition, index: 0 }
  }]);
  await button('Capture PDF').click();
  assert.deepEqual((await calls()).at(-1), ['native_browser_acquire_pdf', { ...scope, ...edition, index: 0 }]);
  const actions = page.locator('#sv-actions');
  const references = page.locator('#sv-refs');
  assert.equal(await actions.getByText(/captured\.pdf · Saved/).isVisible(), true);
  assert.equal(await references.getByText('captured.pdf · v1', { exact: true }).isVisible(), true);
  await page.evaluate(url => window.workbench.pushBrowserAction({ type: 'extract', url,
    detail: 'Abstract text extracted', status: 'completed', references: [{ title: 'Referenced dataset', url }] }), second);
  assert.equal(await actions.getByText('Abstract text extracted', { exact: false }).isVisible(), true);
  const extracted = references.getByRole('listitem').filter({ hasText: 'Referenced dataset' });
  assert.equal(await extracted.getByText('Referenced dataset', { exact: true }).isVisible(), true);
  assert.equal(await extracted.getByText(second, { exact: true }).isVisible(), true);
  const count = (await calls()).length;
  await page.evaluate(() => window.workbench.open('browser', { allowlist: ['doi.org'] }));
  await address.fill(second);
  await address.press('Enter');
  assert.equal((await calls()).length, count);
});

test('Browser Use admits an explicit loopback HTTP address and blocks deceptive authorities before IPC', async t => {
  const { page, button } = await fixture(t);
  await page.evaluate(() => {
    window.AthenaNativeBrowser = { invoke: window.mockWorkbenchInvoke };
    window.workbench.open('browser');
  });
  const address = page.getByLabel('URL', { exact: true });
  for (const blocked of ['http://example.invalid/', 'http://localhost.example.invalid:4319/',
    'http://127.1:4319/', 'https://fixture-user:fixture-password@doi.org/10.1234/workbench']) {
    await address.fill(blocked);
    await button('Open Native').click();
    assert.match(await page.getByRole('status').innerText(), /Address blocked/);
    assert.deepEqual(await page.evaluate(() => window.workbenchCalls), [], blocked);
  }
  const accepted = 'http://localhost:4319/research';
  await address.fill(accepted);
  await button('Open Native').click();
  assert.deepEqual(await page.evaluate(() => window.workbenchCalls), [['browser_open', {
    projectId: scope.projectId, target: { kind: 'typed', address: accepted }
  }]]);
  assert.match(await page.getByRole('status').innerText(), /Opened in Athena Browser/);
});

test('Browser Use prefers the injected browser IPC adapter and discards stale approvals', async t => {
  const { page, button } = await fixture(t);
  await page.evaluate(() => {
    window.AthenaNativeBrowser = { invoke: window.mockWorkbenchInvoke };
    window.deferBrowserOpen = true;
    window.workbench.open('browser');
  });
  const address = page.getByLabel('URL', { exact: true });
  const oldAddress = 'https://doi.org/10.1234/pending';
  const target = button('Open Native');
  await address.fill(oldAddress);
  await target.click();
  assert.equal(await target.isDisabled(), true);
  assert.equal(await page.getByText('Waiting for native confirmation…', { exact: true }).isVisible(), true);
  assert.deepEqual(await page.evaluate(() => window.workbenchCalls), [['browser_open', {
    projectId: scope.projectId, target: { kind: 'typed', address: oldAddress }
  }]]);
  await page.evaluate(() => {
    window.workbenchScope = { projectId: 'next-project', sessionId: 'next-session' };
    window.workbench.open('browser');
    window.resolveBrowserOpen(true);
    window.deferBrowserOpen = false;
  });
  assert.equal(await address.inputValue(), '');
  assert.equal(await button('Reload').isDisabled(), true);
  assert.equal(await page.getByText(oldAddress, { exact: false }).isVisible(), false);
  const newAddress = 'https://doi.org/10.1234/next';
  await address.fill(newAddress);
  await target.click();
  assert.deepEqual(await page.evaluate(() => window.workbenchCalls.at(-1)), ['browser_open', {
    projectId: 'next-project', target: { kind: 'typed', address: newAddress }
  }]);
  assert.equal(await button('Reload').isDisabled(), false);
});

test('Workflow updates the dependency graph and shows details for the selected step', async t => {
  const { page, tab } = await fixture(t);
  const dag = {
    nodes: [
      { id: 'read', label: 'Read sample', status: 'completed', tool: 'Reader', details: '24 rows loaded' },
      { id: 'measure', label: 'Measure sample', status: 'running', tool: 'Python', details: 'Computing mean and variance' }
    ],
    edges: [{ source: 'read', target: 'measure' }]
  };
  await page.evaluate(dag => {
    window.workbench.updateWorkflow(dag);
    window.workbench.open('workflow');
  }, dag);
  assert.equal(await tab('Workflow').getAttribute('aria-selected'), 'true');
  assert.equal(await page.locator('svg path[data-source="read"][data-target="measure"]').count(), 1);
  await page.getByRole('button', { name: /Measure sample/ }).click();
  assert.equal(await page.getByText('Computing mean and variance', { exact: false }).isVisible(), true);
  assert.match(await page.locator('#sv-inspect').innerText(), /Depends on.*Read sample/s);
  await page.getByRole('button', { name: /Read sample/ }).click();
  assert.equal(await page.getByText('24 rows loaded', { exact: false }).isVisible(), true);
  await page.evaluate(() => window.workbench.updateWorkflow({ nodes: [
    { id: 'verify', label: 'Verify result', status: 'failed', details: 'Verification rejected' }
  ], edges: [] }));
  assert.equal(await page.getByRole('button', { name: /Measure sample/ }).count(), 0);
  assert.equal(await page.locator('svg path[data-source][data-target]').count(), 0);
  const verify = page.getByRole('button', { name: /Verify result/ });
  await verify.click();
  assert.equal(await page.getByText('Verification rejected', { exact: false }).isVisible(), true);
});

test('Workflow hydrates recorded events and applies only scoped, newer step updates', async t => {
  const replay = { ...scope, kind: 'tool.started', timestampUnixMs: 20,
    payload: { stepId: 'analyse', name: 'Analyse sample', tool: 'Python', status: 'running' } };
  const { page } = await fixture(t, [replay]);
  await page.evaluate(() => window.workbench.open('workflow'));
  const step = page.getByRole('button', { name: /Analyse sample/ });
  await step.waitFor();
  assert.match(await step.innerText(), /running/);
  assert.deepEqual(await page.evaluate(() => window.workbenchCalls), [['native_study_events', { ...scope, afterSeq: 0 }]]);
  await page.evaluate(event => {
    const updated = { ...event, kind: 'tool.completed', timestampUnixMs: 20,
      payload: { ...event.payload, status: 'completed' } };
    window.dispatchEvent(new CustomEvent('athena:research-event', { detail: updated }));
    const listen = window.workbenchListeners['athena-native-event'];
    const emit = (payload, projectId, sessionId, seq) => listen({ payload: { projectId,
      event: { kind: 'research.event', session_id: sessionId, seq, payload } } });
    const rejected = { ...updated, timestampUnixMs: 30, payload: { ...event.payload, status: 'failed' } };
    emit(rejected, event.projectId, 'foreign-session', 2);
    emit(rejected, 'foreign-project', event.sessionId, 2);
    emit({ ...event, timestampUnixMs: 19 }, event.projectId, event.sessionId, 3);
    emit(rejected, event.projectId, event.sessionId, 3);
  }, replay);
  assert.match(await step.innerText(), /completed/);
  assert.doesNotMatch(await step.innerText(), /running|failed/);
});

test('Terminal filters and copies receipts, runs through connected Pi, and clears output', async t => {
  const { page, button } = await fixture(t);
  await page.evaluate(() => {
    window.workbench.open('terminal');
    window.workbench.pushTerminalEntry({ stream: 'stdout', text: 'sample accepted' });
    window.workbench.pushTerminalEntry({ stream: 'stderr', text: 'sample diagnostic' });
    window.dispatchEvent(new CustomEvent('athena:terminal-output', {
      detail: { stream: 'receipt', text: 'receipt: publication v2' }
    }));
  });
  const output = text => page.getByText(text, { exact: false });
  const filter = page.getByLabel('Filter output');
  await output('sample accepted').waitFor();
  assert.equal(await output('sample diagnostic').isVisible(), true);
  assert.equal(await button('Run').isDisabled(), true);
  assert.deepEqual(await page.evaluate(() => window.terminalCalls), []);
  await filter.selectOption({ label: 'Receipts' });
  assert.equal(await output('sample accepted').isVisible(), false);
  assert.equal(await output('sample diagnostic').isVisible(), false);
  assert.equal(await output('receipt: publication v2').isVisible(), true);
  await button('Copy').click();
  const copied = await page.evaluate(() => window.copiedText);
  assert.match(copied, /receipt: publication v2/);
  assert.doesNotMatch(copied, /sample accepted|sample diagnostic/);
  const command = page.getByRole('textbox', { name: 'Command', exact: true });
  await page.evaluate(pi => {
    Object.assign(window.workbenchScope, pi);
    window.workbench.close();
    window.workbench.open('terminal');
  }, connectedPi);
  await command.fill('printf test');
  await command.press('Enter');
  await page.waitForFunction(() => window.terminalCalls.length === 1);
  assert.deepEqual(await page.evaluate(() => window.terminalCalls), [
    ['bash', { command: 'printf test', excludeFromContext: true }]
  ]);
  await filter.selectOption({ label: 'All' });
  assert.equal(await output('Output from the tool').isVisible(), true);
  assert.equal(await output('Exit code 0').isVisible(), true);
  await button('Clear').click();
  assert.equal(await output('receipt: publication v2').isVisible(), false);
});

test('Terminal disables Run when bash is unavailable or the conversation is unbound', async t => {
  const { page, button, publishWorkspace } = await fixture(t);
  const refresh = () => page.evaluate(() => window.workbench.open('terminal'));
  const run = button('Run');
  const command = page.getByRole('textbox', { name: 'Command', exact: true });
  const pi = capabilities => ({ ...connectedPi, piRuntime: { connected: true, capabilities } });

  await publishWorkspace({ ...scope, sessionBound: true }, connectedPi);
  await refresh();
  assert.equal(await run.isEnabled(), true);
  assert.equal(await command.isEnabled(), true);
  await publishWorkspace({ ...scope, sessionBound: true }, pi({ bash: { available: false } }));
  await refresh();
  assert.equal(await run.isDisabled(), true);
  assert.equal(await command.isDisabled(), true);

  await publishWorkspace({ ...scope, sessionBound: true }, pi({}));
  await refresh();
  assert.equal(await run.isDisabled(), true);
  assert.equal(await command.isDisabled(), true);

  await publishWorkspace({ ...scope, sessionBound: false }, connectedPi);
  await refresh();
  assert.equal(await run.isDisabled(), true);
  assert.equal(await command.isDisabled(), true);
  assert.deepEqual(await page.evaluate(() => window.terminalCalls), []);
});

test('Terminal follows TaskManager process output from workspace updates while open', async t => {
  const { page, publishWorkspace } = await fixture(t);
  const runtime = { ...scope, mode: 'runtime', revision: 1, sessionBound: true, run: { id: 'workbench-run' } };
  const process = { ...scope, id: 'task-process', status: 'running',
    job: { program: 'python3', args: ['report.py', '--summary'], stdout: 'Read 24 rows', stderr: '' } };
  await publishWorkspace({ ...runtime, processes: [process] });
  await page.evaluate(() => window.workbench.open('terminal'));
  const log = page.getByRole('log', { name: 'Terminal output' });
  assert.equal(await log.getByText(/python3.*report\.py.*--summary/s).isVisible(), true);
  assert.equal(await log.getByText('Read 24 rows').isVisible(), true);
  const next = { ...process, status: 'succeeded', job: { ...process.job,
    stdout: 'Read 24 rows\nMean 1.23', stderr: 'Omitted blank row', exitCode: 0 } };
  await publishWorkspace({ ...runtime, revision: 2, processes: [next] });
  await log.getByText('Mean 1.23', { exact: false }).waitFor();
  assert.equal(await log.getByText('Omitted blank row').isVisible(), true);
  assert.equal(await log.getByText('Exit code 0', { exact: false }).isVisible(), true);
  assert.equal(await log.getByText('Read 24 rows', { exact: false }).count(), 1);
  assert.deepEqual(await page.evaluate(() => window.terminalCalls), []);
});

test('Terminal displays a live Pi output snapshot and replaces it with one final result', async t => {
  const { page, button, publishWorkspace } = await fixture(t);
  const workspace = { ...scope, mode: 'runtime', revision: 1, sessionBound: true, tools: [] };
  await publishWorkspace(workspace, connectedPi);
  await page.evaluate(() => {
    window.deferTerminal = true;
    window.workbench.open('terminal');
  });
  const input = page.getByRole('textbox', { name: 'Command', exact: true });
  await input.fill('pwd');
  await button('Run').click();
  const log = page.getByRole('log', { name: 'Terminal output' });
  const partial = log.getByText('part', { exact: true });
  await publishWorkspace({ ...workspace, revision: 2, tools: [{ id: 'pi-1', name: 'bash', command: 'pwd', output: 'part' }] });
  await partial.waitFor();
  assert.equal(await button('Run').isDisabled(), true);
  await page.evaluate(() => window.resolveTerminal({ output: 'part done', exitCode: 0 }));
  const stdout = log.locator('[data-stream="stdout"] pre');
  await log.getByText('part done', { exact: true }).waitFor();
  assert.deepEqual(await stdout.allTextContents(), ['part done']);
  assert.equal(await log.getByText('Exit code 0', { exact: true }).isVisible(), true);
  assert.equal(await button('Run').isEnabled(), true);
});

test('athena:open-side-view routes an artifact to Canvas and displays its table as text', async t => {
  const { page, tab } = await fixture(t);
  const artifact = { kind: 'table', title: 'Recorded values', columns: ['Sample', 'Amplitude'],
    rows: [['<img src=x onerror="window.canvasExecuted = true">', '2.3']] };
  await page.evaluate(artifact => window.dispatchEvent(new CustomEvent('athena:open-side-view', {
    detail: { tab: 'canvas', payload: { artifact } }
  })), artifact);
  assert.equal(await tab('Canvas').getAttribute('aria-selected'), 'true');
  const table = page.getByRole('table');
  assert.equal(await page.getByText(artifact.title, { exact: true }).isVisible(), true);
  assert.deepEqual(await table.getByRole('columnheader').allTextContents(), artifact.columns);
  assert.deepEqual(await table.getByRole('cell').allTextContents(), artifact.rows[0]);
  assert.equal(await table.locator('img').count(), 0);
});

test('Canvas sends a bubbling chat artifact to the bound renderer without opening a fallback drawer', async t => {
  const { page, tab } = await fixture(t);
  const artifact = { kind: 'matlab_plot', title: 'Study result', data: { series: [{ x: [0, 1], y: [0, 2] }] } };
  await page.evaluate(artifact => {
    window.AthenaUnifiedChat = { renderInlineArtifact(host, original, expanded) {
      window.receivedCanvasArtifact = original === artifact && expanded === true;
      const heading = document.createElement('h3');
      heading.textContent = original.title;
      host.append(heading);
    } };
    const root = document.querySelector('main');
    root.addEventListener('athena:open-side-view', () => {
      const fallback = document.createElement('aside');
      fallback.setAttribute('aria-label', 'Chat fallback drawer');
      root.append(fallback);
    });
    const chatCard = document.createElement('article');
    const expand = document.createElement('button');
    chatCard.append(expand);
    root.append(chatCard);
    expand.dispatchEvent(new CustomEvent('athena:open-side-view', {
      bubbles: true, detail: { tab: 'canvas', artifact }
    }));
  }, artifact);
  assert.equal(await tab('Canvas').getAttribute('aria-selected'), 'true');
  assert.equal(await page.evaluate(() => window.receivedCanvasArtifact), true);
  assert.equal(await page.getByText(artifact.title, { exact: true }).isVisible(), true);
  assert.equal(await page.getByRole('complementary', { name: 'Chat fallback drawer' }).count(), 0);
});

test('an open workbench clears prior Canvas and Terminal content on a host scope change', async t => {
  const { page, tab, publishWorkspace } = await fixture(t);
  await publishWorkspace(scope);
  await page.evaluate(() => {
    window.workbench.open('terminal');
    window.workbench.pushTerminalEntry({ stream: 'stdout', text: 'Previous session terminal record' });
  });
  const terminal = page.getByText('Previous session terminal record', { exact: true });
  await terminal.waitFor();
  await page.evaluate(() => window.workbench.open('canvas', { artifact: { kind: 'table', title: 'Previous session artifact',
    columns: ['Result'], rows: [['Previous session numeric result']] } }));
  const artifact = page.getByText('Previous session artifact', { exact: true });
  const value = page.getByText('Previous session numeric result', { exact: true });
  assert.equal(await terminal.count(), 1);
  assert.equal(await artifact.isVisible(), true);
  assert.equal(await value.isVisible(), true);
  await publishWorkspace({ projectId: 'next-project', sessionId: 'next-session' });
  await Promise.all([terminal, artifact, value].map(node => node.waitFor({ state: 'detached' })));
  assert.equal(await tab('Canvas').getAttribute('aria-selected'), 'true');
  assert.equal(await page.getByRole('tabpanel', { name: 'Canvas' }).isVisible(), true);
});

test('Canvas renders CAD, mesh, MATLAB, SPICE and structured tables without a chat renderer', async t => {
  const { page } = await fixture(t);
  const open = artifact => page.evaluate(artifact => window.workbench.open('canvas', { artifact }), artifact);
  const panel = page.getByRole('tabpanel', { name: 'Canvas' });
  await open({ kind: 'cad3d', title: 'Mounting bracket',
    data: { dimensionsMm: { length: 25, width: 18, height: 5 }, volumeMm3: 2250 } });
  assert.equal(await panel.getByRole('group', { name: 'Parametric 3D solid isometric preview' }).isVisible(), true);
  assert.equal(await panel.getByText('2250 mm³', { exact: true }).isVisible(), true);
  assert.equal(await panel.getByRole('button', { name: 'Rebuild CAD as new version' }).isVisible(), false);

  await open({ kind: 'mesh', title: 'Bracket mesh', data: { nodes: 48, elements: 35 } });
  assert.match(await panel.innerText(), /Nodes\s+48\s+Elements \/ Cells\s+35/);

  await open({ kind: 'matlab_plot', title: 'Measured waveform',
    data: { series: [{ name: 'ECG trace', x: [0, 1, 2], y: [0, 3, 1] }], xLabel: 'Seconds', yLabel: 'Millivolts' } });
  const plot = panel.getByRole('img', { name: 'ECG trace' });
  assert.equal(await plot.isVisible(), true);
  const points = (await plot.locator('polyline').getAttribute('points')).split(' ');
  assert.equal(points.length, 3);
  assert.deepEqual(points.slice(0, 2), ['10,290', '320,10']);
  assert.match(await panel.innerText(), /Seconds 0 … 2 · Millivolts 0 … 3/);

  await open({ kind: 'circuit', title: 'SPICE AC sweep', ref: { mediaType: 'text/csv' },
    data: { cutoffHz: 184.6 }, text: 'frequency_hz,magnitude_db,phase_degrees\n100,-1,-25\n200,-3,-45\n' });
  assert.equal(await panel.getByRole('group', { name: 'Bode Magnitude' }).isVisible(), true);
  assert.equal(await panel.getByText('184.6 Hz', { exact: true }).isVisible(), true);
  assert.equal(await panel.getByRole('button', { name: 'Re-simulate as new version' }).isVisible(), false);

  await open({ kind: 'data_table', title: 'Dataset readings', data: { rows: [{ Subject: 'B', 'Amplitude (mV)': 4.2 }] } });
  const table = panel.getByRole('table');
  assert.deepEqual(await table.getByRole('columnheader').allTextContents(), ['Subject', 'Amplitude (mV)']);
  assert.deepEqual(await table.getByRole('cell').allTextContents(), ['B', '4.2']);
  assert.deepEqual(await page.evaluate(() => window.workbenchCalls), []);
});

test('resize clamps pointer and keyboard changes to the viewport and persists a manual width', async t => {
  const { page, mount } = await fixture(t);
  const open = () => page.evaluate(() => window.workbench.open('browser'));
  await open();
  const handle = page.getByRole('separator', { name: 'Resize workbench' });
  const width = async () => Number(await handle.getAttribute('aria-valuenow'));
  assert.equal(await width(), 560);
  await handle.press('ArrowLeft');
  assert.equal(await width(), 576);
  await handle.press('Home');
  assert.equal(await width(), 320);
  await handle.press('End');
  assert.equal(await width(), 1200);
  await handle.hover();
  const bounds = await handle.boundingBox();
  const x = bounds.x + bounds.width / 2;
  const y = bounds.y + bounds.height / 2;
  await page.mouse.move(x, y);
  await page.mouse.down();
  await page.mouse.move(x + 140, y, { steps: 3 });
  await page.mouse.up();
  assert.equal(await width(), 1060);
  await page.reload();
  await mount();
  await open();
  assert.equal(await width(), 1060);
  await page.setViewportSize({ width: 500, height: 740 });
  await handle.press('End');
  assert.equal(await width(), 500);
  assert.equal(await page.evaluate(() => document.documentElement.scrollWidth <= innerWidth), true);
});
