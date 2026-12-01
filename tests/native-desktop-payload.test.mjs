import assert from 'node:assert/strict';
import { copyFile, mkdir, mkdtemp, readFile, readdir, rm, writeFile } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import { dirname, join } from 'node:path';
import { test } from 'node:test';
import { desktopBuildPlan } from '../scripts/build-desktop.mjs';
import { nativeFrontend, payloadFiles, verifyNativeHost } from '../scripts/native-desktop-payload.mjs';

const darwin = { platform: 'darwin', arch: 'arm64', target: 'aarch64-apple-darwin' };
const root = new URL('../', import.meta.url);
const config = async name => JSON.parse(await readFile(new URL(`src-tauri/${name}`, root), 'utf8'));

test('native-only uses its own Cargo feature, frontend and exact Tauri payload', async () => {
  const normal = desktopBuildPlan([], darwin);
  const native = desktopBuildPlan(['--native-only'], darwin);
  assert.equal(normal.nativeOnly, false);
  assert.equal(native.nativeOnly, true);
  assert.deepEqual(native.tauriArgs.slice(5), [
    '--config', 'src-tauri/tauri.native-only.conf.json', '--features', 'native-only', '--no-sign', '--', '--locked',
  ]);
  assert.throws(() => desktopBuildPlan(['--native-only', '--local-chatgpt'], darwin), /Choose one desktop build profile/);
  const base = await config('tauri.conf.json');
  const overlay = await config('tauri.native-only.conf.json');
  assert.deepEqual(Object.keys(base.bundle.resources), ['desktop-generated/host']);
  assert.deepEqual(overlay.bundle.resources, {
    'desktop-generated/host': null, 'desktop-generated/native-only/host': 'host',
  });
  assert.deepEqual(overlay.bundle.externalBin, ['desktop-generated/native-only/bin/athena-sandbox']);
  assert.equal(overlay.build.frontendDist, 'desktop-generated/native-only/frontend');
  assert.equal(nativeFrontend.includes('index.html'), false);
});

test('native resource audit rejects legacy packages, WASM and runtime files', async () => {
  const host = await mkdtemp(join(tmpdir(), 'athena-native-payload-'));
  const put = async (path, content = 'fixture') => {
    const destination = join(host, path);
    await mkdir(dirname(destination), { recursive: true });
    await writeFile(destination, content);
  };
  try {
    await put('provenance.json', JSON.stringify({ profile: 'native-only', target: darwin.target }));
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
    await verifyNativeHost(host, darwin);
    const paths = await payloadFiles(host);
    assert.ok(paths.indexOf('analysis-runtime/python.wasm') < paths.indexOf('analysis-runtime/python/LICENSE'));
    for (const path of ['analysis-runtime/python/lib/python3.15/node_modules/pi/package.json',
      'analysis-runtime/python/lib/python3.15/photon_rs_bg.wasm',
      'analysis-runtime/python/lib/python3.15/proxy-agent-negotiate/package.json',
      'runtime/server.ts']) {
      await put(path);
      await assert.rejects(verifyNativeHost(host, darwin), /Unexpected (?:legacy or build-only payload|native resource)/);
      const top = path.includes('node_modules') ? path.split('/').slice(0, -2).join('/')
        : path.includes('proxy-agent-negotiate') ? dirname(path) : path;
      await rm(join(host, top), { recursive: true });
    }
  } finally {
    await rm(host, { recursive: true, force: true });
  }
});
