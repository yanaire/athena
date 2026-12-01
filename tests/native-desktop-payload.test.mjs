import assert from 'node:assert/strict';
import { copyFile, mkdir, mkdtemp, readFile, readdir, rm, writeFile } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import { dirname, join } from 'node:path';
import { test } from 'node:test';
import { desktopBuildPlan } from '../scripts/build-desktop.mjs';
import { nativeFrontend, nativeReleaseDirectory, payloadFiles, payloadInventory, sha256, verifyNativeHost,
  verifyPayloadInventory, windowsStorage } from '../scripts/native-desktop-payload.mjs';

const darwin = { platform: 'darwin', arch: 'arm64', target: 'aarch64-apple-darwin' };
const windows = { platform: 'win32', arch: 'x64', target: 'x86_64-pc-windows-msvc' };
const root = new URL('../', import.meta.url);

test('both targets use the default native payload and locked unsigned Tauri build', async () => {
  for (const [host, bundle] of [[darwin, 'app'], [windows, 'nsis']]) {
    const plan = desktopBuildPlan(['--target', host.target], host);
    assert.equal(plan.nativeOnly, true);
    assert.deepEqual(plan.tauriArgs, ['build', '--target', host.target, '--bundles', bundle, '--no-sign', '--', '--locked']);
    assert.deepEqual(desktopBuildPlan(['--native-only'], host), plan);
    assert.equal(nativeReleaseDirectory('checkout', host.target),
      join('checkout', 'src-tauri', 'target', host.target, 'release'));
    assert.throws(() => desktopBuildPlan(['--local-chatgpt'], host), /Usage/);
    assert.throws(() => desktopBuildPlan(['--target'], host), /Usage/);
    assert.throws(() => desktopBuildPlan(['--bundles', 'msi'], host), /Usage/);
  }
  assert.ok(nativeFrontend.includes('native.html'));
  assert.ok(!nativeFrontend.includes('index.html'));
  for (const path of nativeFrontend) await readFile(new URL(`src-tauri/frontend/${path}`, root));
});

async function inventoryFixture(t) {
  const directory = await mkdtemp(join(tmpdir(), 'athena-native-inventory-'));
  t.after(() => rm(directory, { recursive: true, force: true }));
  const paths = [
    'host/analysis-runtime/python.wasm',
    'host/analysis-runtime/python/lib/python3.15/os.py',
    'host/analysis-runtime/python/lib/python3.15/examples/d3-flame-graph/index.js',
    'host/analysis-runtime/python/lib/python3.15/examples/d3/index.js',
  ];
  for (const path of paths) {
    await mkdir(dirname(join(directory, path)), { recursive: true });
    await writeFile(join(directory, path), path);
  }
  return { directory, paths, allowlist: await payloadInventory(directory, paths) };
}

test('native inventory accepts the same files in a different order with either path separator', async t => {
  const { directory, paths, allowlist } = await inventoryFixture(t);
  assert.deepEqual(await payloadFiles(directory), paths.toSorted());
  await verifyPayloadInventory(directory, paths.toReversed().map(path => path.replaceAll('/', '\\')), allowlist);
});

test('native inventory rejects a missing file', async t => {
  const { directory, paths, allowlist } = await inventoryFixture(t);
  await rm(join(directory, paths[0]));
  await assert.rejects(verifyPayloadInventory(directory, await payloadFiles(directory), allowlist), /Missing native payload file/);
});

test('native inventory rejects an unexpected file', async t => {
  const { directory, allowlist } = await inventoryFixture(t);
  await writeFile(join(directory, 'unexpected.txt'), 'extra');
  await assert.rejects(verifyPayloadInventory(directory, await payloadFiles(directory), allowlist), /Unexpected native payload file/);
});

test('native inventory rejects duplicate paths after separator normalization', async t => {
  const { directory, paths, allowlist } = await inventoryFixture(t);
  const duplicate = paths[0].replaceAll('/', '\\');
  await assert.rejects(verifyPayloadInventory(directory, [...paths, duplicate], allowlist), /Duplicate native payload path/);
  await assert.rejects(verifyPayloadInventory(directory, paths, [...allowlist, { path: duplicate }]), /Duplicate native allowlist path/);
});

test('native inventory rejects a wrong file SHA-256 hash', async t => {
  const { directory, paths, allowlist } = await inventoryFixture(t);
  await writeFile(join(directory, paths[0]), 'changed bytes');
  await assert.rejects(verifyPayloadInventory(directory, await payloadFiles(directory), allowlist), /Native payload SHA-256 mismatch/);
});

test('native inventory rejects legacy components even if listed', async () => {
  for (const path of [
    'node', 'Node.exe', 'node-v24.22.3-darwin-arm64.tar.gz', 'athena-node.exe', 'athena-node-aarch64-apple-darwin',
    'host/node_modules/pkg/index.js', 'host/analysis-runtime/python/lib/python3.15/pi-ai/package.json',
    'host/@earendil-works/pi-coding-agent/package.json', 'host/@mariozechner/pi-ai/package.json', 'host/pi-ai-1.6.0.tgz',
    'host/pi-unknown/package.json', 'host/runtime/server.ts', 'host/analysis-runtime/photon_rs_bg.wasm',
    'host/analysis-runtime/photonx.wasm', 'host/proxy-agent-negotiate/package.json',
    'host/proxy-agent-negotiate-1.1.0.tgz',
  ]) {
    await assert.rejects(verifyPayloadInventory('.', [path], [{ path }]), /Unexpected legacy or build-only payload/);
  }
});

async function nativeHostFixture(t, platform) {
  const host = await mkdtemp(join(tmpdir(), 'athena-native-payload-'));
  t.after(() => rm(host, { recursive: true, force: true }));
  const put = async (path, content = 'fixture') => {
    const destination = join(host, path);
    await mkdir(dirname(destination), { recursive: true });
    await writeFile(destination, content);
  };
  await put('provenance.json', JSON.stringify({ profile: 'native-only', target: platform.target }));
  for (const path of [
    'licenses/Athena-LICENSE', 'analysis-runtime/python.wasm', 'analysis-runtime/qjs.wasm',
    'analysis-runtime/quickjs-LICENSE.txt', 'analysis-runtime/provenance.json', 'analysis-runtime/python/LICENSE',
    'analysis-runtime/python/lib/python3.15/os.py',
  ]) await put(path);
  const wasi = new URL('docs/m42/notices/wasi/', root);
  await mkdir(join(host, 'licenses/wasi'));
  for (const license of await readdir(wasi)) {
    if (license !== 'README.md') await copyFile(new URL(license, wasi), join(host, 'licenses/wasi', license));
  }
  return { host, put };
}

test('native resource audit rejects legacy packages, WASM and runtime files', async t => {
  const { host, put } = await nativeHostFixture(t, darwin);
  await verifyNativeHost(host, darwin);
  for (const [root, file] of [
    ['analysis-runtime/python/lib/python3.15/node_modules', 'pi/package.json'],
    ['analysis-runtime/python/lib/python3.15/photon_rs_bg.wasm'],
    ['analysis-runtime/python/lib/python3.15/proxy-agent-negotiate', 'package.json'],
    ['runtime/server.ts'],
  ]) {
    await put(file ? `${root}/${file}` : root);
    await assert.rejects(verifyNativeHost(host, darwin), /Unexpected legacy or build-only payload/);
    await rm(join(host, root), { recursive: true });
  }
});

test('native Windows host requires the storage helper and its matching configuration hashes', async t => {
  const { host, put } = await nativeHostFixture(t, windows);
  await assert.rejects(verifyNativeHost(host, windows), /Missing native resource: runtime\/windows-private-storage.exe/);
  await put(windowsStorage, 'storage helper');
  const configuration = windowsStorage + '.config';
  await assert.rejects(verifyNativeHost(host, windows), /Missing native resource: runtime\/windows-private-storage.exe.config/);
  await put(configuration, 'storage configuration');
  await put('provenance.json', JSON.stringify({ profile: 'native-only', target: windows.target,
    windowsStorage: { framework: '4.8', target: windows.target,
      executableSha256: await sha256(join(host, windowsStorage)),
      configurationSha256: await sha256(join(host, configuration)) } }));
  await verifyNativeHost(host, windows);
  await put(configuration, 'changed configuration');
  await assert.rejects(verifyNativeHost(host, windows), { code: 'ERR_ASSERTION' });
});
