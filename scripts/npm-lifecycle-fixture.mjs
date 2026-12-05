// The candidate has no public URL yet. Supply only this checkout's installer to
// the npm-installed CLI. The previous distribution is fetched from GitHub.
import assert from 'node:assert/strict';
import { createReadStream } from 'node:fs';
import { readFile } from 'node:fs/promises';
import { syncBuiltinESMExports } from 'node:module';
import { join } from 'node:path';
import readline from 'node:readline/promises';
import { Readable } from 'node:stream';
import { platformKey, releaseBase, supported } from '../packages/launcher/platform.mjs';

assert.equal(process.env.RUNNER_ENVIRONMENT, 'github-hosted');
const dir = process.env.ATHENA_RELEASE_EVIDENCE;
const receipt = JSON.parse(await readFile(join(dir, 'installer.json'), 'utf8'));
const { key, filename, target } = supported[platformKey()];
assert.equal(receipt.target, target);
const candidate = `${releaseBase}/v${receipt.version}/`;
const previous = releaseBase + '/v0.2.0/';
const previousSha = key === 'mac-arm64'
  ? '86349c673015e1c224c2481c5d33e86d3b7182d0212befa7cb0ad864957d95ec'
  : '3db2c2441b3a2c5e4fa159b153a325b263c57a03cb078b45d100b9784fa90fe0';
const realFetch = globalThis.fetch;
globalThis.fetch = async (url, options) => {
  if (url === candidate + filename) {
    return new Response(Readable.toWeb(createReadStream(join(dir, receipt.filename))));
  }
  if (url === candidate + 'release-manifest.json') {
    return Response.json({
      schemaVersion: 1, version: receipt.version, tag: 'v' + receipt.version, sourceCommit: receipt.checkout,
      installers: { [key]: { ...receipt, filename } },
    });
  }
  assert.ok([previous + filename, previous + 'release-manifest.json'].includes(url), 'Unexpected release URL.');
  const response = await realFetch(url, options);
  if (url === previous + 'release-manifest.json' && response.ok) {
    const manifest = await response.clone().json();
    assert.equal(manifest.sourceCommit, '5990bb689b7f5908a35d8f29a6e250d34e60619f');
    assert.equal(manifest.installers[key].sha256, previousSha);
  }
  return response;
};
// Supply the launcher's terminal answer on this disposable runner only.
// The native installer, signature checks, quarantine and launch stay intact.
Object.defineProperty(process.stdin, 'isTTY', { value: true });
Object.defineProperty(process.stdout, 'isTTY', { value: true });
readline.createInterface = () => ({
  question: async message => { console.log(message + ' yes (disposable CI)'); return 'yes'; },
  close() {},
});
syncBuiltinESMExports();
