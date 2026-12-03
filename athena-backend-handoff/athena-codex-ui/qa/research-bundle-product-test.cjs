'use strict';

const test = require('node:test');
const assert = require('node:assert/strict');
const { createHash, webcrypto } = require('node:crypto');
const { readFileSync } = require('node:fs');
const path = require('node:path');
const vm = require('node:vm');
const { parseHTML, EventTarget, CustomEvent } = require('linkedom');

const active = 'lab', target = 'sampling', other = 'other';
const hash = value => createHash('sha256').update(value).digest('hex');
const sha = hash('bundle');
const reference = { mode: 'non_redistributable_digest_ref', acquisition: 'Request from custodian' };
const embedded = { mode: 'redistributable_embed' };
const choice = (datasetId, license, policy) => ({ datasetId, version: 1, sha256: hash(datasetId), license, policy });
const open = choice('calibration', 'Unspecified', reference);
const restricted = choice('controlled', 'Research agreement', reference);
const allowed = { ...open, license: 'CC0-1.0', policy: embedded };

function preview(projectId, targetProjectId, datasets, importing = false) {
  const entries = Object.fromEntries(datasets.map(d => ['datasets/' + d.datasetId, {
    artifact: { projectId: targetProjectId, artifactId: d.datasetId, version: 1, sha256: d.sha256, sizeBytes: 4 },
    kind: { type: 'dataset', license: d.license, policy: d.policy }
  }]));
  entries['results/sum'] = { artifact: { projectId: targetProjectId, artifactId: 'sum.txt', version: 1,
    sha256: hash('21'), sizeBytes: 2 }, kind: { type: 'artifact', deterministic: true } };
  return { projectId, targetProjectId, bundleSha256: importing ? sha : null,
    artifactCount: 1, notebookCount: 0, receiptCount: 0,
    totalBytes: 2 + 4 * datasets.filter(d => d.policy.mode === embedded.mode).length,
    licenses: [...new Set(datasets.map(d => d.license))], datasets, inheritedPolicies: {}, expectedMetrics: {},
    redistributionLicenses: ['CC0-1.0'], entries,
    datasetAccess: Object.fromEntries(datasets.map(d => ['datasets/' + d.datasetId,
      d.policy.mode === embedded.mode ? 'archive_only' : 'external_reference'])),
    digestOnly: datasets.filter(d => d.policy.mode === reference.mode).map(d => 'datasets/' + d.datasetId),
    secretScan: 'clear', conflict: false };
}

async function desktop(t) {
  const { document, window: dom } = parseHTML('<html><body><main></main></body></html>');
  // LinkeDOM lacks the browser select.value setter.
  const proto = dom.HTMLSelectElement.prototype;
  const desc = Object.getOwnPropertyDescriptor(proto, 'value');
  Object.defineProperty(proto, 'value', { configurable: true,
    get() { return (this.querySelector('option[selected]') || this.options[0])?.value; },
    set(v) { for (const o of this.options) o.toggleAttribute('selected', o.value === v); }
  });
  t.after(() => Object.defineProperty(proto, 'value', desc));
  const window = new EventTarget();
  const context = vm.createContext({ document, window, AbortController, MutationObserver: dom.MutationObserver,
    structuredClone, CustomEvent, crypto: webcrypto, setTimeout, clearTimeout, TextEncoder, TextDecoder });
  for (const file of ['surfaces-contract', 'surface-renderer', 'engineering-renderers', 'native-results',
    'workspace-shell', 'native-research-bundle', 'native-workspace-bridge']) {
    vm.runInContext(readFileSync(path.join(__dirname, '../ui', file + '.js'), 'utf8'), context, { filename: file + '.js' });
  }

  const requests = [], projects = new Set([active, other]);
  let selected = active;
  const snapshot = () => ({ engineKind: 'native', selectedProjectId: selected, selectedSessionId: null,
    projects: [...projects].map(id => ({ id, name: id })), sessions: [] });
  const expected = [];
  function expect(command, args, reply) {
    expected.push({ command, args: { projectId: selected, ...args }, reply });
  }
  const bridge = window.AthenaNativeWorkspaceBridge.mount(document.querySelector('main'), {
    snapshot: snapshot(), storage: null,
    invoke(command, args) {
      assert.equal(command, 'select_project');
      assert.ok(projects.has(args.projectId));
      selected = args.projectId;
      return snapshot();
    },
    async invokeBundle(command, args) {
      requests.push({ command, args: structuredClone(args) });
      const step = expected[requests.length - 1];
      if (step?.reply instanceof Error) throw step.reply;
      return structuredClone(await (typeof step?.reply === 'function' ? step.reply() : step?.reply));
    }
  });
  await bridge.ready;
  t.after(() => {
    bridge.destroy();
    assert.deepEqual(requests, expected.map(({ command, args }) => ({ command: 'native_bundle_' + command, args })));
  });
  const panel = () => document.querySelector('[data-bundle-action]').closest('details');
  const button = name => panel().querySelector('[data-bundle-action="' + name + '"]');
  const act = name => button(name).onclick();
  const imported = preview(active, target, [allowed, restricted], true);
  return { bridge, expect, projects, requests, panel, button, act, imported,
    status: () => panel().querySelector('output').textContent,
    async pick(p = imported) { expect('import_preview', {}, p); await act('import-preview'); },
    approve(reply) { expect('import_atomic', { targetProjectId: target, approval: { bundleSha256: sha } }, reply); return act('approve'); }
  };
}

test('export requires a reviewed license policy for each immutable dataset edition', async t => {
  const d = await desktop(t);
  const initial = preview(active, active, [open, restricted]);
  initial.inheritedPolicies['datasets/controlled'] = reference;
  d.expect('export_preview', { options: { datasets: [] } }, initial);
  assert.ok(d.button('export').disabled);
  await d.act('export-preview');
  const [publicRow, privateRow] = Array.from(d.panel().querySelectorAll('legend'), legend => legend.parentElement);
  assert.match(privateRow.textContent, new RegExp(restricted.sha256));
  assert.ok(privateRow.querySelector('input').readOnly);
  assert.ok(privateRow.querySelector('option[value="redistributable_embed"]').disabled);
  const license = publicRow.querySelector('input'), mode = publicRow.querySelector('select');
  assert.ok(mode.options[1].disabled);
  license.value = allowed.license;
  license.oninput();
  assert.ok(!mode.options[1].disabled);
  mode.value = embedded.mode;
  mode.onchange();
  assert.ok(d.button('export').disabled);
  const datasets = [allowed, restricted];
  const expected = d.panel().querySelector('textarea');
  const expectedMetrics = { sum: 21 };
  expected.value = JSON.stringify(expectedMetrics);
  expected.oninput();
  const options = { datasets, expectedMetrics };
  d.expect('export_preview', { options }, { ...preview(active, active, datasets), expectedMetrics });
  await d.act('export-preview');
  assert.match(d.panel().textContent, /Expected metric sum · 21/);
  expected.oninput();
  assert.ok(d.button('export').disabled);
  d.expect('export_preview', { options }, { ...preview(active, active, datasets), expectedMetrics });
  await d.act('export-preview');
  d.expect('export', { options }, { projectId: active, path: 'bundles/project-unique.athena' });
  await d.act('export');
  assert.match(d.status(), /bundles\/project-unique\.athena/);
});

test('host secret rejection clears export eligibility and displays a redacted error', async t => {
  const d = await desktop(t);
  const secret = ['sk', '-synthetic'].join('');
  const rejected = Object.assign(Error('Secret scan blocked the bundle.'), { code: 'bundle_secret', detail: secret });
  const options = { datasets: [] };
  d.expect('export_preview', { options }, rejected);
  await d.act('export-preview');
  assert.ok(d.button('export').disabled);
  d.expect('export_preview', { options }, preview(active, active, []));
  await d.act('export-preview');
  d.expect('export', { options }, rejected);
  await d.act('export');
  assert.equal(d.status(), rejected.message);
  assert.ok(!d.panel().textContent.includes(secret));
});

test('import review displays digests, licenses and acquisition instructions before approval', async t => {
  const d = await desktop(t);
  await d.pick();
  const text = d.panel().textContent;
  for (const value of [sha, hash('21'), allowed.sha256, restricted.sha256, restricted.license, reference.acquisition, 'CC0-1.0']) {
    assert.ok(text.includes(value));
  }
  assert.match(text, /Restore into the dataset registry after import/);
  assert.equal(d.requests.length, 1);
  assert.ok(!d.button('approve').disabled);
  assert.ok(d.button('reopen').disabled);
  await d.pick(null);
  assert.ok(d.button('approve').disabled);
  assert.ok(!d.panel().textContent.includes(sha));
});

test('changed bundle bytes require another preview and explicit approval', async t => {
  const d = await desktop(t);
  await d.pick();
  await d.approve(Error('Approval digest or target project mismatch.'));
  assert.match(d.status(), /mismatch/);
  assert.ok(d.button('approve').disabled);
  assert.ok(d.button('reopen').disabled);
  assert.equal(d.bridge.project.projectId, active);
});

test('existing project conflicts block approval and a raced conflict blocks reopen', async t => {
  const d = await desktop(t);
  await d.pick({ ...d.imported, conflict: true });
  assert.ok(d.button('approve').disabled);
  await d.act('approve');
  assert.match(d.status(), /already exists/);
  await d.pick();
  await d.approve(Error('A project with this identity already exists.'));
  assert.ok(d.button('reopen').disabled);
  assert.match(d.status(), /already exists/);
});

test('fresh project restores a dataset and compares a separately published edition', async t => {
  const d = await desktop(t);
  await d.pick();
  await d.approve(() => {
    d.projects.add(target);
    return { projectId: active, importedProjectId: target, datasetAccess: d.imported.datasetAccess };
  });
  assert.equal(d.bridge.project.projectId, active);
  await d.act('reopen');
  assert.equal(d.bridge.project.projectId, target);
  assert.ok(!d.panel().textContent.includes(sha));
  const metrics = { sum: 21 };
  d.panel().querySelectorAll('textarea')[1].value = JSON.stringify(metrics);
  const expectedArtifacts = { 'results/sum': d.imported.entries['results/sum'].artifact };
  const datasets = Object.fromEntries(Object.entries(d.imported.datasetAccess)
    .map(([entry, access]) => [entry, { access, artifact: d.imported.entries[entry].artifact }]));
  d.expect('verify_reproduction', { metrics, editions: {}, tolerance: null }, { projectId: target, expectedArtifacts, datasets, audit: {
    passed: false, metrics: { sum: { expected: 21, actual: 21, passed: true } },
    artifacts: { 'results/sum': { expected: hash('21'), actual: null, passed: false } }
  } });
  await d.act('audit');
  assert.match(d.panel().textContent, /Missing or different observations/);
  assert.match(d.panel().textContent, /Metric sum · Passed/);
  assert.match(d.panel().textContent, /sum\.txt v1 · New edition required/);
  d.expect('restore_dataset', { entry: 'datasets/calibration' }, { projectId: target, dataset: {
    dataset_id: 'calibration', version: 1, blob: { project_id: target, sha256: allowed.sha256 }
  } });
  await d.act('restore:datasets/calibration');
  assert.match(d.panel().textContent, /Available in the dataset registry/);
  assert.match(d.panel().textContent, /Acquire this dataset separately/);
  d.panel().querySelector('input[type="number"]').value = '2';
  d.expect('verify_reproduction', { metrics, editions: { 'results/sum': 2 }, tolerance: null }, {
    projectId: target, expectedArtifacts, datasets, audit: {
      passed: true, metrics: { sum: { expected: 21, actual: 21, passed: true } },
      artifacts: { 'results/sum': { expected: hash('21'), actual: hash('21'), passed: true } }
    }
  });
  await d.act('audit');
  assert.match(d.panel().textContent, /Supplied observations match/);
  assert.match(d.panel().textContent, /sum\.txt v1 vs v2 · Passed/);
});

test('switching projects retires pending previews and detached approval controls', async t => {
  const d = await desktop(t);
  await d.pick();
  const stale = d.button('approve');
  let resolve;
  const pending = new Promise(done => { resolve = done; });
  d.expect('import_preview', {}, pending);
  const picking = d.act('import-preview');
  await d.bridge.switchProject(other);
  resolve(d.imported);
  await picking;
  await stale.onclick();
  assert.ok(d.button('approve').disabled);
  assert.ok(!d.panel().textContent.includes(sha));
  await d.pick({ ...d.imported, projectId: active });
  assert.match(d.status(), /different project/);
  assert.ok(d.button('approve').disabled);
});
