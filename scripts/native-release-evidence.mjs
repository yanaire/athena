import assert from 'node:assert/strict';
import { createHash } from 'node:crypto';
import { createReadStream } from 'node:fs';
import { lstat, readFile } from 'node:fs/promises';
import { join } from 'node:path';

const required = ['SBOM.spdx.json', 'THIRD_PARTY_NOTICES.md', 'SOURCE_OFFER.md'];
const allowed = new Set([...required, 'MPL-SOURCES.tar.gz']);

async function digest(path) {
  assert.ok((await lstat(path)).isFile(), 'The release evidence must be a regular file.');
  const hash = createHash('sha256');
  for await (const bytes of createReadStream(path)) hash.update(bytes);
  return hash.digest('hex');
}

export async function nativeReleaseEvidence(directory, build) {
  const receipt = JSON.parse(await readFile(join(directory, 'distribution-evidence.json'), 'utf8'));
  const installerHashes = Object.fromEntries(Object.entries(build.installers).map(([platform, installer]) =>
    [platform, installer.sha256]));
  assert.deepEqual(
    [receipt.sourceCommit, receipt.sourceTree, receipt.verificationRun, receipt.verificationAttempt, receipt.installerHashes],
    [build.sourceCommit, build.sourceTree, build.verificationRun, build.verificationAttempt, installerHashes],
    'Release evidence must match the selected verification run, source and both installer hashes.',
  );
  const files = Object.keys(receipt.files);
  assert.ok(required.every(name => files.includes(name)) && files.every(name => allowed.has(name)),
    'Expected a binary SBOM, third-party notices and source offer.');
  for (const name of files) {
    assert.equal(await digest(join(directory, name)), receipt.files[name], `Evidence SHA-256 mismatch for ${name}.`);
    assert.ok((await lstat(join(directory, name))).size > 0, `Empty release evidence: ${name}.`);
  }
  const sbom = JSON.parse(await readFile(join(directory, 'SBOM.spdx.json'), 'utf8'));
  assert.match(sbom.spdxVersion, /^SPDX-2\.[23]$/);
  assert.ok(Array.isArray(sbom.packages) && sbom.packages.length > 0, 'The release SBOM must list installed components.');
  return receipt.files;
}
