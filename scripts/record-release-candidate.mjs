// Called after the installer smoke tests have returned successfully.
import assert from 'node:assert/strict';
import { execFileSync, spawnSync } from 'node:child_process';
import { createHash } from 'node:crypto';
import { createReadStream } from 'node:fs';
import { mkdir, readFile, readdir, stat, writeFile } from 'node:fs/promises';
import { join } from 'node:path';
import { resolveDesktopPlatform } from './desktop-platform.mjs';

const platform = resolveDesktopPlatform();
const directory = process.env.ATHENA_RELEASE_EVIDENCE;
assert.ok(directory, 'ATHENA_RELEASE_EVIDENCE is required.');
const mac = platform.platform === 'darwin';
const version = JSON.parse(await readFile('src-tauri/tauri.conf.json', 'utf8')).version;
assert.match(version, /^\d+\.\d+\.\d+$/);
const bundles = join('src-tauri', 'target', platform.target, 'release', 'bundle');
const source = join(bundles, mac ? 'dmg' : 'nsis');
const names = (await readdir(source)).filter(name => mac
  ? name === 'Athena-' + platform.target + '.dmg'
  : name.endsWith('-setup.exe'));
assert.equal(names.length, 1, 'Expected exactly one verified installer.');
await mkdir(directory, { recursive: true });
const dest = join(source, names[0]);
const hash = createHash('sha256');
for await (const block of createReadStream(dest)) hash.update(block);
const git = (...args) => execFileSync('git', args, { encoding: 'utf8' }).trim();
let signing;
if (mac) {
  const app = join(bundles, 'macos', 'Athena.app');
  const info = spawnSync('/usr/bin/codesign', ['-dvv', app], { encoding: 'utf8' });
  assert.equal(info.status, 0, 'Could not inspect the verified app signature.');
  const stapled = spawnSync('/usr/bin/xcrun', ['stapler', 'validate', dest], { timeout: 30_000 }).status === 0;
  const appSignature = /Signature=adhoc/.test(info.stderr) ? 'ad hoc'
    : /^Authority=Developer ID Application:/m.test(info.stderr) ? 'Developer ID' : 'other';
  signing = { appSignature,
    notarization: stapled ? 'stapled ticket verified on DMG' : 'no verified stapled ticket on DMG' };
} else {
  const status = execFileSync('pwsh', ['-NoProfile', '-NonInteractive', '-Command',
    '(Get-AuthenticodeSignature -LiteralPath $env:ATHENA_INSTALLER_TO_INSPECT).Status.ToString()'],
    { encoding: 'utf8', env: { ...process.env, ATHENA_INSTALLER_TO_INSPECT: dest } }).trim();
  signing = { authenticode: status };
}
const event = process.env.GITHUB_EVENT_PATH
  ? JSON.parse(await readFile(process.env.GITHUB_EVENT_PATH, 'utf8')) : {};
const auditBytes = await readFile(join(directory, 'installed-node-audit.json'));
const audit = JSON.parse(auditBytes);
assert.equal(audit.target, platform.target, 'Installed license audit must match the installer target.');
assert.equal(audit.status, 'BLOCKED_EXTERNAL', 'The legacy review cannot approve desktop redistribution.');
const receipt = {
  version, target: platform.target, checkout: git('rev-parse', 'HEAD'), tree: git('rev-parse', 'HEAD^{tree}'),
  pullRequestHead: event.pull_request?.head?.sha ?? null, pullRequestBase: event.pull_request?.base?.sha ?? null,
  run: process.env.GITHUB_RUN_ID ?? null, attempt: process.env.GITHUB_RUN_ATTEMPT ?? null,
  filename: names[0], bytes: (await stat(dest)).size, sha256: hash.digest('hex'), signing,
  distributionAudit: { status: audit.status, sha256: createHash('sha256').update(auditBytes).digest('hex') },
  acceptance: 'Installed app and native WebView restarts with an isolated loopback catalog'
};
await writeFile(join(directory, 'installer.json'), JSON.stringify(receipt, null, 2) + '\n');
console.log(JSON.stringify(receipt));
