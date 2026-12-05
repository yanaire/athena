// Assemble GitHub Release assets and package-manager metadata from the
// installed-app acceptance receipts emitted by verify.yml.
import assert from 'node:assert/strict';
import { copyFile, mkdir, readFile, readdir, stat, writeFile } from 'node:fs/promises';
import { basename, join, resolve } from 'node:path';
import { supported } from '../packages/launcher/platform.mjs';
import { sha256 } from './native-desktop-payload.mjs';

const [input, output, checkout, tree, run, attempt] = process.argv.slice(2);
assert.ok(input && output && /^[a-f0-9]{40}$/.test(checkout) && /^[a-f0-9]{40}$/.test(tree)
  && /^\d+$/.test(run) && /^\d+$/.test(attempt) && process.argv.length === 8,
'Usage: node scripts/stage-desktop-release.mjs INPUT OUTPUT COMMIT TREE RUN ATTEMPT');
const root = new URL('../', import.meta.url);
const config = JSON.parse(await readFile(new URL('src-tauri/tauri.conf.json', root), 'utf8'));
const { version } = config;
assert.match(version, /^\d+\.\d+\.\d+$/, 'Desktop, cask, and WinGet must use the same numeric version.');
const launcher = JSON.parse(await readFile(new URL('../packages/launcher/package.json', import.meta.url), 'utf8'));
assert.equal(launcher.version, version, 'Launcher and desktop versions must match.');
const repository = 'https://github.com/yanaire/athena';
const base = repository + '/releases/download/v' + version;
const release = resolve(output, 'release');
const brew = resolve(output, 'homebrew/Casks');
const winget = resolve(output, 'winget/manifests/y/Yanaire/Athena', version);
const installers = {};
const sources = [];
for (const { key: platform, target, filename } of Object.values(supported)) {
  const directory = resolve(input, `athena-${version}-${platform}-${checkout}`);
  const receipt = JSON.parse(await readFile(join(directory, 'installer.json'), 'utf8'));
  assert.deepEqual(
    [receipt.version, receipt.target, receipt.checkout, receipt.tree, receipt.run, receipt.attempt,
      receipt.pullRequestHead, receipt.pullRequestBase],
    [version, target, checkout, tree, run, attempt, null, null],
    `Wrong source or verification run for ${platform}.`,
  );
  assert.ok(typeof receipt.acceptance === 'string' && receipt.acceptance.length > 0);
  assert.equal(receipt.runtimeProfile, 'native-only', 'Expected a native-only installer receipt.');
  assert.equal(basename(receipt.filename), receipt.filename, 'Invalid installer filename.');
  if (platform === 'windows-x64') {
    assert.equal(receipt.filename, `Athena_${version}_x64-setup.exe`);
    assert.equal(receipt.signing?.authenticode, 'NotSigned', 'Expected the unsigned Windows Developer Preview.');
  } else {
    assert.equal(receipt.filename, filename);
    assert.equal(receipt.signing?.appSignature, 'ad hoc', 'Expected the ad hoc macOS Developer Preview.');
    assert.equal(receipt.signing?.notarization, 'no verified stapled ticket on DMG');
  }
  const source = join(directory, receipt.filename);
  const file = await stat(source);
  const size = file.size;
  assert.ok(file.isFile() && size > 0 && size === receipt.bytes, `Unexpected installer size for ${platform}.`);
  assert.match(receipt.sha256, /^[a-f0-9]{64}$/);
  assert.equal(await sha256(source), receipt.sha256, `Installer SHA-256 mismatch for ${platform}.`);
  const receiptName = `installer-${platform}.json`;
  const sbom = `athena-${version}-${target}.cdx.json`;
  const sbomSource = new URL(`docs/release/sbom/${sbom}`, root);
  const bom = JSON.parse(await readFile(sbomSource, 'utf8'));
  assert.equal(bom.bomFormat, 'CycloneDX');
  assert.equal(bom.metadata.component.version, version);
  assert.ok(bom.metadata.properties.some(p => p.name === 'athena:target' && p.value === target));
  installers[platform] = { target, filename, bytes: size, sha256: receipt.sha256,
    signing: receipt.signing, receipt: receiptName, sbom };
  sources.push([source, join(release, filename)], [join(directory, 'installer.json'), join(release, receiptName)],
    [sbomSource, join(release, sbom)]);
}
await mkdir(resolve(output), { recursive: true });
assert.deepEqual(await readdir(resolve(output)), [], 'Provide an empty staging directory.');
await Promise.all([release, brew, winget].map(directory => mkdir(directory, { recursive: true })));
for (const name of ['LICENSE', 'THIRD_PARTY_NOTICES.md']) {
  sources.push([new URL(name, root), join(release, name)]);
}
await Promise.all(sources.map(([source, destination]) => copyFile(source, destination)));

const noticeFiles = [
  'athena-backend-handoff/athena-codex-ui/vendor/LICENSE-LUCIDE.txt',
  'athena-backend-handoff/athena-codex-ui/motion/LICENSE-KOKONUT.txt',
  'athena-backend-handoff/athena-codex-ui/motion/LICENSE-SMOOTHUI.txt',
  'athena-backend-handoff/athena-codex-ui/motion/LICENSE-MOTION.txt',
  'src-tauri/frontend/native-assets/pdfjs/LICENSE',
  'src-tauri/frontend/native-assets/pdfjs/NOTICE.txt',
];
for (const directory of ['docs/m42/notices/wasi', 'docs/m44/notices/windows-sandbox']) {
  for (const name of (await readdir(new URL(directory, root))).sort()) noticeFiles.push(directory + '/' + name);
}
const notices = await Promise.all(noticeFiles.map(async name =>
  `${name}\n\n${await readFile(new URL(name, root), 'utf8')}`));
await writeFile(join(release, 'LICENSE-SUPPLEMENT.txt'), notices.join('\n\n'));

await writeFile(join(release, 'release-manifest.json'), JSON.stringify({
  schemaVersion: 1, version, tag: 'v' + version, sourceCommit: checkout, sourceTree: tree,
  verificationRun: Number(run), verificationAttempt: Number(attempt), runtimeProfile: 'native-only', installers,
}, null, 2) + '\n');
const checksums = [];
for (const name of (await readdir(release)).sort()) {
  checksums.push(`${await sha256(join(release, name))}  ${name}\n`);
}
await writeFile(join(release, 'SHA256SUMS.txt'), checksums.join(''));

await writeFile(join(brew, 'athena.rb'), `cask "athena" do
  version "${version}"
  sha256 "${installers['mac-arm64'].sha256}"

  url "${repository}/releases/download/v#{version}/${installers['mac-arm64'].filename}"
  name "Athena"
  desc "Local-first workspace for AI-assisted research"
  homepage "${repository}"

  depends_on arch: :arm64
  depends_on macos: :ventura

  app "Athena.app"

  caveats <<~EOS
    Athena Developer Preview requires macOS ${config.bundle.macOS.minimumSystemVersion} or later.
    The app is ad hoc signed and unnotarized. Review the release notes for Gatekeeper guidance.
    Uninstalling this cask removes Athena.app and preserves your projects and settings.
  EOS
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
