import assert from 'node:assert/strict';
import { spawnSync } from 'node:child_process';
import { createHash } from 'node:crypto';
import { readFileSync } from 'node:fs';
import test from 'node:test';
import { fileURLToPath } from 'node:url';
import { runInNewContext } from 'node:vm';
import { crc32 } from 'node:zlib';
import { handleRequest, receiptSha256, windowsActionPayload } from '../scripts/computer-use-agent.mjs';

const agentPath = fileURLToPath(new URL('../scripts/computer-use-agent.mjs', import.meta.url));
const png = 'iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR4nGP4/x8AAwAB//wl3FEAAAAASUVORK5CYII=';
const alternatePng = 'iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR4nGNg+A8AAQIBAEK+vGgAAAAASUVORK5CYII=';
const permissions = {
  available: true,
  os: 'darwin',
  backends: ['mock'],
  screenRecordingReady: true,
  accessibilityReady: true,
};

function mockBackend(permissionOverrides = {}) {
  const calls = [];
  return {
    calls,
    async checkPermissions() {
      return { ...permissions, ...permissionOverrides };
    },
    async perform(step) {
      calls.push(step);
      return { screenshotBase64: png };
    },
  };
}

function runCli(input) {
  const result = spawnSync(process.execPath, [agentPath], { input, encoding: 'utf8', timeout: 10_000 });
  assert.ifError(result.error);
  assert.equal(result.signal, null);
  assert.equal(result.stderr, '');
  return { status: result.status, response: JSON.parse(result.stdout) };
}

test('CLI reads a single route request on stdin and writes a JSON reply', async () => {
  const request = { command: 'resolve_fallback', toolName: 'FreeCAD', installedPlugins: [] };
  const { status, response } = runCli(`${JSON.stringify(request)}\n`);
  assert.equal(status, 0);
  assert.deepEqual(response, await handleRequest(request));
  assert.equal(response.ok, true);
  assert.equal(response.mode, 'computer_use');
  assert.equal(response.runtimeKind, 'computer_use');
  assert.equal(response.targetApp, 'FreeCAD');
});

test('CLI denies malformed, multiple or oversized requests', () => {
  for (const input of ['{', '{}\n{}', ' '.repeat(16 * 1024) + '{}']) {
    const { status, response } = runCli(input);
    assert.equal(status, 0);
    assert.equal(response.ok, false);
    assert.match(response.message, /valid JSON request/);
  }
});

test('route prefers exact installed plugin IDs and ignores spoofed variants', async () => {
  const resolve = installedPlugins => handleRequest({ command: 'resolve_fallback', toolName: 'pcb_drc', installedPlugins });
  const nativePlugin = await resolve(['kicad']);
  assert.equal(nativePlugin.ok, true);
  assert.equal(nativePlugin.mode, 'plugin');
  assert.equal(nativePlugin.pluginId, 'kicad');
  assert.equal(nativePlugin.runtimeKind, 'local_process');
  for (const installedPlugins of [[], ['evil-kicad', 'kicad.sh', 'KiCad', 'kicad ', { id: 'kicad' }]]) {
    const fallback = await resolve(installedPlugins);
    assert.equal(fallback.ok, true);
    assert.equal(fallback.mode, 'computer_use');
    assert.equal(fallback.targetApp, 'KiCad');
  }
  const unsupported = await handleRequest({ command: 'resolve_fallback', toolName: 'Terminal', installedPlugins: [] });
  assert.equal(unsupported.ok, false);
  assert.equal(unsupported.targetApp, null);
});

test('GUI routes carry the platform identities and prefer an installed plugin for tool aliases', async () => {
  for (const [toolName, app, process] of [
    ['solidworks', 'SolidWorks', 'SLDWORKS.exe'], ['ansys workbench', 'ANSYS', 'RunWB2.exe'],
    ['comsol multiphysics', 'COMSOL', 'comsol.exe']
  ]) {
    const route = await handleRequest({command: 'resolve_fallback', toolName, installedPlugins: []});
    assert.equal(route.targetApp, app);
    assert.ok(route.processNames.includes(process));
  }
  const toolName = 'freecad_create_model';
  const fallback = await handleRequest({command: 'resolve_fallback', toolName, installedPlugins: []});
  assert.equal(fallback.bundleId, 'org.freecad.FreeCAD');
  const plugin = await handleRequest({command: 'resolve_fallback', toolName, installedPlugins: ['freecad']});
  assert.equal(plugin.pluginId, 'freecad');
  assert.equal(plugin.mode, 'plugin');
});

test('Windows helper requests derive their process target from policy and restrict keyboard dispatch', () => {
  const expectedWindow = 'e'.repeat(64);
  const step = {appName: 'SolidWorks', action: 'hotkey', expectedWindow, params: {keys: ['ArrowLeft']}};
  const payload = windowsActionPayload({...step, processNames: ['not-approved.exe']});
  assert.deepEqual(payload, {processNames: ['SLDWORKS.exe'], action: 'hotkey', expectedWindow, key: 0x25});
  assert.throws(() => windowsActionPayload({...step, appName: 'Terminal'}));
  assert.throws(() => windowsActionPayload({...step, params: {keys: ['command', 's']}}));
  assert.throws(() => windowsActionPayload({...step, expectedWindow: 'invalid'}));
});

const approvedObservation = {
  command: 'observe_window',
  appName: 'FreeCAD',
  approved: true,
  emergencyStop: false,
};

const approvedStep = {
  ...approvedObservation,
  command: 'execute_step',
  action: 'click',
  params: { x: 16, y: 24 },
};

const approvedCapture = { ...approvedObservation, command: 'execute_step', action: 'capture', params: {} };

test('permission check exposes readiness without performing a desktop action', async () => {
  const backend = mockBackend({ screenRecordingReady: false });
  const response = await handleRequest({ command: 'check_permissions' }, backend);
  assert.equal(response.ok, true);
  assert.equal(response.available, true);
  assert.equal(response.os, 'darwin');
  assert.deepEqual(response.backends, ['mock']);
  assert.equal(response.screenRecordingReady, false);
  assert.equal(response.accessibilityReady, true);
  assert.deepEqual(backend.calls, []);
});

test('unknown or disallowed desktop requests never reach the backend', async () => {
  const backend = mockBackend();
  const blockedRequests = [
    { ...approvedObservation, approved: false },
    { ...approvedObservation, approved: undefined },
    { ...approvedObservation, approved: 'true' },
    { ...approvedObservation, emergencyStop: true },
    { ...approvedObservation, appName: 'Terminal' },
    { ...approvedObservation, appName: 'FreeCAD\nTerminal' },
    { ...approvedStep, emergencyStop: true },
    { ...approvedStep, action: 'run_command', params: { command: 'example' } },
    { ...approvedStep, params: { x: -1, y: 24 } },
    { ...approvedStep, params: { x: NaN, y: 24 } },
    { ...approvedStep, params: { x: '16', y: 24 } },
    { ...approvedStep, emergencyStop: 'false' },
    { ...approvedStep, action: 'type', params: { text: 'line one\nline two' } },
    { ...approvedStep, action: 'hotkey', params: { keys: ['command', 'tab'] } },
    { ...approvedStep, action: 'wait', params: { ms: 3001 } },
  ];
  for (const request of blockedRequests) {
    const response = await handleRequest(request, backend);
    assert.equal(response.ok, false, JSON.stringify(request));
    assert.ok(response.message, JSON.stringify(request));
    assert.ok(!response.screenshotBase64, JSON.stringify(request));
    if (request.command === 'execute_step') {
      assert.equal(response.receipt.status, 'denied');
      assert.match(response.receiptSha256, /^[a-f0-9]{64}$/);
      assert.equal(response.receiptSha256, receiptSha256(response.receipt));
    }
  }
  assert.deepEqual(backend.calls, []);
});

test('failed permissions probe reports neither availability nor readiness', async () => {
  const backend = mockBackend();
  backend.checkPermissions = async () => { throw new Error('private-permission-diagnostic'); };
  const response = await handleRequest({ command: 'check_permissions' }, backend);
  assert.equal(response.available, false);
  assert.equal(response.screenRecordingReady, false);
  assert.equal(response.accessibilityReady, false);
  assert.doesNotMatch(JSON.stringify(response), /private-permission-diagnostic/);
  assert.deepEqual(backend.calls, []);
});

test('the worker scopes observations to each of the seven supported applications', async () => {
  const backend = mockBackend();
  const apps = ['MATLAB', 'FreeCAD', 'KiCad', 'LTspice', 'COMSOL', 'SolidWorks', 'ANSYS'];
  for (const appName of apps) {
    const response = await handleRequest({ ...approvedObservation, appName, bundleId: 'spoofed.app', processNames: ['spoof.exe'] }, backend);
    assert.equal(response.ok, true, appName);
    assert.equal(response.appName, appName);
    assert.equal(response.screenshotBase64, png);
    assert.equal(response.sha256, createHash('sha256').update(Buffer.from(png, 'base64')).digest('hex'));
  }
  assert.deepEqual(backend.calls.map(step => step.appName), apps);
  for (const step of backend.calls) {
    assert.equal(step.action, 'capture');
    assert.notEqual(step.bundleId, 'spoofed.app');
    assert.ok(step.processNames.length, step.appName);
    assert.ok(!step.processNames.includes('spoof.exe'), step.appName);
  }
});

test('backend errors do not expose local diagnostic strings', async () => {
  const privateDiagnostic = '/Users/mock-user/private-window/key=diagnostic-canary';
  const backend = mockBackend();
  backend.perform = async () => { throw new Error(privateDiagnostic); };
  const response = await handleRequest(approvedCapture, backend);
  assert.equal(response.ok, false);
  assert.ok(response.message);
  assert.equal(response.receipt.status, 'failed');
  assert.doesNotMatch(JSON.stringify(response), /mock-user|diagnostic-canary/);
});

test('receipt hashing is deterministic, including for differently ordered object keys', () => {
  const expected = createHash('sha256').update('{"action":"click","params":{"x":16,"y":24}}').digest('hex');
  assert.equal(receiptSha256({ action: 'click', params: { x: 16, y: 24 } }), expected);
  assert.equal(receiptSha256({ params: { y: 24, x: 16 }, action: 'click' }), expected);
  assert.notEqual(receiptSha256({ action: 'click', params: { x: 16, y: 25 } }), expected);
});

test('capture receipts bind the canonical app, action, and exact PNG evidence', async () => {
  for (const image of [png, alternatePng]) {
    const backend = mockBackend();
    backend.perform = async () => ({ screenshotBase64: image });
    const result = await handleRequest(approvedCapture, backend);
    assert.equal(result.ok, true);
    assert.equal(result.screenshotBase64, image);
    assert.equal(result.receipt.appName, 'FreeCAD');
    assert.equal(result.receipt.action, 'capture');
    const imageDigest = createHash('sha256').update(Buffer.from(image, 'base64')).digest('hex');
    assert.equal(result.receipt.screenshotSha256, imageDigest);
    assert.equal(result.receiptSha256, receiptSha256(result.receipt));
  }
});

test('non-capture steps cannot attach image evidence', async () => {
  const backend = mockBackend();
  const result = await handleRequest(approvedStep, backend);
  assert.equal(result.ok, true);
  assert.ok(!result.screenshotBase64);
  assert.equal(backend.calls.length, 1);
  assert.equal(backend.calls[0].appName, 'FreeCAD');
  assert.equal(backend.calls[0].action, 'click');
  assert.deepEqual(backend.calls[0].params, approvedStep.params);
  assert.equal(result.receiptSha256, receiptSha256(result.receipt));
});

test('typed input is bound to the receipt without revealing its text', async () => {
  const params = { text: 'private worksheet label' };
  const expectedWindow = 'f'.repeat(64);
  const backend = mockBackend();
  const result = await handleRequest({ ...approvedStep, action: 'type', params, expectedWindow }, backend);
  assert.equal(result.ok, true);
  assert.equal(backend.calls[0].expectedWindow, expectedWindow);
  assert.equal(result.receipt.expectedWindow, expectedWindow);
  assert.equal(result.receipt.paramsSha256, receiptSha256(params));
  assert.equal(result.receipt.approved, true);
  assert.equal(result.receipt.emergencyStop, false);
  assert.ok(!JSON.stringify(result).includes(params.text));
  const badPin = await handleRequest({ ...approvedStep, expectedWindow: 'stale' }, backend);
  assert.equal(badPin.ok, false);
  assert.equal(backend.calls.length, 1);
});

test('capture receipts include the observed window identity', async () => {
  const windowToken = '1'.repeat(64);
  const backend = mockBackend();
  backend.perform = async () => ({ screenshotBase64: png, windowToken });
  const capture = await handleRequest(approvedCapture, backend);
  const observation = await handleRequest(approvedObservation, backend);
  assert.equal(capture.windowToken, windowToken);
  assert.equal(capture.receipt.windowToken, windowToken);
  assert.equal(observation.windowToken, windowToken);
});

test('capture fails closed on missing, invalid and oversized PNG evidence', async () => {
  const small = Buffer.from(png, 'base64');
  const text = Buffer.alloc(16 * 1024 * 1024, 0x61);
  text.write('tEXtNote\0');
  const length = Buffer.alloc(4);
  length.writeUInt32BE(text.length - 4);
  const crc = Buffer.alloc(4);
  crc.writeUInt32BE(crc32(text));
  const oversizedPng = Buffer.concat([small.subarray(0, -12), length, text, crc, small.subarray(-12)]).toString('base64');
  for (const image of [undefined, 'ZHVtbXk=', oversizedPng]) {
    const backend = mockBackend();
    backend.perform = async () => ({ screenshotBase64: image });
    const result = await handleRequest(approvedCapture, backend);
    assert.equal(result.ok, false, `Encoded size: ${image?.length}`);
    assert.ok(!result.screenshotBase64);
    assert.equal(result.receiptSha256, receiptSha256(result.receipt));
  }
});

const panelPath = new URL('../athena-backend-handoff/athena-codex-ui/ui/computer-use-panel.js', import.meta.url);

class TestElement {
  constructor(tagName) {
    this.tagName = tagName;
    this.children = [];
    this.style = {};
    this.events = new Map();
    this.hidden = false;
    this.disabled = false;
    this.checked = false;
    this._text = '';
  }

  setAttribute(name, value) {
    this[name] = String(value);
  }

  removeAttribute(name) {
    delete this[name];
  }

  get value() {
    return this._value ?? (this.tagName === 'select' ? this.children[0]?.value : undefined) ?? '';
  }

  set value(value) {
    this._value = String(value);
  }

  get textContent() {
    return this._text + this.children.map(child => child.textContent).join('');
  }

  set textContent(value) {
    this._text = String(value);
    this.children = [];
  }

  set innerHTML(_) {
    this.assignedHtml = true;
    assert.fail('Computer Use controls must not render data as HTML');
  }

  append(...children) {
    for (let child of children) {
      if (typeof child === 'string') {
        const text = new TestElement('#text');
        text.textContent = child;
        child = text;
      }
      if (child.parentNode) child.parentNode.children.splice(child.parentNode.children.indexOf(child), 1);
      child.parentNode = this;
      this.children.push(child);
    }
  }

  replaceChildren(...children) {
    this.textContent = '';
    this.append(...children);
  }

  addEventListener(type, listener) {
    this.events.set(type, listener);
  }

  emit(type) {
    this.events.get(type)?.({ target: this, preventDefault() {} });
  }

  click() {
    if (!this.disabled) this.emit('click');
  }

  find(predicate) {
    if (predicate(this)) return this;
    for (const child of this.children) {
      const match = child.find(predicate);
      if (match) return match;
    }
  }
}

const flush = () => new Promise(resolve => setImmediate(resolve));

function loadPanel(invoke) {
  const document = { createElement: tagName => new TestElement(tagName) };
  const window = invoke ? { __TAURI__: { core: { invoke } } } : {};
  runInNewContext(readFileSync(panelPath, 'utf8'), { window, document, console, atob, btoa }, { filename: panelPath.pathname });
  const panel = window.AthenaComputerUse;
  const container = new TestElement('div');
  assert.ok(panel);
  function find(predicate, description) {
    const el = container.find(predicate);
    assert.ok(el, `Missing ${description}`);
    return el;
  }
  return {
    panel,
    container,
    field: name => find(el => el.name === name, name),
    button: text => find(el => el.tagName === 'button' && el.textContent === text, text),
  };
}

const nativeReady = {
  enabled_for_approved_apps: true,
  requires_user_approval: true,
  os: 'darwin',
  backends: ['mock'],
  default_approved_apps: ['MATLAB', 'FreeCAD', 'KiCad', 'LTspice', 'COMSOL', 'SolidWorks', 'ANSYS'],
  screen_recording_ready: true,
  accessibility_ready: true,
  emergency_stopped: false,
};

function nativeMock({ status = nativeReady, evidence = {} } = {}) {
  const calls = [];
  return {
    calls,
    invoke: async (command, payload) => {
      calls.push({ command, payload: payload && structuredClone(payload) });
      assert.match(command, /^computer_use_(status|resolve_route|execute_step)$/);
      if (command === 'computer_use_status') return status;
      if (command === 'computer_use_resolve_route') {
        return { mode: 'computer_use', runtime_kind: 'computer_use', target_app: 'FreeCAD', reason: 'Mock route' };
      }
      const request = payload.request;
      return {
        ok: !request.emergency_stop,
        action: request.action,
        app_name: request.app_name,
        message: 'Mock desktop result',
        screenshot_base64: png,
        receipt_sha256: 'a'.repeat(64),
        ...evidence,
      };
    },
  };
}

const executionCalls = native => native.calls.filter(call => call.command === 'computer_use_execute_step');

function select(field, value) {
  field.value = value;
  field.emit('change');
}

function approve(field) {
  assert.equal(field.disabled, false);
  field.checked = true;
  field.emit('change');
}

test('UI calls the native status and route commands using their normal IPC names', async () => {
  const native = nativeMock();
  const { panel } = loadPanel(native.invoke);
  assert.deepEqual(await panel.status(), nativeReady);
  assert.equal((await panel.resolveRoute('FreeCAD', ['freecad'])).target_app, 'FreeCAD');
  assert.deepEqual(native.calls, [
    { command: 'computer_use_status', payload: undefined },
    { command: 'computer_use_resolve_route', payload: { toolName: 'FreeCAD', installedPlugins: ['freecad'] } },
  ]);
});

test('preview and a macOS permission failure keep the UI from dispatching a step', async () => {
  const missingPermission = nativeMock({ status: { ...nativeReady, screen_recording_ready: false } });
  for (const invoke of [undefined, missingPermission.invoke]) {
    const view = loadPanel(invoke);
    view.panel.mountControls(view.container);
    await flush();
    const run = view.button('Run step');
    assert.equal(run.disabled, true);
    run.click();
    await flush();
    assert.deepEqual(executionCalls(missingPermission), []);
    assert.ok(!view.container.find(element => element.tagName === 'img' && element.src));
  }
});

test('UI requires fresh approval after selection changes and after clearing Emergency Stop', async () => {
  const native = nativeMock();
  const view = loadPanel(native.invoke);
  view.panel.mountControls(view.container);
  await flush();
  const run = view.button('Run step');
  const approval = view.field('approval');
  assert.equal(run.disabled, true);
  run.click();
  assert.deepEqual(executionCalls(native), []);

  approve(approval);
  assert.equal(run.disabled, false);
  select(view.field('app'), 'FreeCAD');
  assert.equal(approval.checked, false);
  assert.equal(run.disabled, true);
  approve(approval);
  run.click();
  await flush();
  assert.deepEqual(executionCalls(native).map(call => call.payload.request), [{
    app_name: 'FreeCAD', action: 'capture', params: {}, user_approved: true, emergency_stop: false,
  }]);
  assert.equal(approval.checked, false);
  assert.equal(view.container.find(element => element.tagName === 'img')?.src, `data:image/png;base64,${png}`);

  approve(approval);
  view.button('Emergency Stop').click();
  await flush();
  assert.equal(run.disabled, true);
  run.click();
  assert.equal(executionCalls(native).length, 2);
  assert.equal(executionCalls(native)[1].payload.request.emergency_stop, true);
  assert.equal(executionCalls(native)[1].payload.request.user_approved, false);
  view.button('Resume controls').click();
  await flush();
  assert.deepEqual(executionCalls(native)[2]?.payload.request, {
    app_name: 'FreeCAD', action: 'resume_controls', params: {}, user_approved: true, emergency_stop: false,
  });
  assert.equal(approval.checked, false);
  assert.equal(run.disabled, true);
  approve(approval);
  assert.equal(run.disabled, false);
});

test('a reopened panel respects the native Emergency Stop latch and stays stopped on failed resume', async () => {
  const native = nativeMock({ status: { ...nativeReady, emergency_stopped: true } });
  let canResume = false;
  const view = loadPanel(async (command, payload) => {
    const response = await native.invoke(command, payload);
    if (payload?.request?.action === 'resume_controls' && !canResume) {
      return { ...response, ok: false, message: 'The native stop latch could not be cleared.' };
    }
    return response;
  });
  view.panel.mountControls(view.container);
  await flush();
  const approval = view.field('approval');
  const run = view.button('Run step');
  const resume = view.button('Resume controls');
  assert.equal(approval.disabled, true);
  assert.equal(run.disabled, true);
  assert.equal(resume.hidden, false);
  resume.click();
  await flush();
  assert.equal(approval.disabled, true);
  assert.equal(run.disabled, true);
  assert.equal(resume.hidden, false);
  assert.match(view.container.textContent, /could not be cleared/);

  canResume = true;
  resume.click();
  await flush();
  assert.equal(approval.disabled, false);
  assert.equal(approval.checked, false);
  assert.equal(run.disabled, true);
  assert.equal(resume.hidden, true);
  assert.deepEqual(executionCalls(native).map(call => call.payload.request.action), ['resume_controls', 'resume_controls']);
});

test('UI binds actions following a preview to the observed window and displays full receipt details', async () => {
  const token = '1'.repeat(64);
  const native = nativeMock({ evidence: { window_token: token, receipt: {attemptId: 'sample-attempt'} } });
  const view = loadPanel(native.invoke);
  view.panel.mountControls(view.container);
  await flush();
  const run = view.button('Run step'), approval = view.field('approval');
  approve(approval);
  run.click();
  await flush();
  assert.ok(view.container.find(element => element.tagName === 'pre')?.textContent.includes('sample-attempt'));
  select(view.field('action'), 'focus_app');
  approve(approval);
  run.click();
  await flush();
  assert.equal(executionCalls(native).at(-1).payload.request.expected_window, token);
  select(view.field('app'), 'LTspice');
  approve(approval);
  run.click();
  await flush();
  assert.ok(!Object.hasOwn(executionCalls(native).at(-1).payload.request, 'expected_window'));
});

test('UI renders response text literally and rejects non-PNG image data', async () => {
  const message = '<img src=x onerror=alert(1)>';
  const native = nativeMock({ evidence: { message, screenshot_base64: 'javascript:alert(1)' } });
  const view = loadPanel(native.invoke);
  view.panel.mountControls(view.container);
  await flush();
  approve(view.field('approval'));
  view.button('Run step').click();
  await flush();
  assert.ok(view.container.textContent.includes(message));
  assert.ok(!view.container.find(element => element.assignedHtml));
  assert.ok(!view.container.find(element => element.tagName === 'img' && element.src));
});

test('moving the panel to a new container clears the previously approved step', async () => {
  const native = nativeMock();
  const view = loadPanel(native.invoke);
  const panelElement = view.panel.mountControls(view.container);
  await flush();
  const approval = view.field('approval');
  const run = view.button('Run step');
  approve(approval);
  assert.equal(run.disabled, false);
  const newContainer = new TestElement('div');
  assert.equal(view.panel.mountControls(newContainer), panelElement);
  assert.equal(panelElement.parentNode, newContainer);
  assert.equal(approval.checked, false);
  assert.equal(run.disabled, true);
  run.click();
  assert.deepEqual(executionCalls(native), []);
});

test('Emergency Stop suppresses an in-flight preview while retaining the action receipt', async () => {
  const native = nativeMock();
  const { promise: pending, resolve } = Promise.withResolvers();
  const view = loadPanel((command, payload) => {
    if (command === 'computer_use_execute_step' && !payload.request.emergency_stop) return pending;
    return native.invoke(command, payload);
  });
  view.panel.mountControls(view.container);
  await flush();
  approve(view.field('approval'));
  view.button('Run step').click();
  view.button('Emergency Stop').click();
  await flush();
  assert.equal(view.button('Resume controls').disabled, true);
  resolve({
    ok: true, action: 'capture', app_name: 'MATLAB', message: 'Completed before stop',
    screenshot_base64: png, receipt_sha256: 'b'.repeat(64),
  });
  await flush();
  assert.ok(view.container.textContent.includes('b'.repeat(64)));
  assert.ok(view.container.textContent.includes('Emergency stop active.'));
  assert.ok(!view.container.find(element => element.tagName === 'img' && element.src));
  assert.equal(view.button('Run step').disabled, true);
});
