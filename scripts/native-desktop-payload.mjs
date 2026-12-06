import assert from 'node:assert/strict';
import { createHash } from 'node:crypto';
import { createReadStream } from 'node:fs';
import { lstat, readdir, readFile } from 'node:fs/promises';
import { join } from 'node:path';

export const nativeFrontend = [
  'native.html',
  'browser.html',
  'native-assets/browser-controls.js',
  'native-assets/browser-controls.css',
  'native-assets/workspace.css',
  'native-assets/workspace.js',
  'native-assets/plugin-surface-guest.js',
  'native-assets/pdf-viewer.mjs',
  'native-assets/pdfjs/LICENSE',
  'native-assets/pdfjs/NOTICE.txt',
  'native-assets/pdfjs/pdf.min.mjs',
  'native-assets/pdfjs/pdf.worker.min.mjs',
];
export const windowsStorage = 'runtime/windows-private-storage.exe';

export const nativeReleaseDirectory = (root, target) =>
  join(root, 'src-tauri', 'target', target, 'release');

export async function sha256(path) {
  const hash = createHash('sha256');
  for await (const bytes of createReadStream(path)) hash.update(bytes);
  return hash.digest('hex');
}

const comparePaths = (a, b) => (a < b ? -1 : a > b ? 1 : 0);
const legacyComponent = /^(?:node(?:\.exe|_modules|-v\d.*)?|athena-node(?:[.-].*)?|athena-prepare-python(?:[.-].*)?|@earendil-works|@mariozechner|pi(?:-.*)?|@silvia-odwyer|photon.*|proxy-agent-negotiate(?:[.-].*)?|\.npmrc)$/i;

function normalizePath(path) {
  const normalized = path.replaceAll('\\', '/');
  const components = normalized.split('/');
  assert.ok(components.every(name => name && name !== '.' && name !== '..' && !/[:\0]/.test(name)),
    `Invalid native payload path: ${path}`);
  assert.ok(!components.some(name => legacyComponent.test(name)) && !/(?:^|\/)runtime\/server\.ts$/i.test(normalized),
    `Unexpected legacy or build-only payload: ${path}`);
  return normalized;
}

async function readPayloadFiles(root, relative = '') {
  const path = join(root, relative);
  const info = await lstat(path);
  if (relative) {
    assert.equal(normalizePath(relative), relative, `Unexpected literal backslash in payload path: ${relative}`);
    if (info.isFile()) return [relative];
  }
  assert.ok(info.isDirectory(), `Expected a regular payload file or directory: ${path}`);
  const files = [];
  for (const name of await readdir(path)) {
    files.push(...await readPayloadFiles(root, relative ? `${relative}/${name}` : name));
  }
  return files;
}

export async function payloadFiles(root) {
  return (await readPayloadFiles(root)).sort(comparePaths);
}

export async function payloadInventory(root, files) {
  const inventory = [];
  for (const path of files) inventory.push({ path, sha256: await sha256(join(root, path)) });
  return inventory;
}

export async function verifyPayloadInventory(root, files, allowlist) {
  const actual = files.map(normalizePath).sort(comparePaths);
  const expected = new Map();
  for (const entry of allowlist) {
    const path = normalizePath(entry.path);
    assert.ok(!expected.has(path), `Duplicate native allowlist path: ${path}`);
    expected.set(path, entry.sha256);
  }
  const seen = new Set();
  for (const path of actual) {
    assert.ok(!seen.has(path), `Duplicate native payload path: ${path}`);
    seen.add(path);
  }
  for (const path of expected.keys()) assert.ok(seen.has(path), `Missing native payload file: ${path}`);
  for (const path of actual) assert.ok(expected.has(path), `Unexpected native payload file: ${path}`);
  for (const [path, digest] of expected) {
    if (digest !== undefined) {
      assert.equal(await sha256(join(root, path)), digest, `Native payload SHA-256 mismatch: ${path}`);
    }
  }
}

export async function verifyNativeHost(host, { platform, target }) {
  const windows = platform === 'win32';
  const files = await payloadFiles(host);
  const wasiNotices = (await readdir(new URL('../docs/m42/notices/wasi/', import.meta.url)))
    .filter(name => name !== 'README.md').map(name => `licenses/wasi/${name}`);
  const exact = [
    'provenance.json', 'licenses/Athena-LICENSE', ...wasiNotices,
    'analysis-runtime/python.wasm', 'analysis-runtime/qjs.wasm',
    'analysis-runtime/quickjs-LICENSE.txt', 'analysis-runtime/provenance.json',
    'analysis-runtime/python/LICENSE',
    ...(windows ? [windowsStorage, windowsStorage + '.config'] : []),
  ];
  for (const path of exact) assert.ok(files.includes(path), `Missing native resource: ${path}`);
  assert.ok(files.includes('analysis-runtime/python/lib/python3.15/os.py'), 'Missing bundled Python standard library.');
  for (const path of files) {
    if (!path.startsWith('analysis-runtime/python/lib/python3.15/')) {
      assert.ok(exact.includes(path), `Unexpected native resource: ${path}`);
    }
  }
  const provenance = JSON.parse(await readFile(join(host, 'provenance.json'), 'utf8'));
  assert.equal(provenance.profile, 'native-only');
  assert.equal(provenance.target, target);
  if (windows) {
    assert.equal(provenance.windowsStorage.framework, '4.8');
    assert.equal(provenance.windowsStorage.target, target);
    assert.equal(await sha256(join(host, windowsStorage)), provenance.windowsStorage.executableSha256);
    assert.equal(await sha256(join(host, windowsStorage + '.config')), provenance.windowsStorage.configurationSha256);
  } else {
    assert.equal(provenance.windowsStorage, undefined);
  }
  return files;
}
