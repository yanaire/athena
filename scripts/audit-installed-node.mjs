import assert from 'node:assert/strict';
import { createHash } from 'node:crypto';
import { lstat, mkdir, readdir, readFile, writeFile } from 'node:fs/promises';
import { join } from 'node:path';
import { pathToFileURL } from 'node:url';

const lockPath = new URL('../package-lock.json', import.meta.url);
const sha256 = bytes => createHash('sha256').update(bytes).digest('hex');
const originalProxyNotices = {
  'http-proxy-agent@9.0.0': '71368fd0f5b4129191e9afcd1e1ef2dc89a9090d3e4d80bbab92dafd032b3bef',
  'https-proxy-agent@9.0.0': '8d8c55319c7729d57be811c747452636688d54f19701ee0752b6b15ad3771d9a',
};
const validName = /^(?:@[a-z0-9_.-]+\/)?[a-z0-9_.-]+$/;

async function* installedPackages(host, relative = 'node_modules') {
  let entries;
  try { entries = await readdir(join(host, relative), { withFileTypes: true }); }
  catch (error) {
    if (error.code === 'ENOENT' && relative !== 'node_modules') return;
    throw error;
  }
  for (const entry of entries.sort((left, right) => left.name.localeCompare(right.name, 'en'))) {
    if (entry.name === '.package-lock.json') continue;
    assert.ok(entry.isDirectory(), `Expected a package directory at ${relative}/${entry.name}.`);
    const path = `${relative}/${entry.name}`;
    if (entry.name.startsWith('@')) {
      yield* installedPackages(host, path);
    } else {
      yield path;
      yield* installedPackages(host, `${path}/node_modules`);
    }
  }
}

export async function auditInstalledNode(host, target, outputDirectory) {
  const lockBytes = await readFile(lockPath);
  const lock = JSON.parse(lockBytes).packages;
  const packages = [];
  const findings = [
    { id: 'DESKTOP_LINKED_COMPONENT_REVIEW_PENDING',
      scope: 'Rust, WASI, embedded frontend, artwork and source-offer review use separate evidence.' },
  ];
  for await (const path of installedPackages(host)) {
    const file = join(host, path, 'package.json');
    assert.ok((await lstat(file)).isFile(), `Invalid installed package manifest at ${path}.`);
    const { name, version } = JSON.parse(await readFile(file, 'utf8'));
    const resolved = lock[path];
    const expectedName = resolved?.name ?? path.slice(path.lastIndexOf('node_modules/') + 'node_modules/'.length);
    const identity = `${name}@${version}`;
    if (typeof name !== 'string' || !validName.test(name) || name !== expectedName || !resolved || resolved.dev || resolved.version !== version ||
      !resolved.resolved?.startsWith('https://registry.npmjs.org/') || !resolved.integrity?.startsWith('sha512-')) {
      findings.push({ id: 'UNVERIFIED_INSTALLED_PACKAGE', path });
    }
    const notices = {};
    for (const entry of await readdir(join(host, path), { withFileTypes: true })) {
      if (entry.isFile() && /^(?:licenses?|licence|notice|copying|copyright)(?:[._-]|$)/i.test(entry.name)) {
        notices[entry.name] = sha256(await readFile(join(host, path, entry.name)));
      }
    }
    if (!Object.keys(notices).length) findings.push({ id: 'NO_PACKAGE_NOTICE_IN_BUNDLE', path });
    if ((name === 'http-proxy-agent' || name === 'https-proxy-agent') && String(version).startsWith('9.') &&
      (!originalProxyNotices[identity] || notices.LICENSE !== originalProxyNotices[identity])) {
      findings.push({ id: 'PROXY_NOTICE_NOT_REVIEWED', path });
    }
    if (name === 'proxy-agent-negotiate') findings.push({ id: 'PROXY_PACKAGE_NOTICE_UNVERIFIED', path });
    if (name === '@silvia-odwyer/photon-node') {
      const wasm = await readFile(join(host, path, 'photon_rs_bg.wasm'));
      findings.push({ id: 'PHOTON_WASM_LINKED_NOTICE_UNVERIFIED', path, sha256: sha256(wasm) });
    }
    packages.push({ path, name, version, notices, declaredLicense: resolved?.license ?? null,
      source: resolved?.resolved ?? null, integrity: resolved?.integrity ?? null });
  }
  assert.ok(packages.length > 0, 'Expected installed runtime npm packages.');
  const scope = 'npm packages observed in the installed host directory';
  const report = { schemaVersion: 1, target, scope, lockSha256: sha256(lockBytes),
    status: 'BLOCKED_EXTERNAL', findings, packages };
  const ids = packages.map((_, index) => `SPDXRef-Package-${index + 1}`);
  const sbom = {
    spdxVersion: 'SPDX-2.3',
    dataLicense: 'CC0-1.0',
    SPDXID: 'SPDXRef-DOCUMENT',
    name: 'Athena installed npm packages',
    documentNamespace: `https://github.com/yanaire/athena/spdx/${target}/${sha256(JSON.stringify(report))}`,
    creationInfo: { created: new Date().toISOString().replace(/\.\d+Z$/, 'Z'), creators: ['Tool: Athena audit-installed-node'] },
    documentDescribes: ids,
    packages: packages.map((pkg, index) => ({
      SPDXID: ids[index], name: pkg.name, versionInfo: pkg.version,
      downloadLocation: pkg.source ?? 'NOASSERTION', filesAnalyzed: false,
      licenseDeclared: pkg.declaredLicense ?? 'NOASSERTION', licenseConcluded: 'NOASSERTION',
      copyrightText: 'NOASSERTION', comment: pkg.path,
    })),
  };
  await mkdir(outputDirectory, { recursive: true });
  for (const [filename, data] of [['installed-node-audit.json', report], ['installed-node.spdx.json', sbom]]) {
    await writeFile(join(outputDirectory, filename), JSON.stringify(data, null, 2) + '\n');
  }
  return report;
}

if (process.argv[1] && import.meta.url === pathToFileURL(process.argv[1]).href) {
  const [host, target, outputDirectory, ...extra] = process.argv.slice(2);
  assert.ok(host && /^(?:aarch64-apple-darwin|x86_64-pc-windows-msvc|x86_64-unknown-linux-gnu)$/.test(target)
    && outputDirectory && !extra.length, 'Usage: audit-installed-node.mjs HOST TARGET OUTPUT_DIRECTORY');
  const report = await auditInstalledNode(host, target, outputDirectory);
  console.log(`Audited ${report.packages.length} installed npm packages. Distribution status: ${report.status}.`);
}
