import assert from 'node:assert/strict';
import { execFileSync } from 'node:child_process';
import { mkdir, readFile, readdir, writeFile } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import { join, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';
import { lockedSandboxIdentity } from './analysis-provenance.mjs';
import { isolatedRuntimeEnvironment, resolveDesktopPlatform } from './desktop-platform.mjs';
import { nativeReleaseDirectory, payloadFiles, payloadInventory, sha256, verifyNativeHost,
  verifyPayloadInventory, windowsStorage } from './native-desktop-payload.mjs';

const root = fileURLToPath(new URL('..', import.meta.url));
const platform = resolveDesktopPlatform();
const { target, exe } = platform;
const macOS = platform.platform === 'darwin';
const args = process.argv.slice(2);
const nativeFlag = args.indexOf('--native-only');
if (nativeFlag !== -1) args.splice(nativeFlag, 1);
const transported = args[0] === '--installed';
const [bundlePath, ...extra] = transported ? args.slice(1) : args;
assert.ok(extra.length === 0 && !bundlePath?.startsWith('--') && (!transported || (macOS && bundlePath)),
  'Usage: node scripts/check-native-desktop-bundle.mjs [--native-only] [installed bundle | --installed <Athena.app> (macOS)]');
const release = nativeReleaseDirectory(root, target);
const builtBundle = macOS ? join(release, 'bundle/macos/Athena.app') : release;
const bundle = bundlePath ? resolve(bundlePath) : builtBundle;
const executables = macOS ? join(bundle, 'Contents/MacOS') : bundle;
const application = join(executables, `athena-desktop${exe}`);
const sandbox = join(executables, `athena-sandbox${exe}`);
const host = join(bundle, macOS ? 'Contents/Resources/host' : 'host');
const staged = join(root, 'src-tauri/desktop-generated/native-only');
const evidence = process.env.ATHENA_NATIVE_EVIDENCE_DIR;
const environment = isolatedRuntimeEnvironment(tmpdir());
const run = (command, args) => execFileSync(command, args, { encoding: 'utf8', env: environment,
  timeout: 30_000, windowsHide: true }).trim();

const files = await verifyNativeHost(host, platform);
const stagedHost = join(staged, 'host');
const expectedHost = transported ? undefined : await payloadInventory(stagedHost, await verifyNativeHost(stagedHost, platform));
let installedFiles;
if (!transported && (macOS || !bundlePath)) await verifyPayloadInventory(host, files, expectedHost);
if (macOS) {
  await verifyPayloadInventory(executables, await payloadFiles(executables), [
    { path: 'athena-desktop' }, { path: 'athena-sandbox' },
  ]);
  // Also scan the rest of the app, including Resources and any nested framework.
  installedFiles = await payloadFiles(bundle);
  if (transported) {
    await verifyPayloadInventory(bundle, installedFiles, [
      { path: 'Contents/Info.plist' },
      { path: 'Contents/MacOS/athena-desktop' },
      { path: 'Contents/MacOS/athena-sandbox' },
      { path: 'Contents/Resources/icon.icns' },
      { path: 'Contents/_CodeSignature/CodeResources' },
      ...files.map(path => ({ path: `Contents/Resources/host/${path}` })),
    ]);
  } else if (bundlePath) {
    await verifyPayloadInventory(bundle, installedFiles, await payloadInventory(builtBundle, await payloadFiles(builtBundle)));
  }
  assert.equal(run('/usr/bin/plutil', ['-extract', 'CFBundleIdentifier', 'raw', '-o', '-', join(bundle, 'Contents/Info.plist')]),
    'com.athena.desktop');
  for (const binary of [application, sandbox]) assert.equal(run('/usr/bin/lipo', ['-archs', binary]), 'arm64');
  if (!bundlePath) {
    run('/usr/bin/codesign', ['--force', '--sign', '-', '--options', 'runtime', sandbox]);
    run('/usr/bin/codesign', ['--force', '--sign', '-', '--identifier', 'com.athena.desktop', bundle]);
  }
  run('/usr/bin/codesign', ['--verify', '--deep', '--strict', bundle]);
} else {
  if (bundlePath) {
    installedFiles = await payloadFiles(bundle);
    await verifyPayloadInventory(bundle, installedFiles, [
      // Tauri patches athena-desktop.exe with NSIS bundle-type metadata during
      // packaging; its PE x64 header is verified below, its installed SHA-256
      // is recorded in installed-files.json, and smoke-installed-desktop executes it.
      { path: 'athena-desktop.exe' },
      ...await payloadInventory(release, ['athena-sandbox.exe']),
      ...expectedHost.map(entry => ({ ...entry, path: `host/${entry.path}` })),
      // NSIS generates the uninstaller. Its installed digest is recorded with the evidence.
      { path: 'uninstall.exe' },
    ]);
  } else {
    const installers = (await readdir(join(release, 'bundle/nsis'))).filter(name => name.endsWith('-setup.exe'));
    assert.equal(installers.length, 1, 'Expected exactly one native-only Windows installer.');
  }
  for (const binary of [application, sandbox, join(host, windowsStorage)]) {
    const bytes = await readFile(binary);
    assert.equal(bytes.subarray(0, 2).toString(), 'MZ');
    const offset = bytes.readUInt32LE(0x3c);
    assert.equal(bytes.readUInt32LE(offset), 0x00004550);
    assert.equal(bytes.readUInt16LE(offset + 4), 0x8664, 'Expected a Windows x64 binary.');
  }
  assert.equal(run(join(host, windowsStorage), ['--version']), 'athena-windows-private-storage/1 .NETFramework/4.8');
}

const analysis = join(host, 'analysis-runtime');
const { files: digests, helper } = JSON.parse(await readFile(join(analysis, 'provenance.json'), 'utf8'));
const expectedSandbox = await lockedSandboxIdentity();
assert.deepEqual(helper, { target, ...expectedSandbox });
assert.equal(run(sandbox, ['--version']), expectedSandbox.identity);
for (const guest of ['python.wasm', 'qjs.wasm']) assert.equal(await sha256(join(analysis, guest)), digests[guest]);
if (!macOS) assert.equal(await sha256(sandbox), digests['athena-sandbox']);
if (!bundlePath) {
  // macOS seals the installed helper after the build-input digest is recorded.
  assert.equal(await sha256(join(staged, 'bin', `athena-sandbox-${target}${exe}`)), digests['athena-sandbox']);
} else if (evidence) {
  const inventory = await payloadInventory(bundle, installedFiles);
  await mkdir(evidence, { recursive: true });
  await writeFile(join(evidence, 'installed-files.json'),
    JSON.stringify({ profile: 'native-only', target, files: inventory }, null, 2) + '\n');
}
console.log(`Verified native-only ${bundlePath ? 'installed' : 'build'} payload and WASI provenance for ${target}.`);
