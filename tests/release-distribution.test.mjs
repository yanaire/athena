import assert from 'node:assert/strict';
import { spawnSync } from 'node:child_process';
import { createHash } from 'node:crypto';
import { mkdir, mkdtemp, readFile, rm, writeFile } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { test } from 'node:test';
import { fileURLToPath } from 'node:url';
import { platformKey, supported } from '../packages/launcher/platform.mjs';
import { releaseInstaller } from '../packages/launcher/release-manifest.mjs';

const root = new URL('../', import.meta.url);
const run = (relative, ...args) => spawnSync(process.execPath, [fileURLToPath(new URL(relative, root)), ...args],
  { encoding: 'utf8' });
const { version } = JSON.parse(await readFile(new URL('src-tauri/tauri.conf.json', root), 'utf8'));
const targets = [
  ['mac-arm64', 'aarch64-apple-darwin', 'Athena-aarch64-apple-darwin.dmg'],
  ['windows-x64', 'x86_64-pc-windows-msvc', `Athena_${version}_x64-setup.exe`],
];

test('product manifests, lockfiles and About shell share the release version', async () => {
  const text = async path => (await readFile(new URL(path, root), 'utf8')).replaceAll('\r\n', '\n');
  const json = async path => JSON.parse(await text(path));
  assert.equal((await json('package.json')).version, version);
  const lock = await json('package-lock.json');
  assert.equal(lock.version, version);
  assert.equal(lock.packages[''].version, version);
  assert.equal((await json('packages/launcher/package.json')).version, version);
  assert.ok((await text('src-tauri/Cargo.toml')).includes('name = "athena-desktop"\nversion = "' + version + '"'));
  assert.ok((await text('src-tauri/Cargo.lock')).includes('name = "athena-desktop"\nversion = "' + version + '"'));
  for (const path of ['src-tauri/frontend/native.html', 'athena-backend-handoff/athena-codex-ui/athena-preview.html']) {
    assert.ok((await text(path)).includes('data-athena-version="' + version + '"'));
  }
});

test('Rosetta selects the Apple Silicon installer and Intel Mac has no desktop target', () => {
  const hardware = { platform: 'darwin', arch: 'x64' };
  assert.equal(supported[platformKey({ ...hardware, hasArm64: () => true })].key, 'mac-arm64');
  assert.equal(supported[platformKey({ ...hardware, hasArm64: () => false })], undefined);
  assert.equal(supported[platformKey({ platform: 'win32', arch: 'x64', windowsNativeArch: 'ARM64' })], undefined);
});

test('release staging binds all installers to one accepted checkout and verifies their exact bytes', async () => {
  const work = await mkdtemp(join(tmpdir(), 'athena-release-test-'));
  const checkout = 'a'.repeat(40);
  const tree = 'b'.repeat(40);
  const input = join(work, 'input');
  const output = join(work, 'output');
  try {
    const receipts = [];
    for (const [platform, target, filename] of targets) {
      const path = join(input, `athena-${version}-${platform}-${checkout}`);
      const payload = Buffer.from('Installer fixture for ' + target);
      await mkdir(path, { recursive: true });
      await writeFile(join(path, filename), payload);
      const signing = platform === 'windows-x64' ? { authenticode: 'NotSigned' }
        : { appSignature: 'ad hoc', notarization: 'no verified stapled ticket on DMG' };
      const receipt = { version, target, filename, checkout, tree, run: '12', attempt: '1',
        pullRequestHead: null, pullRequestBase: null, bytes: payload.length,
        sha256: createHash('sha256').update(payload).digest('hex'), signing, acceptance: 'Installer acceptance fixture' };
      await writeFile(join(path, 'installer.json'), JSON.stringify(receipt));
      receipts.push({ path, receipt, payload });
    }
    const stage = destination => run('scripts/stage-desktop-release.mjs', input, destination, checkout, tree, '12', '1');
    const result = stage(output);
    assert.equal(result.status, 0, result.stderr);
    const manifest = JSON.parse(await readFile(join(output, 'release/release-manifest.json'), 'utf8'));
    assert.equal(manifest.sourceCommit, checkout);
    assert.equal(manifest.sourceTree, tree);
    assert.equal(manifest.runtimeProfile, 'dual-engine');
    for (const [index, [platform]] of targets.entries()) {
      const installer = manifest.installers[platform];
      assert.equal(installer.sha256, receipts[index].receipt.sha256);
      assert.deepEqual(await readFile(join(output, 'release', installer.filename)), receipts[index].payload);
    }
    const winget = await readFile(join(output, 'winget/manifests/y/Yanaire/Athena', version, 'Yanaire.Athena.installer.yaml'), 'utf8');
    assert.ok(winget.includes(manifest.installers['windows-x64'].sha256.toUpperCase()));
    const cask = await readFile(join(output, 'homebrew/Casks/athena.rb'), 'utf8');
    assert.ok(cask.includes(manifest.installers['mac-arm64'].sha256));
    assert.match(cask, /depends_on arch: :arm64/);
    assert.deepEqual(Object.keys(manifest.installers).sort(), ['mac-arm64', 'windows-x64']);

    const { path, receipt, payload } = receipts[0];
    await writeFile(join(path, 'installer.json'), JSON.stringify({ ...receipt, attempt: '2' }));
    const mixedRun = stage(join(work, 'mixed-run'));
    assert.equal(mixedRun.status, 1);
    assert.match(mixedRun.stderr, /Wrong source or verification run/);

    await writeFile(join(path, 'installer.json'), JSON.stringify({ ...receipt, runtimeProfile: 'native-only' }));
    const mixedProfile = stage(join(work, 'mixed-profile'));
    assert.equal(mixedProfile.status, 1);
    assert.match(mixedProfile.stderr, /same runtime profile/);

    for (const { path, receipt } of receipts) {
      await writeFile(join(path, 'installer.json'), JSON.stringify({ ...receipt, runtimeProfile: 'native-only' }));
    }
    assert.equal(stage(join(work, 'missing-distribution-evidence')).status, 1);
    const evidencePath = join(input, 'athena-release-compliance-' + checkout);
    await mkdir(evidencePath);
    const evidenceFiles = {
      'SBOM.spdx.json': JSON.stringify({ spdxVersion: 'SPDX-2.3', packages: [{ name: 'fixture' }] }),
      'THIRD_PARTY_NOTICES.md': 'Notice fixture\n',
      'SOURCE_OFFER.md': 'Source fixture\n',
    };
    const files = {};
    for (const [name, contents] of Object.entries(evidenceFiles)) {
      await writeFile(join(evidencePath, name), contents);
      files[name] = createHash('sha256').update(contents).digest('hex');
    }
    const installerHashes = Object.fromEntries(targets.map(([platform], index) => [platform, receipts[index].receipt.sha256]));
    const evidence = { sourceCommit: checkout, sourceTree: tree, verificationRun: 12, verificationAttempt: 1, installerHashes, files };
    const evidenceReceipt = join(evidencePath, 'distribution-evidence.json');
    await writeFile(evidenceReceipt, JSON.stringify({ ...evidence, verificationAttempt: 2 }));
    const staleEvidence = stage(join(work, 'stale-distribution-evidence'));
    assert.equal(staleEvidence.status, 1);
    assert.match(staleEvidence.stderr, /evidence must match/);
    await writeFile(evidenceReceipt, JSON.stringify(evidence));
    const nativeOutput = join(work, 'native-release');
    const nativeResult = stage(nativeOutput);
    assert.equal(nativeResult.status, 0, nativeResult.stderr);
    const nativeManifest = JSON.parse(await readFile(join(nativeOutput, 'release/release-manifest.json'), 'utf8'));
    assert.deepEqual(nativeManifest.distributionEvidence, files);
    const platform = supported['darwin-arm64'];
    assert.equal(releaseInstaller(nativeManifest, version, platform).sha256, installerHashes['mac-arm64']);
    assert.throws(() => releaseInstaller(manifest, version, platform), /cannot verify a native-only installer/);
    assert.throws(() => releaseInstaller({ ...nativeManifest, distributionEvidence: {} }, version, platform),
      /cannot verify a native-only installer/);
    const sums = await readFile(join(nativeOutput, 'release/SHA256SUMS.txt'), 'utf8');
    for (const [name, digest] of Object.entries(files)) assert.ok(sums.includes(digest + '  ' + name));
    await writeFile(join(evidencePath, 'SOURCE_OFFER.md'), 'Changed source fixture\n');
    const changedNotice = stage(join(work, 'altered-distribution-evidence'));
    assert.equal(changedNotice.status, 1);
    assert.match(changedNotice.stderr, /Evidence SHA-256 mismatch/);

    for (const { path, receipt } of receipts) await writeFile(join(path, 'installer.json'), JSON.stringify(receipt));
    const tampered = Buffer.from(payload);
    tampered[0] ^= 0xff;
    await writeFile(join(path, receipt.filename), tampered);
    const changedBytes = stage(join(work, 'changed-bytes'));
    assert.equal(changedBytes.status, 1);
    assert.match(changedBytes.stderr, /SHA-256 mismatch/);
  } finally {
    await rm(work, { recursive: true, force: true });
  }
});

test('the launcher exposes its version and reports Linux as a browser development platform', () => {
  const cli = 'packages/launcher/athena.mjs';
  const result = run(cli, '--version');
  assert.equal(result.status, 0, result.stderr);
  assert.equal(result.stdout.trim(), version);
  if (process.platform === 'linux') {
    const doctor = run(cli, 'doctor');
    assert.equal(doctor.status, 1);
    assert.match(doctor.stderr, /Linux supports the source browser host/);
  }
});
