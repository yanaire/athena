import assert from 'node:assert/strict';
import { execFileSync } from 'node:child_process';
import { readFile, stat } from 'node:fs/promises';
import { join } from 'node:path';
import { resolveDesktopPlatform } from './desktop-platform.mjs';
import { sha256 } from './native-desktop-payload.mjs';

const { target, platform } = resolveDesktopPlatform();
const env = process.env;
assert.equal(env.RUNNER_ENVIRONMENT, 'github-hosted', 'This check requires a disposable GitHub-hosted runner.');
const json = async path => JSON.parse(await readFile(path, 'utf8'));
const receipt = await json(join(env.ATHENA_RELEASE_EVIDENCE, 'installer.json'));
const { version } = await json(new URL('../packages/launcher/package.json', import.meta.url));
const git = (...args) => execFileSync('git', args, { encoding: 'utf8' }).trim();
assert.match(version, /^\d+\.\d+\.\d+$/);
assert.notEqual(version, '0.2.0', 'The migration test requires two distinct releases.');
assert.match(env.GITHUB_RUN_ID, /^\d+$/);
assert.match(env.GITHUB_RUN_ATTEMPT, /^\d+$/);
assert.equal(git('rev-parse', 'HEAD'), env.GITHUB_SHA);
assert.deepEqual(
  [receipt.version, receipt.target, receipt.runtimeProfile, receipt.checkout, receipt.tree, receipt.run, receipt.attempt],
  [version, target, 'native-only', env.GITHUB_SHA, git('rev-parse', 'HEAD^{tree}'), env.GITHUB_RUN_ID, env.GITHUB_RUN_ATTEMPT],
);
const mac = platform === 'darwin';
assert.equal(receipt.filename, mac ? 'Athena-aarch64-apple-darwin.dmg' : `Athena_${version}_x64-setup.exe`);
assert.equal(mac ? receipt.signing.appSignature : receipt.signing.authenticode, mac ? 'ad hoc' : 'NotSigned');
const path = join(env.ATHENA_RELEASE_EVIDENCE, receipt.filename);
assert.equal((await stat(path)).size, receipt.bytes);
assert.ok(receipt.bytes > 0);
assert.equal(await sha256(path), receipt.sha256);
console.log(`Verified v${version} installer ${receipt.sha256} from run ${receipt.run} attempt ${receipt.attempt}, checkout ${receipt.checkout}.`);
