'use strict';

const test = require('node:test');
const assert = require('node:assert/strict');
const { execFileSync } = require('node:child_process');
const { createHash } = require('node:crypto');
const fs = require('node:fs');
const os = require('node:os');
const path = require('node:path');
const { DatabaseSync } = require('node:sqlite');
const { host, guest, nextEvent, examples, packages } = require('./plugin-surface-fixture.cjs');

const projectId = 'study';
const hash = bytes => createHash('sha256').update(bytes).digest('hex');
const linuxOnly = { skip: process.platform !== 'linux' && 'The plugin QA transport requires Linux.' };
let binary;

test.before(() => {
  const build = execFileSync('cargo', ['test', '--manifest-path', 'src-tauri/Cargo.toml',
    '--bin', 'athena-desktop', '--no-run', '--message-format=json'], {
    cwd: path.resolve(__dirname, '../../..'), encoding: 'utf8', maxBuffer: 16 * 1024 * 1024,
    stdio: ['ignore', 'pipe', 'inherit']
  });
  binary = build.trimEnd().split('\n').map(line => JSON.parse(line)).find(msg =>
    msg.reason === 'compiler-artifact' && msg.target.name === 'athena-desktop' &&
    msg.profile.test && msg.executable)?.executable;
  assert.ok(binary, 'Cargo must provide the current desktop test executable');
});

function fixture(t) {
  const root = fs.mkdtempSync(path.join(os.tmpdir(), 'athena-plugin-qa-'));
  t.after(() => fs.rmSync(root, { recursive: true, force: true }));
  const db = path.join(root, 'private', 'workspace.sqlite');
  const env = { ...process.env, ATHENA_PLUGIN_QA_DB: db, ATHENA_PLUGIN_QA_OS: 'linux',
    ATHENA_PLUGIN_QA_APPROVE: 'no' };
  delete env.ATHENA_PLUGIN_QA_CATALOG;
  const calls = [];
  function invoke(command, args) {
    calls.push(command);
    const request = path.join(root, 'request.json');
    fs.writeFileSync(request, JSON.stringify({ command, args }));
    const input = fs.openSync(request, 'r');
    let out;
    try {
      out = execFileSync(binary, ['--ignored', '--exact', '--nocapture',
        'native::plugin_sdk::tests::linux::product_qa_transport'], {
        env, stdio: [input, 'pipe', 'pipe'], encoding: 'utf8', timeout: 15000
      });
    } finally {
      fs.closeSync(input);
    }
    const line = out.match(/^ATHENA_PLUGIN_REPLY (.+)$/m);
    assert.ok(line, 'Expected a reply from the Rust QA transport running on Linux');
    const reply = JSON.parse(line[1]);
    if (reply.error) throw Object.assign(new Error(reply.error.message), { code: reply.error.code });
    return reply.ok;
  }
  function startHost() {
    const h = host(['native-plugin-sdk.js']);
    const selected = Promise.withResolvers();
    h.window.__TAURI__ = { core: { invoke } };
    h.native = h.window.AthenaNativePluginSdk.create({
      invoke: h.window.__TAURI__.core.invoke, getProjectId: () => projectId, onSelection: selected.resolve
    });
    t.after(() => h.native.dispose());
    return { ...h, selected: selected.promise };
  }
  return { root, db, env, calls, startHost };
}

// All three shipped examples declare Workspace. Give temporary manifest copies a
// new placement and a read grant to exercise the other placements and the range broker.
function catalogFor(f, id, placement) {
  let dir = path.join(packages, id);
  if (placement !== 'workspace') {
    const catalog = path.join(f.root, 'catalog');
    const copy = path.join(catalog, id);
    fs.cpSync(dir, copy, { recursive: true });
    dir = copy;
    const file = path.join(copy, 'plugin.json');
    const manifest = JSON.parse(fs.readFileSync(file));
    manifest.surfaces[0].placement = placement;
    manifest.required_permissions.push({ capabilityId: 'artifact.read', scope: 'results', version: '1', readOnly: true });
    fs.writeFileSync(file, JSON.stringify(manifest));
    f.env.ATHENA_PLUGIN_QA_CATALOG = catalog;
  }
  return dir;
}

function publication(db, artifact) {
  const store = new DatabaseSync(db, { readOnly: true });
  try {
    const rows = store.prepare('SELECT version, digest, bytes FROM native_publications WHERE project=? AND name=?')
      .all(projectId, artifact.name);
    assert.equal(rows.length, 1);
    const [{ version, digest, bytes }] = rows;
    assert.equal(version, artifact.version);
    assert.equal(digest, artifact.sha256);
    assert.equal(hash(bytes), digest);
    assert.equal(bytes.length, artifact.size);
    return Buffer.from(bytes);
  } finally {
    store.close();
  }
}

for (const example of examples) {
  for (const placement of ['workspace', 'inline', 'inspector']) {
    test(example.id + ' lifecycle in ' + placement, { ...linuxOnly, timeout: 60000 }, async t => {
      const f = fixture(t);
      const dir = catalogFor(f, example.id, placement);
      const manifest = JSON.parse(fs.readFileSync(path.join(dir, 'plugin.json')));
      const first = f.startHost();
      const listings = await first.native.discover();
      if (placement === 'workspace') {
        assert.deepEqual(listings.map(i => i.manifest.plugin_id).sort(), examples.map(e => e.id).sort());
      }
      const listing = listings.find(i => i.manifest.plugin_id === example.id);
      const pin = first.window.AthenaNativePluginSdk.pinOf(listing);
      const files = ['plugin.json', manifest.installation_requirements.entry, manifest.surfaces[0].entry];
      assert.equal(pin.packageSha256, hash(files.map(n => hash(fs.readFileSync(path.join(dir, n)))).join('')));
      assert.deepEqual((await first.native.validate(pin)).manifest, manifest);
      await assert.rejects(first.native.validate({ ...pin, packageSha256: '0'.repeat(64) }), { code: 'plugin_integrity' });
      assert.deepEqual(await first.native.install(pin), { pin: { ...pin }, enabled: false, grants: [], latestInvocation: null });
      await first.native.setEnabled(pin, true);
      const tool = manifest.tools[0].name;
      await assert.rejects(first.native.requestPermission(pin), { code: 'approval_declined' });
      await assert.rejects(first.native.invokeTool(pin, tool, example.args), /Approve this tool/);
      f.env.ATHENA_PLUGIN_QA_APPROVE = 'yes';
      const grants = await first.native.requestPermission(pin);
      assert.deepEqual(grants.map(g => g.capability), manifest.required_permissions);
      const invocationId = 'qa-run';
      const result = await first.native.invokeTool(pin, tool, example.args, { invocationId });
      assert.equal(result.receipt.status, 'completed', result.receipt.summary);
      assert.equal(result.receipt.provenance.digest, pin.packageSha256);
      assert.equal(result.publishedArtifacts.length, 1);
      const [artifact] = result.publishedArtifacts;
      assert.deepEqual(result.receipt.outputDigests, [artifact.sha256]);
      const bytes = publication(f.db, artifact);
      first.native.dispose();

      const h = f.startHost();
      const { installed } = await h.native.validate(pin);
      assert.equal(installed.enabled, true);
      assert.deepEqual(installed.grants, grants);
      assert.equal(installed.latestInvocation, invocationId);
      assert.deepEqual(await h.native.invokeTool(pin, tool, example.args, { invocationId }), result);
      const surface = { pin, placement, surfaceId: 'results', invocationId: installed.latestInvocation };
      await assert.rejects(h.native.mountSurface(h.container, { ...surface,
        placement: placement === 'inline' ? 'workspace' : 'inline' }), { code: 'plugin_permission' });
      await h.native.mountSurface(h.container, surface);
      assert.equal(h.container.firstElementChild.dataset.placement, placement);
      const frame = h.container.querySelector('iframe');
      assert.equal(frame.getAttribute('sandbox'), 'allow-scripts');
      assert.match(frame.getAttribute('csp'), /connect-src 'none'/);
      for (const injection of [{ __TAURI__: {} }, { __TAURI_INTERNALS__: {} }, { ipc: {} },
        { chrome: { webview: {} } }, { webkit: { messageHandlers: { ipc: {} } } }]) {
        const blocked = guest(t, h, injection);
        assert.equal(blocked.connect, undefined);
        assert.equal(blocked.document, undefined);
        assert.equal(blocked.window.athenaSurface, undefined);
      }
      const g = guest(t, h);
      assert.deepEqual(Object.keys(g.window.athenaSurface).sort(), ['readArtifact', 'select']);
      assert.equal(g.window.__TAURI__, undefined);
      assert.equal(g.window.__TAURI_INTERNALS__, undefined);
      const updated = nextEvent(g.window, 'athena:update');
      g.handshake();
      const data = structuredClone(await updated);
      assert.deepEqual(data, JSON.parse(bytes));
      const row = g.document.querySelectorAll('tbody tr')[example.row];
      assert.deepEqual(Array.from(row.querySelectorAll('td'), td => td.textContent), example.cells);
      if (placement !== 'workspace') {
        const response = nextEvent(g.window, 'athena:artifact');
        g.window.athenaSurface.readArtifact('sample', 4, 12);
        assert.deepEqual(structuredClone(await response), { requestId: 'sample', offset: 4, bytes: [...bytes.subarray(4, 16)] });
      }
      // The following valid selection is a barrier on the same ordered port.
      const beforeSelection = f.calls.length;
      g.channel.port1.postMessage(JSON.stringify({ version: 1, projectId,
        type: 'native_plugin_sdk_uninstall', payload: {} }));
      g.document.querySelector('select').options[example.row].selected = true;
      g.document.querySelector('button').click();
      const selection = await h.selected;
      assert.deepEqual(f.calls.slice(beforeSelection), ['native_plugin_sdk_surface_html']);
      assert.equal(selection.projectId, projectId);
      assert.equal(selection.sourceKind, surface.surfaceId);
      assert.equal(selection.artifactId, artifact.name);
      assert.equal(selection.artifactVersion, artifact.version);
      assert.equal(selection.sha256, artifact.sha256);
      assert.deepEqual(selection.provenance, { projectId, sourceKind: 'surface', sourceId: example.id + '/results',
        digest: artifact.sha256, toolVersion: manifest.version });
      example.selection(selection, data);
      const rerun = await h.native.invokeTool(pin, tool, example.args, { selection });
      assert.equal(rerun.receipt.status, 'completed');

      await h.native.uninstall(pin);
      assert.equal(h.container.querySelector('iframe'), null);
      assert.equal((await h.native.validate(pin)).installed, null);
      await assert.rejects(h.native.invokeTool(pin, tool, example.args), /Approve this tool/);
      await assert.rejects(h.native.mountSurface(h.container, surface));
      assert.deepEqual(publication(f.db, artifact), bytes);
    });
  }
}

test('invalid manifest fails discovery before installation', linuxOnly, async t => {
  const f = fixture(t);
  const dir = catalogFor(f, examples[0].id, 'inline');
  const file = path.join(dir, 'plugin.json');
  const manifest = JSON.parse(fs.readFileSync(file));
  manifest.schema_version++;
  fs.writeFileSync(file, JSON.stringify(manifest));
  await assert.rejects(f.startHost().native.discover(), { code: 'plugin_manifest' });
});

for (const osName of ['macos', 'windows', 'freebsd']) {
  test(osName + ' fails closed before opening the store', linuxOnly, async t => {
    const f = fixture(t);
    f.env.ATHENA_PLUGIN_QA_OS = osName;
    const { native } = f.startHost();
    await assert.rejects(native.discover(), { code: 'plugin_platform' });
    assert.equal(fs.existsSync(f.db), false);
  });
}

test('the actual host rejects the plugin executor outside Linux', { skip: process.platform === 'linux' }, () => {
  const name = 'native::plugin_sdk::tests::unsupported_hosts_reject_the_executor';
  const output = execFileSync(binary, ['--exact', name], { encoding: 'utf8', timeout: 15000 });
  assert.ok(output.includes(`test ${name} ... ok`), 'The native platform assertion must run and pass.');
});
