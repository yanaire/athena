'use strict';

const test = require('node:test');
const assert = require('node:assert/strict');
const { execFileSync } = require('node:child_process');
const { createHash, webcrypto } = require('node:crypto');
const { readFileSync } = require('node:fs');
const path = require('node:path');
const vm = require('node:vm');
const { MessageChannel } = require('node:worker_threads');
const { parseHTML, EventTarget, Event, CustomEvent } = require('linkedom');

const ui = path.join(__dirname, '../ui');
const packages = path.resolve(__dirname, '../../../examples/plugins');
const projectId = 'bench-a';
const scripts = ['surfaces-contract.js', 'mcp-app-host.js', 'engineering-renderers.js',
  'surface-csv-viewer.js', 'surface-signal-viewer.js', 'surface-nifti-viewer.js', 'surface-sdk.js'];
const hash = bytes => createHash('sha256').update(bytes).digest('hex');

function loadPackage(id) {
  const dir = path.join(packages, id);
  const manifest = JSON.parse(readFileSync(path.join(dir, 'plugin.json'), 'utf8'));
  return { manifest, html: readFileSync(path.join(dir, manifest.surfaces[0].entry), 'utf8') };
}

function host() {
  const { document } = parseHTML('<html><body><main></main></body></html>');
  // Use per-realm event targets: linkedom's default window forwards expandos to Node's global.
  const window = new EventTarget();
  const context = vm.createContext({ window, document, TextEncoder, TextDecoder, CustomEvent,
    crypto: webcrypto, structuredClone, Uint8Array });
  for (const file of scripts) {
    vm.runInContext(readFileSync(path.join(ui, file), 'utf8'), context, { filename: file });
  }
  return { window, document, container: document.querySelector('main'), sdk: window.AthenaSurfaceSdk };
}

function artifact(bytes) {
  return { projectId, artifactId: 'run-output', version: 3, sha256: hash(bytes), sizeBytes: bytes.length };
}

function mountPlugin(t, plugin, data = {}, overrides = {}) {
  const h = host();
  const id = plugin.manifest.plugin_id;
  const selections = [];
  const ref = artifact(Buffer.from(JSON.stringify(data)));
  const grants = plugin.manifest.required_permissions.map(capability => ({ projectId, capability }));
  const options = { plugin, placement: 'workspace', surfaceId: 'results', data, artifactRef: ref,
    getProjectId: () => projectId, getGrants: (project, pluginId) => {
      assert.equal(project, projectId);
      assert.equal(pluginId, id);
      return grants;
    }, onSelection: value => selections.push(value), ...overrides };
  const handle = h.sdk.mount(h.container, options);
  t.after(() => handle.dispose());
  return { ...h, handle, options, selections, grants };
}

// Execute the SDK's actual srcdoc bootstrap, then the HTML it writes, in a second realm.
// Only window.postMessage delivery and the browser HTML parser are adapted for Node.
function guest(t, h, injected = {}) {
  const frame = h.container.querySelector('iframe');
  const { document: bootstrap } = parseHTML(frame.srcdoc);
  const window = Object.assign(new EventTarget(), injected);
  const source = {};
  Object.defineProperty(frame, 'contentWindow', { value: source, configurable: true });
  let connect, channel, document;
  window.parent = { postMessage(data, origin, ports) {
    assert.equal(origin, '*');
    connect = { data, ports, origin: 'null', source };
  } };
  const context = vm.createContext({ window, document: bootstrap, CustomEvent,
    MessageChannel: class extends MessageChannel {
      constructor() { super(); channel = this; }
    } });
  bootstrap.write = html => {
    ({ document } = parseHTML(html));
    context.document = document;
    for (const script of document.querySelectorAll('script')) {
      vm.runInContext(script.textContent, context, { filename: 'surface.html' });
    }
  };
  vm.runInContext(bootstrap.querySelector('script').textContent, context, { filename: 'srcdoc' });
  t.after(() => { channel?.port1.close(); channel?.port2.close(); });
  function handshake(overrides) {
    h.window.dispatchEvent(Object.assign(new Event('message'), connect, overrides));
  }
  return { document, window, frame, bootstrap, channel, connect, handshake };
}

function nextEvent(target, type) {
  return new Promise(resolve => target.addEventListener(type, e => resolve(e.detail), { once: true }));
}

function checkPin(value, ref, sourceId, version) {
  assert.equal(value.projectId, projectId);
  assert.equal(value.artifactId, ref.artifactId);
  assert.equal(value.artifactVersion, ref.version);
  assert.equal(value.sha256, ref.sha256);
  assert.deepEqual(value.provenance, { projectId, sourceKind: 'surface', sourceId,
    digest: ref.sha256, toolVersion: version });
}

const examples = [
  { id: 'rc-circuit-analyzer', args: { resistance_ohm: 1000, capacitance_f: 1e-6 },
    row: 1, cells: ['159.155', '-3.0103', '-45'],
    selection(s, result) { assert.deepEqual(s.range, [result.cutoff_hz, result.cutoff_hz]); } },
  { id: 'biosignal-stats', args: { csv: 'EMG,ECG\n0,-3\n0,3\n', noise_rms: 1 },
    row: 1, cells: ['ECG', '2', '3', '6', '0', '3', '9.54243'],
    selection(s) { assert.deepEqual(s.channels, ['ECG']); assert.equal(s.passage, 'Statistics for 2 samples'); } },
  { id: 'csv-experiment-compare', args: { baseline_csv: 'score,latency\n80,8\n120,12\n',
      candidate_csv: 'score,latency\n90,10\n120,14\n', lower_is_better: ['latency'] },
    row: 1, cells: ['latency', '10', '12', '2', '20', 'regression'],
    selection(s) { assert.deepEqual(s.channels, ['latency']); assert.match(s.passage, /delta 2 \(regression\)/); } }
];

function exampleOutput(example, plugin) {
  // Fixed, repository-owned examples only. The Rust suite exercises their sandboxed transport.
  const run = 'import json, runpy, sys\n' +
    'execute = runpy.run_path(sys.argv[1])["execute"]\n' +
    'print(json.dumps(execute(sys.argv[2], json.loads(sys.argv[3])), allow_nan=False))';
  const args = ['-I', '-B', '-c', run, path.join(packages, example.id, 'tool.py'),
    plugin.manifest.tools[0].name, JSON.stringify(example.args)];
  return JSON.parse(execFileSync('python3', args,
    { stdio: ['ignore', 'pipe', 'pipe'], timeout: 3000, encoding: 'utf8' }));
}

for (const example of examples) {
  test(example.id + ' renders tool output in Workspace and sends the chosen row to the Agent', { timeout: 5000 }, async t => {
    const plugin = loadPackage(example.id);
    const result = exampleOutput(example, plugin);
    const delivered = Promise.withResolvers();
    const h = mountPlugin(t, plugin, result, { onSelection: delivered.resolve });
    const g = guest(t, h);
    const update = nextEvent(g.window, 'athena:update');
    g.handshake();
    await update;
    assert.equal(h.container.firstElementChild.dataset.placement, 'workspace');
    const rows = g.document.querySelectorAll('tbody tr');
    assert.deepEqual(Array.from(rows[example.row].querySelectorAll('td'), td => td.textContent), example.cells);
    const select = g.document.querySelector('select');
    select.options[example.row].selected = true;
    const button = g.document.querySelector('button');
    assert.match(button.textContent, /send selection to agent/i);
    assert.equal(button.disabled, false);
    button.click();
    const selection = await delivered.promise;
    checkPin(selection, h.options.artifactRef, example.id + '/results', '1.0.0');
    assert.equal(selection.sourceKind, 'results');
    example.selection(selection, result);
  });
}

test('iframe grants scripts only and places the exact offline CSP before the guest', t => {
  const h = mountPlugin(t, loadPackage('biosignal-stats'));
  const frame = h.container.querySelector('iframe');
  assert.equal(frame.getAttribute('sandbox'), 'allow-scripts');
  assert.equal(frame.getAttribute('referrerpolicy'), 'no-referrer');
  const { document } = parseHTML(frame.srcdoc);
  const meta = document.head.firstElementChild;
  assert.equal(meta.getAttribute('http-equiv'), 'Content-Security-Policy');
  assert.equal(meta.getAttribute('content'), frame.getAttribute('csp'));
  assert.deepEqual(meta.getAttribute('content').split('; '), [
    "default-src 'none'", "script-src 'unsafe-inline'", "style-src 'unsafe-inline'", 'img-src data:',
    "connect-src 'none'", "navigate-to 'none'", "form-action 'none'", "base-uri 'none'", "frame-ancestors 'none'"
  ]);
  assert.equal(document.querySelectorAll('script').length, 1);
  for (const name of ['__TAURI__', '__TAURI_INTERNALS__']) {
    const g = guest(t, h, { [name]: {} });
    assert.equal(g.document, undefined, 'no plugin HTML ran with a native bridge present');
    assert.equal(g.connect, undefined);
    assert.equal(g.window.athenaSurface, undefined);
  }
  const clean = guest(t, h);
  assert.deepEqual(Object.keys(clean.window.athenaSurface).sort(), ['readArtifact', 'select']);
  assert.equal(clean.window.__TAURI__, undefined);
});

test('a secondary iframe load revokes the port and removes the guest', { timeout: 5000 }, async t => {
  const h = mountPlugin(t, loadPackage('biosignal-stats'));
  const g = guest(t, h);
  g.frame.dispatchEvent(new Event('load'));
  const initial = nextEvent(g.window, 'athena:update');
  g.handshake();
  await initial;
  const closed = new Promise(resolve => g.channel.port1.once('close', resolve));
  g.frame.dispatchEvent(new Event('load'));
  await closed;
  assert.equal(h.container.querySelector('iframe'), null);
  assert.throws(() => h.handle.update({}), /active project/);
});

test('only the versioned connect from this opaque frame binds a port', { timeout: 5000 }, async t => {
  const h = mountPlugin(t, loadPackage('biosignal-stats'), { sequence: 1 });
  const g = guest(t, h);
  const msg = JSON.parse(g.connect.data);
  assert.deepEqual(msg, { version: 1, type: 'connect', projectId, nonce: msg.nonce });
  assert.match(msg.nonce, /^[a-f0-9]{32}$/);
  for (const bad of [{ source: {} }, { origin: 'https://example.org' }, { ports: [] },
    ...[{ version: 2 }, { projectId: 'bench-b' }, { nonce: 'wrong' }, { type: 'update' }].map(
      patch => ({ data: JSON.stringify({ ...msg, ...patch }) }))]) {
    g.handshake(bad);
    assert.equal(g.channel.port2.onmessage, null);
  }
  const updated = nextEvent(g.window, 'athena:update');
  g.handshake();
  assert.equal((await updated).sequence, 1);
  const replay = new MessageChannel();
  t.after(() => { replay.port1.close(); replay.port2.close(); });
  g.handshake({ ports: [replay.port2] });
  assert.equal(replay.port2.onmessage, null);
});

test('update, resize, event, selection, dispose and restore preserve host state and project pin', { timeout: 5000 }, async t => {
  let project = projectId;
  const h = mountPlugin(t, loadPackage('biosignal-stats'), {}, { getProjectId: () => project });
  const g = guest(t, h);
  const initial = nextEvent(g.window, 'athena:update');
  g.handshake();
  await initial;

  const update = nextEvent(g.window, 'athena:update');
  h.handle.update({ run: 12 });
  assert.equal((await update).run, 12);
  const size = nextEvent(g.window, 'athena:resize');
  h.handle.resize(640, 320);
  assert.deepEqual({ ...await size }, { width: 640, height: 320 });
  const event = nextEvent(g.window, 'athena:event');
  h.handle.dispatchEvent('focus-row', { row: 2 });
  assert.deepEqual(structuredClone(await event), { name: 'focus-row', data: { row: 2 } });
  const selection = h.handle.selection({ channels: ['ECG'] });
  assert.deepEqual(h.selections, [selection]);
  h.handle.dispose();
  assert.equal(h.container.childElementCount, 0);
  assert.throws(() => h.handle.update({}), /active project/);
  project = 'bench-b';
  assert.throws(() => h.handle.restore(), /original active project/);
  project = projectId;
  const fresh = h.handle.restore();
  t.after(() => fresh.dispose());
  const restored = guest(t, h);
  assert.notEqual(restored.frame, g.frame);
  assert.notEqual(JSON.parse(restored.connect.data).nonce, JSON.parse(g.connect.data).nonce);
  const state = nextEvent(restored.window, 'athena:update');
  const bounds = nextEvent(restored.window, 'athena:resize');
  restored.handshake();
  assert.equal((await state).run, 12);
  assert.deepEqual({ ...await bounds }, { width: 640, height: 320 });
});

test('rejects oversized, foreign and ungranted requests before reading the pinned artifact', { timeout: 5000 }, async t => {
  const plugin = loadPackage('biosignal-stats');
  const readCap = { capabilityId: 'artifact.read', scope: 'results', version: '1', readOnly: true };
  plugin.manifest.required_permissions.push(readCap);
  const bytes = Buffer.alloc(9000, 42);
  const reads = [];
  const h = mountPlugin(t, plugin, {}, { artifactRef: artifact(bytes), readArtifact(request) {
    reads.push({ ...request });
    return bytes.subarray(request.offset, request.offset + request.length);
  } });
  const g = guest(t, h);
  const initial = nextEvent(g.window, 'athena:update');
  g.handshake();
  await initial;
  assert.throws(() => h.handle.update('é'.repeat(33000)), /byte limit/);
  assert.throws(() => h.handle.resize(16385, 1), /size/);
  assert.throws(() => h.handle.selection({ channels: Array(129).fill('ECG') }), /channels/);
  const envelope = { version: 1, projectId, type: 'selection', payload: { channels: ['ignored'] } };
  for (const bad of ['{', JSON.stringify({ ...envelope, version: 2 }), JSON.stringify({ ...envelope, projectId: 'other' }),
    JSON.stringify({ ...envelope, payload: { range: [2, 1] } }), JSON.stringify({ ...envelope, payload: { artifactId: 'other' } }),
    JSON.stringify({ ...envelope, payload: { passage: 'é'.repeat(33000) } })]) {
    g.channel.port1.postMessage(bad);
  }
  for (const [offset, length] of [[-1, 1], [0, 0], [0, 8193], [bytes.length - 1, 2], [0.5, 1]]) {
    g.window.athenaSurface.readArtifact('bad', offset, length);
  }
  const response = nextEvent(g.window, 'athena:artifact');
  g.window.athenaSurface.readArtifact('last', bytes.length - 1, 1);
  assert.deepEqual(structuredClone(await response), { requestId: 'last', offset: 8999, bytes: [42] });
  assert.deepEqual(reads, [{ projectId, artifactId: 'run-output', version: 3, sha256: hash(bytes), offset: 8999, length: 1 }]);
  assert.deepEqual(h.selections, []);

  h.grants.splice(h.grants.findIndex(g => g.capability === readCap), 1);
  g.window.athenaSurface.readArtifact('revoked', 0, 1);
  const barrier = Promise.withResolvers();
  h.options.onSelection = barrier.resolve;
  g.window.athenaSurface.select({ channels: ['ECG'] });
  await barrier.promise; // Same port: all preceding requests have reached the host.
  assert.equal(reads.length, 1);
  h.grants.splice(h.grants.findIndex(g => g.capability.capabilityId === 'selection.send'), 1);
  assert.throws(() => h.handle.selection({}), /Selection permission/);
});

for (const [surfaceId, placement] of [['large_csv', 'inline'], ['biomedical_signal', 'workspace'], ['nifti_2d', 'inspector']]) {
  test(surfaceId + ' mounts its real scientific viewer in ' + placement + ' and bridges its selection', async t => {
    const h = host();
    assert.equal(h.sdk.version, 1);
    assert.deepEqual(Array.from(h.sdk.placements), ['inline', 'workspace', 'inspector']);
    const csv = surfaceId === 'large_csv', signal = surfaceId === 'biomedical_signal';
    const bytes = csv ? Buffer.from('x,y\n2,3\n') : Buffer.alloc(16);
    const ref = h.window.AthenaSurfaceContract.createArtifactRef({ dataset_id: 'sample', version: 2, blob: {
      project_id: projectId, version: 1, sha256: hash(bytes), size_bytes: bytes.length,
      media_type: csv ? 'text/csv' : signal ? 'application/octet-stream' : 'application/x-nifti'
    } }, projectId, surfaceId, signal && { modality: 'ECG', channels: ['lead'], samplingHz: 2, encoding: 'float32le-interleaved' });
    const calls = [], selections = [];
    const handle = h.sdk.mount(h.container, { surfaceId, placement, artifactRef: ref, getProjectId: () => projectId,
      onSelection: s => selections.push(s), invoke(command, args) {
        calls.push(command);
        assert.equal(args.projectId, projectId);
        assert.equal(args.sha256, ref.sha256);
        if (csv || signal) return bytes.subarray(args.offset, args.offset + args.length);
        return { axis: args.axis, index: args.index, dims: [2, 2, 1], width: 2, height: 2,
          min: 0, max: 3, bricks_read: 1, manifest_sha256: hash('plane'), values: [0, 1, 2, 3] };
      } });
    t.after(() => handle.dispose());
    await handle.ready;
    assert.equal(h.container.firstElementChild.dataset.placement, placement);
    assert.ok(calls.length);
    assert.deepEqual([...new Set(calls)], [csv || signal ? 'native_blob_read_range' : 'native_blob_nifti_slice']);
    if (csv) {
      const row = h.container.querySelector('tbody input');
      row.checked = true;
      row.dispatchEvent(new Event('change'));
    }
    h.container.querySelector(signal ? 'button.rerun' : 'button').click();
    assert.equal(selections.length, 1);
    checkPin(selections[0], ref, surfaceId, null);
    if (csv) assert.deepEqual(JSON.parse(selections[0].passage).rows, [0]);
    if (signal) {
      assert.deepEqual(selections[0].channels, ['lead']);
      assert.deepEqual(selections[0].range, [0, 2]);
    }
    if (!csv && !signal) {
      assert.equal(selections[0].slice, 0);
      assert.equal(JSON.parse(selections[0].passage).axis, 'axial');
    }
  });
}

// Opt in on a machine with Chromium to check the browser-enforced origin and CSP as well.
if (process.argv.includes('--browser')) {
  test('Chromium isolates the three Workspace iframes from native APIs and enforces their CSP', async t => {
    const { chromium } = require('playwright');
    const browser = await chromium.launch({ executablePath: process.env.ATHENA_TEST_CHROMIUM });
    t.after(() => browser.close());
    const page = await browser.newPage();
    await page.route('https://preview.test/', route => route.fulfill({
      contentType: 'text/html', body: readFileSync(path.join(ui, '../athena-preview.html'))
    }));
    await page.goto('https://preview.test/');
    await page.evaluate(() => document.body.appendChild(document.createElement('div')).id = 'sdk-test');
    for (const example of examples) {
      const plugin = loadPackage(example.id);
      const data = exampleOutput(example, plugin);
      const ref = artifact(Buffer.from(JSON.stringify(data)));
      await page.evaluate(({ plugin, data, ref }) => {
        window.__TAURI__ = { core: {} };
        window.lastSelection = null;
        const grants = plugin.manifest.required_permissions.map(capability => ({ projectId: ref.projectId, capability }));
        window.handle = window.AthenaSurfaceSdk.mount(document.querySelector('#sdk-test'), {
          placement: 'workspace', surfaceId: 'results', artifactRef: ref, data, plugin,
          getProjectId: () => ref.projectId, getGrants: () => grants, onSelection: value => { window.lastSelection = value; }
        });
      }, { plugin, data, ref });
      const gui = page.frameLocator('#sdk-test iframe');
      await gui.locator('select').selectOption(String(example.row));
      assert.deepEqual(await gui.locator('tbody tr').nth(example.row).locator('td').allTextContents(), example.cells);
      const isolation = await gui.locator('body').evaluate(async () => {
        let parentError;
        try { void window.parent.__TAURI__; } catch (e) { parentError = e.name; }
        const violation = new Promise(resolve => document.addEventListener('securitypolicyviolation',
          event => resolve(event.effectiveDirective), { once: true }));
        await fetch('data:text/plain,offline-csp-check').catch(() => {});
        return { parentError, bridge: typeof window.__TAURI__, directive: await violation };
      });
      assert.deepEqual(isolation, { parentError: 'SecurityError', bridge: 'undefined', directive: 'connect-src' });
      await gui.getByRole('button', { name: 'Send selection to Agent' }).click();
      await page.waitForFunction(() => window.lastSelection);
      const selection = await page.evaluate(() => window.lastSelection);
      checkPin(selection, ref, example.id + '/results', '1.0.0');
      example.selection(selection, data);
      if (example === examples[0]) {
        const destination = 'https://navigation.test/';
        let requests = 0;
        await page.route(destination, route => { requests++; return route.abort(); });
        const blocked = page.evaluate(() => new Promise(resolve => {
          document.addEventListener('securitypolicyviolation', e => {
            if (e.effectiveDirective === 'frame-src') resolve(e.blockedURI);
          });
        }));
        await gui.locator('body').evaluate((_, url) => location.assign(url), destination);
        assert.equal(new URL(await blocked).origin, new URL(destination).origin);
        assert.equal(requests, 0);
      }
      await page.evaluate(() => window.handle.dispose());
    }
  });
}
