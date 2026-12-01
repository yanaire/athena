import assert from 'node:assert/strict';
import { createHash } from 'node:crypto';
import { createReadStream } from 'node:fs';
import { lstat, readdir, readFile } from 'node:fs/promises';
import { join } from 'node:path';

export const nativeFrontend = [
  'native.html',
  'native-assets/workspace.css',
  'native-assets/workspace.js',
  'native-assets/pdf-viewer.mjs',
  'native-assets/pdfjs/LICENSE',
  'native-assets/pdfjs/NOTICE.txt',
  'native-assets/pdfjs/pdf.min.mjs',
  'native-assets/pdfjs/pdf.worker.min.mjs',
];
export const windowsStorage = 'runtime/windows-private-storage.exe';

export const nativeReleaseDirectory = (root, target) =>
  join(root, 'src-tauri', 'target', 'native-only', target, 'release');

export async function sha256(path) {
  const hash = createHash('sha256');
  for await (const bytes of createReadStream(path)) hash.update(bytes);
  return hash.digest('hex');
}

export async function payloadFiles(root, relative = '') {
  const path = join(root, relative);
  const info = await lstat(path);
  if (relative) {
    assert.doesNotMatch(relative.split('/').at(-1), /^(?:node(?:\.exe|_modules)?|athena-node(?:[.-].*)?|athena-prepare-python(?:[.-].*)?|@earendil-works|proxy-agent-negotiate|photon(?:[_-].*)?\.wasm|\.npmrc)$/i,
      `Unexpected legacy or build-only payload: ${relative}`);
    if (info.isFile()) return [relative];
  }
  assert.ok(info.isDirectory(), `Expected a regular payload file or directory: ${path}`);
  const children = (await readdir(path)).sort();
  const files = [];
  for (const name of children) {
    files.push(...await payloadFiles(root, relative ? `${relative}/${name}` : name));
  }
  // Sort the complete paths for comparisons across directory layouts.
  return files.sort();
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
