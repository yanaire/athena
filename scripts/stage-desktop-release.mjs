// Assemble GitHub Release assets and package-manager metadata from the
// installed-app acceptance receipts emitted by verify.yml.
import assert from 'node:assert/strict';
import { createHash } from 'node:crypto';
import { createReadStream } from 'node:fs';
import { copyFile, mkdir, readFile, readdir, stat, writeFile } from 'node:fs/promises';
import { basename, join, resolve } from 'node:path';
import { nativeReleaseEvidence } from './native-release-evidence.mjs';

const [input, output, checkout, tree, run, attempt] = process.argv.slice(2);
assert.ok(input && output && /^[a-f0-9]{40}$/.test(checkout) && /^[a-f0-9]{40}$/.test(tree)
  && /^\d+$/.test(run) && /^\d+$/.test(attempt) && process.argv.length === 8,
'Usage: node scripts/stage-desktop-release.mjs INPUT OUTPUT COMMIT TREE RUN ATTEMPT');
const version = JSON.parse(await readFile(new URL('../src-tauri/tauri.conf.json', import.meta.url), 'utf8')).version;
assert.match(version, /^\d+\.\d+\.\d+$/, 'Desktop, cask, and WinGet must use the same numeric version.');
const launcher = JSON.parse(await readFile(new URL('../packages/launcher/package.json', import.meta.url), 'utf8'));
assert.equal(launcher.version, version, 'Launcher and desktop versions must match.');
const targets = {
  'mac-arm64': { triple: 'aarch64-apple-darwin', filename: 'Athena-aarch64-apple-darwin.dmg' },
  'windows-x64': { triple: 'x86_64-pc-windows-msvc', filename: 'Athena-windows-x64-setup.exe' },
};
const repository = 'https://github.com/yanaire/athena';
const base = repository + '/releases/download/v' + version;
const release = resolve(output, 'release');
const brew = resolve(output, 'homebrew/Casks');
const winget = resolve(output, 'winget/manifests/y/Yanaire/Athena', version);
const sha256 = async path => {
  const hash = createHash('sha256');
  for await (const chunk of createReadStream(path)) hash.update(chunk);
  return hash.digest('hex');
};

const installers = {};
const sources = [];
let runtimeProfile;
for (const [platform, target] of Object.entries(targets)) {
  const directory = resolve(input, `athena-${version}-${platform}-${checkout}`);
  const receipt = JSON.parse(await readFile(join(directory, 'installer.json'), 'utf8'));
  assert.deepEqual(
    [receipt.version, receipt.target, receipt.checkout, receipt.tree, receipt.run, receipt.attempt,
      receipt.pullRequestHead, receipt.pullRequestBase],
    [version, target.triple, checkout, tree, run, attempt, null, null],
    `Wrong source or verification run for ${platform}.`,
  );
  assert.ok(typeof receipt.acceptance === 'string' && receipt.acceptance.length > 0);
  const profile = receipt.runtimeProfile ?? 'dual-engine';
  assert.ok(['dual-engine', 'native-only'].includes(profile), 'Unrecognized installer runtime profile.');
  runtimeProfile ??= profile;
  assert.equal(profile, runtimeProfile, 'Both installers must use the same runtime profile.');
  assert.equal(basename(receipt.filename), receipt.filename, 'Invalid installer filename.');
  if (platform === 'windows-x64') {
    assert.equal(receipt.filename, `Athena_${version}_x64-setup.exe`);
    assert.ok(['NotSigned', 'Valid'].includes(receipt.signing?.authenticode), 'Unexpected Authenticode status.');
  } else {
    assert.equal(receipt.filename, target.filename);
    assert.ok(['ad hoc', 'Developer ID'].includes(receipt.signing?.appSignature), 'Unrecognized macOS signature.');
    assert.ok(['no verified stapled ticket on DMG', 'stapled ticket verified on DMG'].includes(receipt.signing?.notarization));
  }
  const source = join(directory, receipt.filename);
  const file = await stat(source);
  const size = file.size;
  assert.ok(file.isFile() && size > 0 && size === receipt.bytes, `Unexpected installer size for ${platform}.`);
  assert.match(receipt.sha256, /^[a-f0-9]{64}$/);
  assert.equal(await sha256(source), receipt.sha256, `Installer SHA-256 mismatch for ${platform}.`);
  installers[platform] = { target: target.triple, filename: target.filename, bytes: size,
    sha256: receipt.sha256, signing: receipt.signing };
  sources.push([source, join(release, target.filename)]);
}
const manifest = {
  schemaVersion: 1, version, tag: 'v' + version, sourceCommit: checkout, sourceTree: tree,
  verificationRun: Number(run), verificationAttempt: Number(attempt), runtimeProfile, installers,
};
const checksums = Object.values(installers).map(installer => [installer.filename, installer.sha256]);
if (runtimeProfile === 'native-only') {
  const evidenceDirectory = resolve(input, 'athena-release-compliance-' + checkout);
  manifest.distributionEvidence = await nativeReleaseEvidence(evidenceDirectory, manifest);
  for (const [name, sha256] of Object.entries(manifest.distributionEvidence)) {
    sources.push([join(evidenceDirectory, name), join(release, name)]);
    checksums.push([name, sha256]);
  }
}
await mkdir(resolve(output), { recursive: true });
assert.deepEqual(await readdir(resolve(output)), [], 'Provide an empty staging directory.');
await Promise.all([release, brew, winget].map(directory => mkdir(directory, { recursive: true })));
await Promise.all(sources.map(([source, destination]) => copyFile(source, destination)));

await writeFile(join(release, 'release-manifest.json'), JSON.stringify(manifest, null, 2) + '\n');
await writeFile(join(release, 'SHA256SUMS.txt'), checksums.map(([name, sha256]) => `${sha256}  ${name}\n`).join(''));

await writeFile(join(brew, 'athena.rb'), `cask "athena" do
  version "${version}"
  sha256 "${installers['mac-arm64'].sha256}"

  url "${repository}/releases/download/v#{version}/${installers['mac-arm64'].filename}"
  name "Athena"
  desc "Local-first workspace for AI-assisted research"
  homepage "${repository}"

  depends_on arch: :arm64
  depends_on macos: ">= :ventura"

  app "Athena.app"

  caveats "Athena requires macOS 13.5 or later. Review the release notes for signing and notarization status."
end
`);

const windows = installers['windows-x64'];
const schema = (name, type) =>
  `# yaml-language-server: $schema=https://aka.ms/winget-manifest.${name}.1.10.0.schema.json
PackageIdentifier: Yanaire.Athena
PackageVersion: ${version}
${type.trimStart()}ManifestType: ${name}
ManifestVersion: 1.10.0
`;
await writeFile(join(winget, 'Yanaire.Athena.yaml'), schema('version', 'DefaultLocale: en-US\n'));
await writeFile(join(winget, 'Yanaire.Athena.locale.en-US.yaml'), schema('defaultLocale', `
PackageLocale: en-US
Publisher: Yanaire
PublisherUrl: https://github.com/yanaire
PackageName: Athena
PackageUrl: ${repository}
License: Apache-2.0
LicenseUrl: ${repository}/blob/v${version}/LICENSE
ShortDescription: A local-first workspace for AI-assisted research.
`));
await writeFile(join(winget, 'Yanaire.Athena.installer.yaml'), schema('installer', `
InstallerType: nullsoft
Scope: user
UpgradeBehavior: install
UnsupportedOSArchitectures: [arm64]
InstallerSwitches:
  Silent: /S
  SilentWithProgress: /P
Installers:
- Architecture: x64
  InstallerUrl: ${base}/${windows.filename}
  InstallerSha256: ${windows.sha256.toUpperCase()}
`));
console.log(`Staged verified installers and generated package-manager metadata for v${version}.`);
