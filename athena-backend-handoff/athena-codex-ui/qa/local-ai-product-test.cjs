'use strict';

const assert = require('node:assert/strict');
const { test } = require('node:test');
const { readFileSync } = require('node:fs');
const path = require('node:path');
const vm = require('node:vm');
const { webcrypto } = require('node:crypto');
const { parseHTML } = require('linkedom');

const source = readFileSync(path.join(__dirname, '../ui/native-local-ai.js'), 'utf8');
const modelId = 'lab/<img>-vision-tools-70b';
const profiles = [
  { id: 'mlx', adapterId: 'mlx-lm', displayName: 'MLX server', endpoint: 'http://127.0.0.1:8080/v1' },
  { id: 'desktop', adapterId: 'ollama', displayName: 'Workstation', endpoint: 'http://127.0.0.1:11434', isActive: true },
  { id: 'cloud', adapterId: 'openai-responses', displayName: 'External' }
];
const model = { model_id: modelId, quantization: 'Q4_K_M', context_length: 8192, disk_size_bytes: 555,
  backend: 'Ollama', hardware_backend: 'Cuda', capabilities: ['tools', 'vision'], supportsTools: true };
const proof = { model_id: modelId, streaming: { status: 'Verified' }, structured_json: { status: 'Failed', note: 'Invalid schema response' },
  embeddings: { status: 'Verified' }, tool_calling: { status: 'Unsupported' }, vision: { status: 'Unverified' } };
const report = { model, ttft_ms: 5.25, total_duration_ms: 100, tokens_per_second: 20, output_tokens: 2,
  peak_rss_bytes: 1024, load_time_ms: null, cancel_latency_ms: 0, tool_call_success_rate: 0, tool_call_attempts: 3,
  execution_origin: 'LoopbackTestServer', hardware_verification: 'PendingHardware' };
const hardware = ['Cpu', 'AppleSiliconMlx', 'Cuda', 'Rocm'].map(backend =>
  ({ backend, status: backend === 'Cpu' ? 'Active' : 'PendingHardware' }));
function deferred() {
  let resolve, reject;
  const promise = new Promise((ok, fail) => { resolve = ok; reject = fail; });
  return { promise, resolve, reject };
}

async function fixture() {
  const { document, window: dom } = parseHTML('<main></main>');
  const window = { crypto: webcrypto };
  vm.runInNewContext(source, { window, document, Intl });
  const ctx = { project: { id: 'a' }, activeProfileId: 'desktop', providerId: 'ollama', available: true, modelSelection: true };
  const calls = [], overrides = new Map();
  const handlers = {
    native_list_provider_profiles: () => profiles,
    native_local_ai_hardware_status: () => hardware,
    native_local_ai_test_connection: () => ({ state: 'Ready', latency_ms: 0.25 }),
    native_local_ai_discover: ({ scope }) => ({ ...scope, binding: 'bound-' + scope.profileId,
      models: [{ ...model }, { model_id: 'other' }] }),
    native_local_ai_probe_capabilities: () => structuredClone(proof),
    native_local_ai_benchmark: () => structuredClone(report),
    native_local_ai_select_model: () => ({ engineKind: 'native' }),
    native_local_ai_cancel: () => true
  };
  const bridge = mutation => async (suffix, args = {}) => {
    const command = 'native_' + suffix;
    calls.push({ command, args: structuredClone(args), mutation });
    assert.ok(handlers[command], command);
    return (overrides.get(command) || handlers[command])(args);
  };
  const slot = document.querySelector('main');
  const panel = window.AthenaNativeLocalAi.mount(slot, { invoke: bridge(false), mutate: bridge(true), getContext: () => ctx });
  await panel.update(true);
  const q = name => slot.querySelector('[data-local="' + name + '"]');
  const click = name => {
    assert.equal(Boolean(q(name).disabled), false, name + ' must be enabled');
    // Await the same handler the browser invokes.
    return q(name).onclick(new dom.Event('click'));
  };
  const change = (name, value) => {
    const pick = [...q(name).options].find(o => o.value === value);
    assert.ok(pick);
    pick.selected = true;
    q(name).dispatchEvent(new dom.Event('change'));
  };
  const last = name => calls.filter(c => c.command === 'native_local_ai_' + name).at(-1);
  const ready = async () => { await click('discover'); await click('probe'); };
  return { ctx, panel, calls, overrides, q, click, change, last, ready, slot };
}

test('configured server selection and installed model metadata are scoped and safely rendered', async () => {
  const f = await fixture();
  assert.deepEqual([...f.q('server').options].map(o => o.value), ['mlx', 'desktop']);
  assert.equal(f.q('server').value, 'desktop');
  await f.click('discover');
  assert.deepEqual(f.last('discover').args, { scope: { projectId: 'a', profileId: 'desktop' } });
  assert.equal(f.q('model').options[0].textContent, modelId);
  assert.equal(f.slot.querySelector('img'), null);
  for (const term of ['Q4_K_M', '8,192', '555 bytes', 'Cuda']) assert.ok(f.q('metadata').textContent.includes(term));
  f.change('server', 'mlx');
  assert.equal(f.q('model').options.length, 0);
  await f.ready();
  assert.equal(f.q('select').disabled, true);
  assert.equal(f.last('probe_capabilities').args.scope.profileId, 'mlx');
});

test('connection tests render host load state, latency and reachability errors', async () => {
  const f = await fixture();
  await f.click('test');
  assert.match(f.q('health').textContent, /Ready · 0.25 ms/);
  f.overrides.set('native_local_ai_test_connection', () => ({ state: 'Unavailable', latency_ms: 12, error: { message: 'Connection refused' } }));
  await f.click('test');
  assert.match(f.q('health').textContent, /Unavailable · 12 ms/);
  assert.match(f.q('status').textContent, /Connection refused/);
});

test('only per-model probe evidence produces verified badges and permits selection', async () => {
  const f = await fixture();
  await f.click('discover');
  assert.equal(f.q('select').disabled, true);
  assert.deepEqual([...f.q('badges').children].map(e => e.dataset.status), Array(5).fill('Unverified'));
  await f.click('probe');
  assert.deepEqual([...f.q('badges').children].map(e => e.dataset.status),
    ['Verified', 'Unverified', 'Unsupported', 'Verified', 'Unverified']);
  assert.match(f.q('badges').textContent, /Invalid schema response/);
  assert.equal(f.q('select').disabled, false);
  await f.click('select');
  assert.deepEqual(f.last('select_model'), { command: 'native_local_ai_select_model',
    args: { scope: { projectId: 'a', profileId: 'desktop' }, pin: { binding: 'bound-desktop', model: modelId } }, mutation: true });
  f.change('model', 'other');
  assert.equal(f.q('select').disabled, true);
  assert.equal(f.q('badges').querySelector('[data-status="Verified"]'), null);
});

test('benchmark renders measurements, missing samples, execution origin and pending hardware', async () => {
  const f = await fixture();
  await f.click('discover');
  await f.click('benchmark');
  assert.equal(f.q('table').hidden, false);
  const rows = [...f.q('results').children].map(tr => tr.textContent);
  assert.deepEqual(rows, ['Time to first text5.25 ms', 'Stream duration100 ms', 'Output tokens2', 'Throughput20 tok/s',
    'Client peak RSS1,024 bytes', 'Model loadUnavailable', 'Reader cancellation0 ms', 'Tool success0 % (3 attempts)']);
  assert.equal(f.q('origin').textContent, 'LoopbackTestServer · PendingHardware');
  assert.match(f.last('benchmark').args.operationId, /^[0-9a-f-]{36}$/);
  f.change('model', 'other');
  assert.equal(f.q('table').hidden, true);
});

test('cancels a stalled benchmark by its operation ID and a project stream by its session and run', async () => {
  const f = await fixture(), pending = deferred();
  f.overrides.set('native_local_ai_benchmark', () => pending.promise);
  await f.click('discover');
  const work = f.click('benchmark');
  assert.equal(f.q('cancel').hidden, false);
  await f.click('cancel');
  assert.deepEqual(f.last('cancel').args, { projectId: 'a', target: { kind: 'diagnostic', operationId: f.last('benchmark').args.operationId } });
  pending.reject(new Error('Local runtime request cancelled'));
  await work;
  assert.match(f.q('status').textContent, /cancelled/);
  assert.equal(f.q('cancel').hidden, true);
  assert.equal(f.q('table').hidden, true);
  f.ctx.activeStream = { projectId: 'a', sessionId: 'chat', runId: 'turn' };
  f.panel.update(true);
  await f.click('stop');
  assert.deepEqual(f.last('cancel').args, { projectId: 'a', target: { kind: 'stream', sessionId: 'chat', runId: 'turn' } });
  f.ctx.activeStream.projectId = 'foreign';
  f.panel.update(true);
  assert.equal(f.q('stop').hidden, true);
});

test('host matrix keeps Metal, CUDA and ROCm pending regardless of model hardware metadata', async () => {
  const f = await fixture();
  await f.click('discover');
  assert.deepEqual([...f.q('hardware').children].map(el => el.textContent),
    ['CPU · Active', 'Apple Silicon MLX / Metal · PendingHardware', 'CUDA · PendingHardware', 'ROCm · PendingHardware']);
  assert.deepEqual(f.last('hardware_status').args, { projectId: 'a' });
});

test('switching projects cancels pending probe and discards its late reply across a round trip', async () => {
  const f = await fixture(), pending = deferred();
  await f.click('discover');
  f.overrides.set('native_local_ai_probe_capabilities', () => pending.promise);
  const work = f.click('probe');
  f.ctx.project = { id: 'b' };
  await f.panel.update(true);
  assert.equal(f.last('cancel').args.projectId, 'a');
  assert.equal(f.q('model').options.length, 0);
  await f.click('discover');
  assert.equal(f.last('discover').args.scope.projectId, 'b');
  f.ctx.project = { id: 'a' };
  await f.panel.update(true);
  pending.resolve(proof);
  await work;
  assert.equal(f.q('badges').children.length, 0);
  assert.equal(f.q('select').disabled, true);
  assert.equal(f.q('status').textContent, '');
});

test('rediscovery restores saved model evidence and ignores receipts for a different model', async () => {
  const f = await fixture();
  f.overrides.set('native_local_ai_discover', ({ scope }) => ({ ...scope, binding: 'bound-desktop',
    models: [{ ...model, probe: proof, benchmark: report }, { model_id: 'other', probe: proof, benchmark: report }] }));
  await f.click('discover');
  assert.equal(f.q('select').disabled, false);
  assert.equal(f.q('table').hidden, false);
  f.change('model', 'other');
  assert.equal(f.q('select').disabled, true);
  assert.equal(f.q('table').hidden, true);
  assert.equal(f.q('badges').querySelector('[data-status="Verified"]'), null);
});

test('launcher scope, empty catalog and closing the panel clear previous data', async () => {
  const f = await fixture();
  f.ctx.activeProfileId = null;
  await f.panel.update(true);
  f.overrides.set('native_local_ai_discover', ({ scope }) => ({ ...scope, binding: 'launcher', models: [] }));
  await f.click('discover');
  assert.deepEqual(f.last('discover').args.scope, { profileId: null, projectId: 'a' });
  assert.match(f.q('status').textContent, /no installed models/);
  f.panel.update(false);
  assert.equal(f.slot.firstElementChild.hidden, true);
  assert.equal(f.q('hardware').children.length, 0);
  f.panel.destroy();
  assert.equal(f.slot.children.length, 0);
});
