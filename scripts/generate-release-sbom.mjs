import assert from 'node:assert/strict';
import { execFileSync } from 'node:child_process';
import { createHash } from 'node:crypto';
import { mkdir, readFile, writeFile } from 'node:fs/promises';
import { join, posix } from 'node:path';
import { parseArgs } from 'node:util';
import { fileURLToPath } from 'node:url';
import { lockedSandboxIdentity } from './analysis-provenance.mjs';

const root = fileURLToPath(new URL('..', import.meta.url));
const targets = ['aarch64-apple-darwin', 'x86_64-pc-windows-msvc'];
const graphs = ['root', 'src-tauri', 'sandbox'];
const cargoRegistry = 'registry+https://github.com/rust-lang/crates.io-index';
const sha256Pattern = /^[a-f0-9]{64}$/;
const forbidden = /^(?:@earendil-works\/pi-.*|@silvia-odwyer\/photon-node|proxy-agent-negotiate|athena-node|glib)$/i;
const sharedCrates = ['athena-core', 'athena-providers', 'athena-research', 'athena-runtime', 'athena-storage', 'athena-tooling'];
const spdxTokens = expression => expression.match(/[a-z\d][a-z\d.+-]*/gi) ?? [];
const compare = (a, b) => (a < b ? -1 : a > b ? 1 : 0);
const properties = values => Object.entries(values).map(([name, value]) => ({ name, value }));
const anyScope = new Set(['runtime', 'build', 'dev']);
const read = async path => (await readFile(join(root, path), 'utf8')).replaceAll('\r\n', '\n');
const readJson = async path => JSON.parse(await read(path));
const digest = bytes => createHash('sha256').update(bytes).digest('hex');
const coordinate = pkg => `${pkg.name}@${pkg.version}`;
const packageKey = pkg => `${pkg.source ?? 'local'}#${coordinate(pkg)}`;
const cargoPath = graph => graph === 'root' ? '' : `${graph}/`;
const cargoPurl = pkg => `pkg:cargo/${pkg.name}@${encodeURIComponent(pkg.version)}`;
const cargoArchive = pkg => `https://crates.io/api/v1/crates/${pkg.name}/${pkg.version}/download`;
const distribution = url => [{ type: 'distribution', url }];
const license = expression => [{ expression }];
const hashes = (alg, content) => [{ alg, content }];

function capture(source, pattern, label) {
  const value = source.match(pattern)?.[1];
  assert.ok(value, `Missing ${label}`);
  return value;
}

async function loadLock(graph) {
  const path = `${cargoPath(graph)}Cargo.lock`;
  const packages = new Map();
  // Cargo writes these package fields as simple quoted strings in the v4 lockfile.
  for (const entry of (await read(path)).split(/^\[\[package\]\]$/m).slice(1)) {
    const name = capture(entry, /^name = "([^"]+)"$/m, `${path} package name`);
    const version = capture(entry, /^version = "([^"]+)"$/m, `${path} package version`);
    const source = entry.match(/^source = "([^"]+)"$/m)?.[1] ?? null;
    const key = packageKey({ name, version, source });
    assert.ok(!packages.has(key), `Duplicate ${key} in ${path}`);
    packages.set(key, entry.match(/^checksum = "([^"]+)"$/m)?.[1]);
  }
  return { path, packages };
}

async function loadGraph(graph, target, lock, metadataDir) {
  const manifest = `${cargoPath(graph)}Cargo.toml`;
  const input = metadataDir
    ? await readFile(join(metadataDir, `${graph}-${target}.json`), 'utf8')
    : execFileSync('cargo', ['metadata', '--format-version', '1', '--locked', '--filter-platform', target,
      '--manifest-path', join(root, manifest)], { cwd: join(root, cargoPath(graph)), encoding: 'utf8',
      maxBuffer: 32 * 1024 * 1024, stdio: ['ignore', 'pipe', 'inherit'] });
  const metadata = JSON.parse(input);
  const label = `${graph} (${target})`;
  assert.equal(metadata.version, 1, `Unexpected Cargo metadata version for ${label}`);
  assert.ok(metadata.resolve?.nodes?.length, `Missing Cargo resolve.nodes for ${label}`);
  const packages = new Map(metadata.packages.map(pkg => [pkg.id, pkg]));
  assert.equal(packages.size, metadata.packages.length, `Duplicate Cargo metadata package in ${label}`);
  const nodes = new Map();
  const coordinates = new Set();
  const normalizedRoot = metadata.workspace_root.replaceAll('\\', '/');
  const repositoryRoot = graph === 'root' ? normalizedRoot : posix.dirname(normalizedRoot);
  for (const { id, deps } of metadata.resolve.nodes) {
    const pkg = packages.get(id);
    assert.ok(pkg && !nodes.has(id), `Missing or duplicate package ${id} in ${label}`);
    const key = packageKey(pkg);
    assert.ok(!coordinates.has(key), `Duplicate coordinate ${key} in ${label}`);
    coordinates.add(key);
    assert.ok(lock.packages.has(key), `${key} missing from ${lock.path}`);
    if (pkg.source !== null) {
      assert.equal(pkg.source, cargoRegistry, `Unsupported Cargo source for ${key}`);
      assert.match(lock.packages.get(key) ?? '', sha256Pattern, `Invalid checksum for ${key} in ${lock.path}`);
    }
    const sourceManifest = pkg.source === null
      ? posix.relative(repositoryRoot, pkg.manifest_path.replaceAll('\\', '/')) : undefined;
    assert.ok(pkg.source !== null || /^(?:crates\/athena-[\w-]+\/|src-tauri\/|sandbox\/)Cargo\.toml$/.test(sourceManifest),
      `Unexpected local Cargo manifest: ${sourceManifest}`);
    nodes.set(id, { pkg, deps, sourceManifest });
  }
  const incoming = new Map([...nodes.keys()].map(id => [id, new Set()]));
  for (const { deps } of nodes.values()) {
    for (const edge of deps) {
      assert.ok(incoming.has(edge.pkg) && edge.dep_kinds.length, `Invalid Cargo dependency edge in ${label}`);
      for (const { kind } of edge.dep_kinds) {
        assert.ok(kind === null || kind === 'build' || kind === 'dev', `Unexpected Cargo dependency kind ${kind}`);
        incoming.get(edge.pkg).add(kind ?? 'normal');
      }
    }
  }
  return { graph, manifest, lock, nodes, incoming, rootId: metadata.resolve.root, members: metadata.workspace_members };
}

function dependencyScopes(graph, roots, allowed = anyScope) {
  const found = new Map();
  const pending = roots.map(id => [id, 'runtime']);
  while (pending.length) {
    const [id, scope] = pending.pop();
    if (found.get(id)?.has(scope)) continue;
    if (!found.has(id)) found.set(id, new Set());
    found.get(id).add(scope);
    for (const { pkg, dep_kinds } of graph.nodes.get(id).deps) {
      const procMacro = graph.nodes.get(pkg).pkg.targets.some(target => target.kind.includes('proc-macro'));
      for (const { kind } of dep_kinds) {
        const next = kind === 'dev' || scope === 'dev' ? 'dev'
          : kind === 'build' || scope === 'build' || procMacro ? 'build' : 'runtime';
        if (allowed.has(next)) pending.push([pkg, next]);
      }
    }
  }
  return found;
}

function checkSharedClosure(workspace, desktop) {
  const runtimeAndBuild = new Set(['runtime', 'build']);
  const resolutions = new Map();
  const rootClosure = new Set();
  const workspaceMembers = workspace.members.map(id => workspace.nodes.get(id));
  assert.ok(workspace.rootId === null && workspaceMembers.some(node => node?.pkg.name === 'athena-cli'),
    'Expected the root Cargo workspace including athena-cli');
  assert.deepEqual(workspaceMembers.filter(node => node?.pkg.name !== 'athena-cli').map(node => node?.pkg.name).sort(),
    sharedCrates, 'Unexpected root Cargo workspace members');
  for (const name of sharedCrates) {
    const workspaceId = workspaceMembers.find(node => node.pkg.name === name).pkg.id;
    const desk = [...desktop.nodes.values()].find(node => node.pkg.name === name && node.pkg.source === null);
    assert.equal(desk?.sourceManifest, `crates/${name}/Cargo.toml`, `Desktop graph is missing ${name}`);
    assert.equal(packageKey(desk.pkg), packageKey(workspace.nodes.get(workspaceId).pkg), `Local crate mismatch for ${name}`);
    const available = new Map();
    for (const id of dependencyScopes(desktop, [desk.pkg.id], runtimeAndBuild).keys()) {
      const pkg = desktop.nodes.get(id).pkg;
      const byName = `${pkg.source ?? 'local'}#${pkg.name}`;
      if (!available.has(byName)) available.set(byName, new Set());
      available.get(byName).add(pkg.version);
    }
    for (const id of dependencyScopes(workspace, [workspaceId], runtimeAndBuild).keys()) {
      const pkg = workspace.nodes.get(id).pkg;
      rootClosure.add(packageKey(pkg));
      const versions = available.get(`${pkg.source ?? 'local'}#${pkg.name}`);
      assert.ok(versions, `Desktop closure for ${name} is missing root dependency ${coordinate(pkg)}`);
      if (versions.has(pkg.version)) {
        const key = packageKey(pkg);
        assert.equal(desktop.lock.packages.get(key), workspace.lock.packages.get(key), `Checksum differs between locks for ${coordinate(pkg)}`);
      } else {
        if (!resolutions.has(coordinate(pkg))) resolutions.set(coordinate(pkg), new Set());
        for (const version of versions) resolutions.get(coordinate(pkg)).add(version);
      }
    }
  }
  return {
    members: sharedCrates,
    componentCount: rootClosure.size,
    differentLockedVersions: Object.fromEntries([...resolutions.keys()].sort()
      .map(key => [key, [...resolutions.get(key)].sort()])),
  };
}

function cargoComponent(node, graph) {
  const { pkg, sourceManifest } = node;
  const registry = pkg.source === cargoRegistry;
  const type = pkg.name === 'athena-desktop' || pkg.name === 'athena-sandbox' ? 'application' : 'library';
  const ref = registry ? cargoPurl(pkg) : `local:cargo/${coordinate(pkg)}`;
  assert.ok(!registry || pkg.license, `No declared license for ${coordinate(pkg)}`);
  const expression = (pkg.license ?? 'Apache-2.0').replace(/\s*\/\s*/g, ' OR ');
  return {
    type, 'bom-ref': ref, name: pkg.name, version: pkg.version, licenses: license(expression),
    ...(registry ? { purl: ref, hashes: hashes('SHA-256', graph.lock.packages.get(packageKey(pkg))),
      externalReferences: distribution(cargoArchive(pkg)) } : { properties: properties({
        'athena:cargo:package-manifest': sourceManifest,
        'athena:provenance': 'LICENSE',
      }) }),
    ...(registry && { properties: properties({ 'athena:cargo:declared-license': pkg.license }) }),
  };
}

function addCargoGraph(graph, expectedName, version, components, edges) {
  const entrypoint = graph.nodes.get(graph.rootId);
  assert.equal(entrypoint?.pkg.name, expectedName, `Unexpected Cargo root in ${graph.manifest}`);
  assert.equal(entrypoint.sourceManifest, graph.manifest, `Unexpected Cargo root manifest for ${expectedName}`);
  if (version) assert.equal(entrypoint.pkg.version, version);
  const scopes = dependencyScopes(graph, [graph.rootId]);
  assert.equal(scopes.size, graph.nodes.size, `Unreachable resolve.nodes entry in ${graph.manifest}`);
  const refs = new Map();
  for (const [id, node] of graph.nodes) {
    const component = cargoComponent(node, graph);
    const ref = component['bom-ref'];
    const existing = components.get(ref);
    if (existing) {
      assert.deepEqual(existing.licenses, component.licenses, `License mismatch for ${ref}`);
      assert.deepEqual(existing.hashes, component.hashes, `Lockfile checksum mismatch for ${ref}`);
      assert.equal(existing.properties[0].value, component.properties[0].value, `Provenance mismatch for ${ref}`);
    } else components.set(ref, component);
    const prefix = `athena:cargo:${graph.graph}`;
    components.get(ref).properties.push(...properties({
      [`${prefix}:manifest`]: graph.manifest,
      [`${prefix}:lockfile`]: graph.lock.path,
      [`${prefix}:dep-kinds`]: JSON.stringify([...graph.incoming.get(id)].sort()),
      [`${prefix}:scope`]: JSON.stringify([...scopes.get(id)].sort()),
    }));
    refs.set(id, ref);
  }
  for (const [id, { deps }] of graph.nodes) {
    const ref = refs.get(id);
    if (!edges.has(ref)) edges.set(ref, new Set());
    for (const { pkg } of deps) edges.get(ref).add(refs.get(pkg));
  }
  return refs.get(graph.rootId);
}

async function assetInventory(version) {
  const analysisPath = 'scripts/prepare-analysis.mjs';
  const pdfNotice = 'src-tauri/frontend/native-assets/pdfjs/NOTICE.txt';
  const iconNotice = 'athena-backend-handoff/athena-codex-ui/vendor/LICENSE-LUCIDE.txt';
  const iconAsset = 'src-tauri/frontend/native-assets/workspace.js';
  const launcherManifest = 'packages/launcher/package.json';
  const storageSource = 'native/windows-private-storage.cs';
  const storageConfig = 'native/windows-private-storage.exe.config';
  const [analysis, sandbox, pdf, icon, launcher, npmLock, storage, config] = await Promise.all([
    read(analysisPath), lockedSandboxIdentity(), read(pdfNotice), read(iconAsset), readJson(launcherManifest),
    readJson('package-lock.json'), read(storageSource), read(storageConfig),
  ]);
  assert.equal(launcher.version, version);
  for (const manifest of [launcher, npmLock.packages['']]) {
    for (const key of ['dependencies', 'optionalDependencies', 'peerDependencies', 'bundleDependencies', 'bundledDependencies']) {
      assert.equal(Object.keys(manifest[key] ?? {}).length, 0, `Unexpected ${manifest.name} ${key}`);
    }
  }
  assert.ok(Object.entries(npmLock.packages).every(([path, pkg]) => path === '' || pkg.dev === true),
    'Unexpected production dependencies in package-lock.json');

  function wasi(key, release, name, expression, sdk) {
    const url = capture(analysis, new RegExp(`^const ${release} = '(https://[^']+)';$`, 'm'), `${name} release URL`);
    const pin = analysis.match(new RegExp(`^\\s+${key}: \\{ version: '([\\d.]+)', url: ${release}, sha256: '([a-f0-9]{64})' \\},$`, 'm'));
    assert.ok(pin && url.includes(`/v${pin[1]}/`), `Missing matching ${name} distribution pin`);
    return { type: 'application', 'bom-ref': `wasi:${key}@${pin[1]}`, name, version: pin[1],
      scope: 'required', licenses: license(expression), hashes: hashes('SHA-256', pin[2]),
      externalReferences: distribution(url), properties: properties({
        'athena:provenance': analysisPath, 'athena:wasi:sdk': sdk,
        'athena:artifact:hash-subject': key === 'python' ? 'upstream WASI ZIP' : 'upstream qjs.wasm',
        'athena:artifact:architecture': 'wasm32-wasi', 'athena:artifact:native-target-variant': 'none',
      }) };
  }

  const python = wasi('python', 'pythonRelease', 'CPython WASI', 'PSF-2.0 AND Python-2.0', '33');
  const quickjs = wasi('javascript', 'jsRelease', 'QuickJS-ng WASI', 'MIT', '29');
  const pdfVersion = capture(pdf, /\(pdfjs-dist ([\d.]+)\)/, 'PDF.js version');
  const pdfIntegrity = capture(pdf, /\(sha512-([a-z\d+/=]+)\)/i, 'PDF.js SHA-512 integrity');
  const pdfHash = Buffer.from(pdfIntegrity, 'base64');
  assert.ok(pdfHash.length === 64 && pdfHash.toString('base64') === pdfIntegrity, 'Invalid PDF.js integrity');
  const pdfComponent = { type: 'library', 'bom-ref': `pkg:npm/pdfjs-dist@${pdfVersion}`, name: 'pdfjs-dist',
    version: pdfVersion, scope: 'required', licenses: license('Apache-2.0'), purl: `pkg:npm/pdfjs-dist@${pdfVersion}`,
    hashes: hashes('SHA-512', pdfHash.toString('hex')),
    externalReferences: distribution(`https://registry.npmjs.org/pdfjs-dist/-/pdfjs-dist-${pdfVersion}.tgz`),
    properties: properties({ 'athena:provenance': pdfNotice, 'athena:artifact:hash-subject': 'upstream npm tarball' }) };
  const lucideVersion = capture(icon, /@license lucide v([\d.]+) - ISC/, 'bundled Lucide version');
  const lucide = { type: 'library', 'bom-ref': `vendored:lucide@${lucideVersion}`, name: 'Lucide',
    version: lucideVersion, scope: 'required', licenses: license('ISC'),
    properties: properties({ 'athena:provenance': iconNotice, 'athena:artifact:source-path': iconAsset }) };
  const feather = { type: 'library', 'bom-ref': 'vendored:feather-icons', name: 'Feather', scope: 'required',
    description: 'Feather-derived icons in the vendored Lucide distribution', licenses: license('MIT'),
    properties: properties({ 'athena:provenance': iconNotice, 'athena:artifact:source-path': iconAsset }) };
  const launcherPurl = `pkg:npm/${encodeURIComponent(launcher.name.split('/')[0])}/${launcher.name.split('/')[1]}@${version}`;
  const launcherComponent = { type: 'application', 'bom-ref': launcherPurl, name: launcher.name,
    version, licenses: license(launcher.license), purl: launcherPurl,
    properties: properties({ 'athena:provenance': launcherManifest,
      'athena:distribution:scope': 'separate npm launcher', 'athena:npm:production-dependency-count': '0' }) };
  const storagePin = storage.match(/"((athena-windows-private-storage)\/(\d+) \.NETFramework\/([\d.]+))"/);
  assert.ok(storagePin, 'Missing Windows storage helper identity');
  const [, storageIdentity, storageName, protocol, framework] = storagePin;
  assert.ok(config.includes(`.NETFramework,Version=v${framework}`), 'Windows storage framework mismatch');
  const storageVersion = `${protocol}.0.0`;
  const storageComponent = { type: 'application', 'bom-ref': `local:windows/${storageName}@${storageVersion}`,
    name: storageName, version: storageVersion, scope: 'required', licenses: license('Apache-2.0'),
    properties: properties({
      'athena:provenance': 'scripts/prepare-windows-storage.mjs', 'athena:artifact:identity': storageIdentity,
      'athena:artifact:target': targets[1], 'athena:artifact:framework': `.NET Framework ${framework}`,
      'athena:artifact:source-path': storageSource, 'athena:artifact:source-lf-sha256': digest(storage),
      'athena:artifact:configuration-path': storageConfig, 'athena:artifact:configuration-lf-sha256': digest(config),
    }) };
  return { python, quickjs, sandbox, pdfComponent, lucide, feather, launcherComponent, storageComponent };
}

function summarize(app, components) {
  const histogram = new Map();
  const mpl = [];
  for (const component of [app, ...components]) {
    assert.ok(!forbidden.test(component.name), `Forbidden component: ${component.name}`);
    const [{ expression }] = component.licenses;
    assert.ok(expression, `Missing license for ${component.name}`);
    const tokens = spdxTokens(expression);
    assert.ok(!tokens.some(token => /^(?:AGPL|GPL)-/i.test(token)), `Forbidden license for ${component.name}: ${expression}`);
    if (tokens.includes('MPL-2.0')) {
      assert.equal(component.purl, cargoPurl(component), `Missing MPL-2.0 Cargo purl for ${component.name}`);
      assert.deepEqual(component.externalReferences, distribution(cargoArchive(component)),
        `Missing MPL-2.0 source archive for ${component.name}`);
      assert.match(component.hashes.find(hash => hash.alg === 'SHA-256')?.content ?? '', sha256Pattern,
        `Missing MPL-2.0 archive checksum for ${component.name}`);
      mpl.push(component.purl);
    }
    if (component !== app) histogram.set(expression, (histogram.get(expression) ?? 0) + 1);
  }
  return { histogram: Object.fromEntries([...histogram].sort(([a], [b]) => compare(a, b))), mpl };
}

async function generate(target, locks, assets, config, metadataDir) {
  const [workspace, desktop, sandbox] = await Promise.all(
    graphs.map((graph, index) => loadGraph(graph, target, locks[index], metadataDir)),
  );
  const sharedClosure = checkSharedClosure(workspace, desktop);
  const components = new Map();
  const edges = new Map();
  const desktopRef = addCargoGraph(desktop, 'athena-desktop', config.version, components, edges);
  const sandboxRef = addCargoGraph(sandbox, 'athena-sandbox', undefined, components, edges);
  const engine = capture(assets.sandbox.identity, / wasmtime\/([\d.]+)$/, 'locked Wasmtime version');
  const wasmtimeRef = `pkg:cargo/wasmtime@${engine}`;
  const wasmtime = components.get(wasmtimeRef);
  assert.ok(edges.get(sandboxRef).has(wasmtimeRef), 'Pinned Wasmtime is missing from the sandbox graph');
  assert.deepEqual(wasmtime.licenses, license('Apache-2.0 WITH LLVM-exception'));
  components.get(sandboxRef).properties.push(...properties({
    'athena:artifact:identity': assets.sandbox.identity,
    'athena:artifact:target': target,
    'athena:artifact:engine': wasmtimeRef,
    'athena:artifact:engine-license': wasmtime.licenses[0].expression,
    'athena:artifact:lock-sha256': assets.sandbox.lockSha256,
    'athena:artifact:provenance': 'scripts/analysis-provenance.mjs',
  }));
  for (const component of components.values()) {
    const runtime = component.properties.some(({ name, value }) => name.endsWith(':scope') && JSON.parse(value).includes('runtime'));
    component.scope = runtime ? 'required' : 'excluded';
  }

  const { python, quickjs, pdfComponent, lucide, feather, launcherComponent, storageComponent } = assets;
  const installed = [pdfComponent, lucide];
  if (target === targets[1]) installed.push(storageComponent);
  const ref = component => component['bom-ref'];
  for (const asset of [...installed, python, quickjs, feather, launcherComponent]) {
    assert.ok(!components.has(ref(asset)), `Duplicate component ref: ${ref(asset)}`);
    components.set(ref(asset), asset);
    edges.set(ref(asset), new Set());
  }
  const app = { type: 'application', 'bom-ref': `athena:desktop@${config.version}:${target}`,
    name: config.productName, version: config.version, licenses: license('Apache-2.0') };
  edges.set(ref(app), new Set([desktopRef, sandboxRef, ...installed.map(ref)]));
  edges.get(sandboxRef).add(ref(python)).add(ref(quickjs));
  edges.get(ref(lucide)).add(ref(feather));
  edges.get(ref(launcherComponent)).add(ref(app));
  const ordered = [...components.keys()].sort().map(key => components.get(key));
  const { histogram, mpl } = summarize(app, ordered);
  return {
    bomFormat: 'CycloneDX', specVersion: '1.5', version: 1,
    metadata: { component: app, properties: properties({
      'athena:target': target,
      'athena:graph:scope': 'Target-filtered Cargo resolve.nodes from src-tauri and sandbox plus release assets. Root Cargo normal/build closures cross-check shared crates, with athena-cli and workspace dev edges outside scope. Cargo dependency edges are the union of both resolutions. Runtime scope means normal dependency reachability in the filtered metadata, with host proc macros counted as build dependencies. Build and dev paths are recorded separately. The npm launcher is distributed separately. This release input inventory does not establish feature compilation or linked binary contents.',
      'athena:cargo:root:manifest': workspace.manifest,
      'athena:cargo:root:lockfile': workspace.lock.path,
      'athena:cargo:root:shared-closure': JSON.stringify(sharedClosure),
      'athena:component-count': String(ordered.length),
      'athena:registry-component-count': String(ordered.filter(component => component.purl?.startsWith('pkg:cargo/')).length),
      'athena:license-histogram': JSON.stringify(histogram),
      'athena:mpl-2.0-components': JSON.stringify(mpl),
    }) },
    components: ordered,
    dependencies: [...edges.keys()].sort().map(ref => ({ ref, dependsOn: [...edges.get(ref)].sort() })),
  };
}

const { values } = parseArgs({
  options: { 'metadata-dir': { type: 'string' }, check: { type: 'boolean' } },
});
const output = 'docs/release/sbom';
const [config, locks] = await Promise.all([readJson('src-tauri/tauri.conf.json'), Promise.all(graphs.map(loadLock))]);
const assets = await assetInventory(config.version);
const files = await Promise.all(targets.map(async target => {
  const sbom = await generate(target, locks, assets, config, values['metadata-dir']);
  return [`${output}/athena-${config.version}-${target}.cdx.json`, JSON.stringify(sbom, null, 2) + '\n'];
}));
if (!values.check) await mkdir(join(root, output), { recursive: true });
for (const [path, content] of files) {
  if (values.check) {
    // Compare canonical LF bytes after allowing Git's CRLF checkout conversion.
    assert.ok((await read(path)) === content, `SBOM differs: ${path}. Regenerate with the same Cargo inputs.`);
  } else await writeFile(join(root, path), content);
  console.log(`${values.check ? 'Verified' : 'Generated'} ${path} (canonical LF)`);
}
