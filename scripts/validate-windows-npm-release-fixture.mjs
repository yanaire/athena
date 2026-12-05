// Supply only the unpublished candidate bytes and automate the launcher's own confirmation.
// Windows processes, registry, Mark of the Web and system trust checks stay on the native path.
import assert from 'node:assert/strict';
import { createReadStream } from 'node:fs';
import { readFile } from 'node:fs/promises';
import { syncBuiltinESMExports } from 'node:module';
import { join } from 'node:path';
import readline from 'node:readline/promises';
import { Readable } from 'node:stream';

const candidate = process.env.ATHENA_VALIDATION_CANDIDATE;
const receipt = JSON.parse(await readFile(join(candidate, 'installer.json'), 'utf8'));
const filename = 'Athena-windows-x64-setup.exe';
const base = 'https://github.com/yanaire/athena/releases/download/';
const realFetch = globalThis.fetch;
globalThis.fetch = async (url, options) => {
  if (url === base + 'v0.3.0/' + filename) {
    return new Response(Readable.toWeb(createReadStream(join(candidate, receipt.filename))));
  }
  if (url === base + 'v0.3.0/release-manifest.json') {
    return Response.json({
      schemaVersion: 1, version: receipt.version, tag: 'v' + receipt.version, sourceCommit: receipt.checkout,
      installers: { 'windows-x64': { ...receipt, filename } },
    });
  }
  assert.ok([base + 'v0.2.0/release-manifest.json', base + 'v0.2.0/' + filename].includes(url));
  const response = await realFetch(url, options);
  if (url.endsWith('/release-manifest.json') && response.ok) {
    const manifest = await response.clone().json();
    assert.equal(manifest.sourceCommit, '5990bb689b7f5908a35d8f29a6e250d34e60619f');
    assert.equal(manifest.installers['windows-x64'].sha256, '3db2c2441b3a2c5e4fa159b153a325b263c57a03cb078b45d100b9784fa90fe0');
  }
  return response;
};
Object.defineProperty(process.stdin, 'isTTY', { value: true });
Object.defineProperty(process.stdout, 'isTTY', { value: true });
readline.createInterface = () => ({
  question: async message => { console.log(message + 'yes (disposable CI)'); return 'yes'; },
  close() {},
});
syncBuiltinESMExports();
