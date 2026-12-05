import assert from 'node:assert/strict';
import { spawnSync } from 'node:child_process';
import { createHash } from 'node:crypto';
import { mkdir, mkdtemp, readFile, readdir, rm, stat, writeFile } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import { dirname, join } from 'node:path';
import { test } from 'node:test';
import { fileURLToPath, pathToFileURL } from 'node:url';
import { platformKey, supported } from '../packages/launcher/platform.mjs';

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
        sha256: createHash('sha256').update(payload).digest('hex'), signing,
        runtimeProfile: 'native-only', acceptance: 'Installer acceptance fixture' };
      await writeFile(join(path, 'installer.json'), JSON.stringify(receipt));
      receipts.push({ path, receipt, payload });
    }
    const stage = destination => run('scripts/stage-desktop-release.mjs', input, destination, checkout, tree, '12', '1');
    const result = stage(output);
    assert.equal(result.status, 0, result.stderr);
    const manifest = JSON.parse(await readFile(join(output, 'release/release-manifest.json'), 'utf8'));
    assert.equal(manifest.sourceCommit, checkout);
    assert.equal(manifest.sourceTree, tree);
    assert.equal(manifest.runtimeProfile, 'native-only');
    for (const [index, [platform]] of targets.entries()) {
      const installer = manifest.installers[platform];
      assert.equal(installer.sha256, receipts[index].receipt.sha256);
      assert.deepEqual(await readFile(join(output, 'release', installer.filename)), receipts[index].payload);
    }
    const release = join(output, 'release');
    const names = (await readdir(release)).sort();
    const sums = await readFile(join(release, 'SHA256SUMS.txt'), 'utf8');
    for (const name of names.filter(name => name !== 'SHA256SUMS.txt')) {
      const hash = createHash('sha256').update(await readFile(join(release, name))).digest('hex');
      assert.ok(sums.split('\n').includes(`${hash}  ${name}`));
    }
    for (const [index, [platform, target]] of targets.entries()) {
      const { receipt, sbom } = manifest.installers[platform];
      assert.deepEqual(await readFile(join(release, receipt)), await readFile(join(receipts[index].path, 'installer.json')));
      assert.equal(sbom, `athena-${version}-${target}.cdx.json`);
      assert.deepEqual(await readFile(join(release, sbom)), await readFile(new URL('docs/release/sbom/' + sbom, root)));
    }
    for (const name of ['LICENSE', 'THIRD_PARTY_NOTICES.md']) {
      assert.deepEqual(await readFile(join(release, name)), await readFile(new URL(name, root)));
    }
    assert.ok((await readFile(join(release, 'LICENSE-SUPPLEMENT.txt'), 'utf8'))
      .includes(await readFile(new URL('athena-backend-handoff/athena-codex-ui/vendor/LICENSE-LUCIDE.txt', root), 'utf8')));
    const verifyPublic = () => run('scripts/check-published-release.mjs', release, checkout, tree);
    const publicResult = verifyPublic();
    assert.equal(publicResult.status, 0, publicResult.stderr);
    await writeFile(join(release, 'LICENSE-SUPPLEMENT.txt'), 'incorrect notice');
    assert.match(verifyPublic().stderr, /Public asset mismatch: LICENSE-SUPPLEMENT.txt/);
    await rm(join(release, 'installer-mac-arm64.json'));
    assert.notEqual(verifyPublic().status, 0);
    const winget = await readFile(join(output, 'winget/manifests/y/Yanaire/Athena', version, 'Yanaire.Athena.installer.yaml'), 'utf8');
    assert.ok(winget.includes(manifest.installers['windows-x64'].sha256.toUpperCase()));
    const cask = await readFile(join(output, 'homebrew/Casks/athena.rb'), 'utf8');
    assert.ok(cask.includes(manifest.installers['mac-arm64'].sha256));
    assert.match(cask, /depends_on arch: :arm64/);
    assert.match(cask, /^  depends_on macos: :ventura$/m);
    assert.match(cask, /Athena Developer Preview requires macOS 13\.5 or later/);
    assert.match(cask, /^  app "Athena.app"$/m);
    assert.doesNotMatch(cask, /^  (zap|uninstall) /m);
    assert.deepEqual(Object.keys(manifest.installers).sort(), ['mac-arm64', 'windows-x64']);

    const { path, receipt, payload } = receipts[0];
    await writeFile(join(path, 'installer.json'), JSON.stringify({ ...receipt, attempt: '2' }));
    const mixedRun = stage(join(work, 'mixed-run'));
    assert.equal(mixedRun.status, 1);
    assert.match(mixedRun.stderr, /Wrong source or verification run/);

    for (const runtimeProfile of ['dual-engine', undefined]) {
      await writeFile(join(path, 'installer.json'), JSON.stringify({ ...receipt, runtimeProfile }));
      const wrongProfile = stage(join(work, 'wrong-profile'));
      assert.equal(wrongProfile.status, 1);
      assert.match(wrongProfile.stderr, /Expected a native-only installer receipt/);
    }

    await writeFile(join(path, 'installer.json'), JSON.stringify(receipt));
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

const selectedRelease = '1.0.0';
const activeRelease = '1.0.1';
const releaseBytes = 'verified release bytes';
const digest = bytes => createHash('sha256').update(bytes).digest('hex');
const selectedDigest = digest(releaseBytes);

async function launcherFixture(home, platform, asset, osCommands) {
  const preload = join(home, 'launcher-fixture.mjs');
  const cli = fileURLToPath(new URL('packages/launcher/athena.mjs', root));
  await writeFile(preload, `
import childProcess from 'node:child_process';
import { createHash } from 'node:crypto';
import fs, { mkdir, readFile, rename, writeFile } from 'node:fs/promises';
import { syncBuiltinESMExports } from 'node:module';
import { basename, dirname, join } from 'node:path';
import readline from 'node:readline/promises';
import { promisify } from 'node:util';
Object.defineProperty(process, 'platform', { value: '${platform}' });
Object.defineProperty(process, 'arch', { value: '${platform === 'darwin' ? 'arm64' : 'x64'}' });
Object.defineProperty(process.stdin, 'isTTY', { value: true });
Object.defineProperty(process.stdout, 'isTTY', { value: true });
readline.createInterface = () => ({ question: async () => 'y', close() {} });
const originalRename = rename;
fs.rename = async (from, to) => {
  if (process.env.ATHENA_TEST_FAIL === 'state' && basename(from) === 'installation.json') {
    throw new Error('simulated state commit failure');
  }
  return originalRename(from, to);
};
childProcess.execFile = () => {};
childProcess.execFile[promisify.custom] = async (file, args, options) => {
${osCommands}
  throw new Error('Unexpected OS command: ' + file);
};
syncBuiltinESMExports();
const asset = ${JSON.stringify(asset)};
globalThis.fetch = async url => {
  const match = /^https:\\/\\/github\\.com\\/yanaire\\/athena\\/releases\\/download\\/v(1\\.0\\.[01])\\/(.*)$/.exec(url);
  if (match?.[2] === 'release-manifest.json') return Response.json({
    schemaVersion: 1, version: match[1], tag: 'v' + match[1], sourceCommit: 'a'.repeat(40), installers: asset
  });
  if (match?.[2] === Object.values(asset)[0].filename) return new Response(process.env.ATHENA_TEST_PAYLOAD);
  throw new Error('Unexpected URL: ' + url);
};
`);
  return (args, { bytes = releaseBytes, fail = '' } = {}) => spawnSync(process.execPath,
    ['--import', pathToFileURL(preload).href, cli, ...args], {
      env: { ...process.env, HOME: home, USERPROFILE: home, LOCALAPPDATA: home, SystemRoot: home,
        PROCESSOR_ARCHITEW6432: '', ATHENA_TEST_PAYLOAD: bytes, ATHENA_TEST_FAIL: fail },
      encoding: 'utf8',
    });
}

test('the launcher checks Mac installer and bundle pins and restores a cached version on commit failure', async () => {
  const home = await mkdtemp(join(tmpdir(), 'athena-launcher-mac-test-'));
  const launcher = join(home, 'Library', 'Application Support', 'Athena Launcher');
  const state = join(launcher, 'installation.json');
  const binary = version => join(launcher, 'versions', version, 'Athena.app', 'Contents', 'MacOS', 'athena-desktop');
  const legacyState = { version: activeRelease, sha256: 'b'.repeat(64) };
  const project = join(home, 'research.athena');
  try {
    for (const version of [activeRelease, selectedRelease]) {
      await mkdir(dirname(binary(version)), { recursive: true });
      await writeFile(binary(version), version);
    }
    await writeFile(state, JSON.stringify(legacyState));
    await writeFile(project, 'preserved research');
    const asset = { 'mac-arm64': { target: 'aarch64-apple-darwin', filename: 'Athena-aarch64-apple-darwin.dmg',
      bytes: Buffer.byteLength(releaseBytes), sha256: selectedDigest } };
    const invoke = await launcherFixture(home, 'darwin', asset, `
  if (file === '/usr/bin/sw_vers') return { stdout: '14.0' };
  if (file === '/usr/bin/codesign') {
    const bin = join(args.at(-1), 'Contents', 'MacOS', 'athena-desktop');
    const cdhash = createHash('sha1').update(await readFile(bin)).digest('hex');
    return { stderr: 'CDHash=' + cdhash };
  }
  if (file === '/usr/bin/ditto') {
    const bin = join(args[1], 'Contents', 'MacOS');
    await mkdir(bin, { recursive: true });
    await writeFile(join(bin, 'athena-desktop'), 'verified fixture app');
    return {};
  }
  if (['/usr/bin/hdiutil', '/usr/bin/xattr'].includes(file)) return {};
`);
    const update = ['update', '--version', selectedRelease];
    const failed = invoke(update, { bytes: 'x' + releaseBytes.slice(1) });
    assert.equal(failed.status, 1, failed.stderr);
    assert.match(failed.stderr, /Installer size or SHA-256 does not match/);
    assert.deepEqual(JSON.parse(await readFile(state, 'utf8')), legacyState);

    const failedCommit = invoke(update, { fail: 'state' });
    assert.equal(failedCommit.status, 1, failedCommit.stderr);
    assert.match(failedCommit.stderr, /simulated state commit failure/);
    assert.deepEqual(JSON.parse(await readFile(state, 'utf8')), legacyState);
    assert.equal(await readFile(binary(activeRelease), 'utf8'), activeRelease);
    assert.equal(await readFile(binary(selectedRelease), 'utf8'), selectedRelease);

    const updated = invoke(update);
    assert.equal(updated.status, 0, updated.stderr);
    const installed = JSON.parse(await readFile(state, 'utf8'));
    assert.equal(installed.version, selectedRelease);
    assert.equal(installed.sha256, selectedDigest);
    assert.deepEqual(installed.knownVersions, { [activeRelease]: legacyState.sha256, [selectedRelease]: selectedDigest });
    assert.equal(await readFile(binary(selectedRelease), 'utf8'), 'verified fixture app');

    const changedManifest = invoke(['update', '--version', activeRelease]);
    assert.equal(changedManifest.status, 1, changedManifest.stderr);
    assert.match(changedManifest.stderr, /different SHA-256 for a previously installed version/);
    assert.deepEqual(JSON.parse(await readFile(state, 'utf8')), installed);

    await writeFile(binary(selectedRelease), 'replacement carrying another fixture signature');
    const replacement = invoke([]);
    assert.equal(replacement.status, 1, replacement.stderr);
    assert.match(replacement.stderr, /launcher record needs attention/);

    await mkdir(join(launcher, 'operation.lock'));
    const concurrent = invoke([]);
    assert.equal(concurrent.status, 1, concurrent.stderr);
    assert.match(concurrent.stderr, /Another launcher operation may be active/);
    await rm(join(launcher, 'operation.lock'), { recursive: true });

    const removed = invoke(['uninstall']);
    assert.equal(removed.status, 0, removed.stderr);
    await assert.rejects(readFile(state), { code: 'ENOENT' });
    await assert.rejects(readFile(binary(selectedRelease)), { code: 'ENOENT' });
    assert.equal(await readFile(project, 'utf8'), 'preserved research');
  } finally {
    await rm(home, { recursive: true, force: true });
  }
});

test('the Windows launcher restores a failed update or blocks operations when repair is needed', async () => {
  const home = await mkdtemp(join(tmpdir(), 'athena-launcher-windows-test-'));
  const launcher = join(home, 'Yanaire', 'Athena Launcher');
  const application = join(launcher, 'app');
  const binary = join(application, 'athena-desktop.exe');
  const component = join(application, 'runtime.dll');
  const state = join(launcher, 'installation.json');
  const registry = join(home, 'registry-fixture.json');
  const filename = 'Athena-windows-x64-setup.exe';
  const previousInstaller = join(launcher, 'versions', activeRelease, filename);
  const priorBytes = 'previous verified release bytes';
  const legacyState = { version: activeRelease, sha256: digest(priorBytes) };
  const legacyRegistration = [{ hive: 'CurrentUser', path: application, version: activeRelease }];
  try {
    await mkdir(application, { recursive: true });
    await mkdir(dirname(previousInstaller), { recursive: true });
    await writeFile(previousInstaller, priorBytes);
    await writeFile(state, JSON.stringify(legacyState));
    await writeFile(registry, JSON.stringify(legacyRegistration));
    await writeFile(binary, activeRelease);
    const asset = { 'windows-x64': { target: 'x86_64-pc-windows-msvc', filename,
      bytes: Buffer.byteLength(releaseBytes), sha256: selectedDigest } };
    const invoke = await launcherFixture(home, 'win32', asset, `
  if (file.endsWith('reg.exe')) return { stdout: 'REG_DWORD 0x80ea8' };
  if (file.endsWith('powershell.exe') && args.at(-1).includes('ConvertTo-Json')) {
    return { stdout: await readFile(${JSON.stringify(registry)}, 'utf8') };
  }
  if (file.endsWith('powershell.exe') && options.env?.ATHENA_LAUNCHER_PROGRAM) {
    const fail = process.env.ATHENA_TEST_FAIL;
    if (basename(options.env.ATHENA_LAUNCHER_PROGRAM) === 'uninstall.exe') {
      await fs.unlink(${JSON.stringify(component)});
      if (fail === 'uninstall-timeout') throw Object.assign(new Error('simulated PowerShell timeout'), { killed: true });
      throw new Error('simulated uninstaller failed after removing runtime files');
    }
    const selected = basename(dirname(options.env.ATHENA_LAUNCHER_PROGRAM));
    if (fail === 'rollback-failure' && selected === '${activeRelease}') {
      throw new Error('simulated rollback failed before restoring files');
    }
    await writeFile(${JSON.stringify(binary)}, selected);
    if ((fail === 'installer-timeout' && selected === '${selectedRelease}')
      || (fail === 'rollback-timeout' && selected === '${activeRelease}')) {
      throw Object.assign(new Error('simulated PowerShell timeout'), { killed: true });
    }
    if (['installer', 'rollback-timeout', 'rollback-failure'].includes(fail) && selected === '${selectedRelease}') {
      throw new Error('simulated installer failed after replacing files');
    }
    await writeFile(${JSON.stringify(registry)}, JSON.stringify([
      { hive: 'CurrentUser', path: ${JSON.stringify(application)}, version: selected }
    ]));
    return {};
  }
`);
    const update = ['update', '--version', selectedRelease];
    for (const failure of ['installer', 'state']) {
      const result = invoke(update, { fail: failure });
      assert.equal(result.status, 1, result.stderr);
      assert.match(result.stderr, /Athena 1\.0\.1 was restored/);
      assert.deepEqual(JSON.parse(await readFile(state, 'utf8')), legacyState);
      assert.deepEqual(JSON.parse(await readFile(registry, 'utf8')), legacyRegistration);
      assert.equal(await readFile(binary, 'utf8'), activeRelease);
    }

    const lock = join(launcher, 'operation.lock');
    const assertRecoveryRequired = async result => {
      assert.match(result.stderr, /Leave the operation lock in place/);
      assert.match(result.stderr, /repair Athena using a trusted installer before clearing the lock/);
      assert.doesNotMatch(result.stdout + result.stderr, /was restored|Desktop removed/);
      assert.ok(result.stderr.includes(lock));
      assert.equal((await stat(lock)).isDirectory(), true);

      const diagnosis = invoke(['doctor']);
      assert.equal(diagnosis.status, 1, diagnosis.stderr);
      assert.match(diagnosis.stderr, /Desktop health is unverified/);
      assert.doesNotMatch(diagnosis.stdout, /Managed desktop/);
      for (const command of [[], update, ['uninstall']]) {
        const blocked = invoke(command);
        assert.equal(blocked.status, 1, blocked.stderr);
        assert.match(blocked.stderr, /Another launcher operation may be active or require recovery/);
      }
    };

    for (const failure of ['installer-timeout', 'rollback-timeout', 'rollback-failure']) {
      const result = invoke(update, { fail: failure });
      assert.equal(result.status, 1, result.stderr);
      if (failure === 'rollback-failure') {
        assert.match(result.stderr, /Rollback also failed/);
        assert.equal(await readFile(binary, 'utf8'), selectedRelease);
        assert.deepEqual(JSON.parse(await readFile(state, 'utf8')), legacyState);
        assert.deepEqual(JSON.parse(await readFile(registry, 'utf8')), legacyRegistration);
      } else {
        assert.match(result.stderr, /Windows installer or uninstaller may still be running/);
      }
      await assertRecoveryRequired(result);

      // Simulate the operator repairing the fixture before clearing the lock.
      await writeFile(binary, activeRelease);
      await rm(lock, { recursive: true });
    }

    const updated = invoke(update);
    assert.equal(updated.status, 0, updated.stderr);
    assert.equal(JSON.parse(await readFile(state, 'utf8')).version, selectedRelease);
    assert.equal(JSON.parse(await readFile(registry, 'utf8'))[0].version, selectedRelease);
    assert.equal(await readFile(binary, 'utf8'), selectedRelease);

    const installedState = await readFile(state, 'utf8');
    const installedRegistration = await readFile(registry, 'utf8');
    for (const failure of ['uninstall', 'uninstall-timeout']) {
      await writeFile(component, 'runtime component');
      const removed = invoke(['uninstall'], { fail: failure });
      assert.equal(removed.status, 1, removed.stderr);
      assert.match(removed.stderr, failure === 'uninstall' ? /Windows uninstall failed/ : /uninstaller may still be running/);
      await assert.rejects(readFile(component), { code: 'ENOENT' });
      assert.equal(await readFile(binary, 'utf8'), selectedRelease);
      assert.equal(await readFile(state, 'utf8'), installedState);
      assert.equal(await readFile(registry, 'utf8'), installedRegistration);
      await assertRecoveryRequired(removed);

      await writeFile(component, 'runtime component');
      await rm(lock, { recursive: true });
    }
  } finally {
    await rm(home, { recursive: true, force: true });
  }
});
