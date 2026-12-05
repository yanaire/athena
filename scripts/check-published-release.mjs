// Recreate the expected public asset set from the checked-out source and downloaded
// acceptance receipts. Extra, missing or modified files must block npm publication.
import assert from 'node:assert/strict';
import { execFileSync } from 'node:child_process';
import { link, mkdir, mkdtemp, readFile, readdir, rm } from 'node:fs/promises';
import { join } from 'node:path';
import { fileURLToPath } from 'node:url';
import { supported } from '../packages/launcher/platform.mjs';
import { sha256 } from './native-desktop-payload.mjs';

const [directory, checkout, tree] = process.argv.slice(2);
assert.ok(directory && /^[a-f0-9]{40}$/.test(checkout) && /^[a-f0-9]{40}$/.test(tree),
  'Usage: node scripts/check-published-release.mjs DOWNLOADED_ASSETS COMMIT TREE');
const { version } = JSON.parse(await readFile(new URL('../src-tauri/tauri.conf.json', import.meta.url), 'utf8'));
const manifest = JSON.parse(await readFile(join(directory, 'release-manifest.json'), 'utf8'));
assert.deepEqual([manifest.version, manifest.sourceCommit, manifest.sourceTree], [version, checkout, tree]);
const { verificationRun, verificationAttempt } = manifest;
for (const value of [verificationRun, verificationAttempt]) assert.ok(Number.isSafeInteger(value) && value > 0);

const work = await mkdtemp(directory + '-verify-');
try {
  for (const { key, filename } of Object.values(supported)) {
    const input = join(work, `athena-${version}-${key}-${checkout}`);
    await mkdir(input);
    const originalName = key === 'windows-x64' ? `Athena_${version}_x64-setup.exe` : filename;
    await link(join(directory, filename), join(input, originalName));
    await link(join(directory, `installer-${key}.json`), join(input, 'installer.json'));
  }
  const expected = join(work, 'expected');
  execFileSync(process.execPath, [fileURLToPath(new URL('stage-desktop-release.mjs', import.meta.url)),
    work, expected, checkout, tree, String(verificationRun), String(verificationAttempt)], { stdio: 'inherit' });
  const release = join(expected, 'release');
  const names = (await readdir(release)).sort();
  assert.deepEqual((await readdir(directory)).sort(), names, 'The public release must contain the complete staged asset set.');
  for (const name of names) {
    assert.equal(await sha256(join(directory, name)), await sha256(join(release, name)), `Public asset mismatch: ${name}`);
  }
} finally {
  await rm(work, { recursive: true, force: true });
}
