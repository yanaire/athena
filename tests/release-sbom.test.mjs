import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import test from 'node:test';

const read = path => readFileSync(new URL(`../${path}`, import.meta.url), 'utf8');
const json = path => JSON.parse(read(path));
const releaseVersion = json('src-tauri/tauri.conf.json').version;
const lockfiles = ['Cargo.lock', 'src-tauri/Cargo.lock', 'sandbox/Cargo.lock'];
const registry = 'registry+https://github.com/rust-lang/crates.io-index';
const parseLock = path => new Map(read(path).split(/^\[\[package\]\]\s*$/m).slice(1).flatMap(block => {
  const field = key => block.match(new RegExp(`^${key} = "([^"]+)"$`, 'm'))?.[1];
  return field('source') === registry
    ? [[`pkg:cargo/${field('name')}@${encodeURIComponent(field('version'))}`, field('checksum')]]
    : [];
}));
const locks = new Map(lockfiles.map(path => [path, parseLock(path)]));
const props = item => Object.fromEntries(item.properties.map(({ name, value }) => [name, value]));
const hash = (component, alg) => component.hashes?.find(entry => entry.alg === alg)?.content;
const distribution = component => component.externalReferences?.find(entry => entry.type === 'distribution')?.url;
const wholeName = component => component.group ? `${component.group}/${component.name}` : component.name;
const forbidden = /^(?:@earendil-works\/pi-.*|@silvia-odwyer\/photon-node|proxy-agent-negotiate|athena-node|glib)$/i;
const copyleft = /(?:^|[^\w.+:-])[AL]?GPL-[\w.+-]+/i;
const noticeRows = [...read('THIRD_PARTY_NOTICES.md').matchAll(
  /^\| `([a-z-]+)` \| `([^\x60]+)` \| `([0-9a-f]{64})` \| \[Download\]\(([^)]+)\) \|$/gm,
)].map(([, name, version, checksum, url]) => [`pkg:cargo/${name}@${version}`, { checksum, url }]);
const mplNotices = new Map(noticeRows);
const wasmPins = new Map([
  ['3.15.2', {
    url: 'https://github.com/brettcannon/cpython-wasi-build/releases/download/v3.15.2/python-3.15.2-wasi_sdk-33.zip',
    checksum: 'b8a63559c56760bbdc310dedb74fd69d10bcbafae26b705bea0ad353ad256888',
  }],
  ['0.18.0', {
    url: 'https://github.com/quickjs-ng/quickjs/releases/download/v0.18.0/qjs-wasi.wasm',
    checksum: '2c218412cb8b17e46ee91bea7556ec38f5b9b6bd6312fddd3ceeed14aa71eaaa',
  }],
]);

for (const [target, expectedCrates] of [['aarch64-apple-darwin', 403], ['x86_64-pc-windows-msvc', 404]]) {
  test(`${target} release SBOM is structurally valid and matches locked source evidence`, () => {
    const bom = json(`docs/release/sbom/athena-${releaseVersion}-${target}.cdx.json`);
    assert.equal(bom.bomFormat, 'CycloneDX');
    assert.equal(bom.specVersion, '1.5');
    assert.equal(bom.version, 1);
    assert.equal(bom.metadata.timestamp, undefined);
    assert.equal(bom.serialNumber, undefined);
    assert.equal(bom.metadata.component.type, 'application');
    assert.equal(bom.metadata.component.name, 'Athena');
    assert.equal(bom.metadata.component.version, releaseVersion);
    assert.deepEqual(bom.metadata.component.licenses, [{ expression: 'Apache-2.0' }]);

    const metadata = props(bom.metadata);
    assert.equal(metadata['athena:target'], target);
    assert.equal(Number(metadata['athena:component-count']), bom.components.length);
    const refs = new Set();
    for (const component of [bom.metadata.component, ...bom.components]) {
      const ref = component['bom-ref'];
      assert.ok(ref && !refs.has(ref), `unique component reference: ${ref}`);
      refs.add(ref);
      assert.ok(component.type && component.name, ref);
      assert.ok(component.scope === undefined || ['required', 'optional', 'excluded'].includes(component.scope), ref);
      assert.equal(component.licenses.length, 1, ref);
      const [{ expression }] = component.licenses;
      assert.ok(typeof expression === 'string' && expression.length > 0, ref);
      assert.doesNotMatch(expression, copyleft, ref);
      assert.doesNotMatch(wholeName(component), forbidden, ref);
    }

    const dependencyRefs = new Set();
    for (const { ref, dependsOn } of bom.dependencies) {
      assert.ok(refs.has(ref) && !dependencyRefs.has(ref), ref);
      dependencyRefs.add(ref);
      assert.ok(Array.isArray(dependsOn), ref);
      assert.equal(new Set(dependsOn).size, dependsOn.length, ref);
      for (const dependency of dependsOn) assert.ok(refs.has(dependency), `${ref} → ${dependency}`);
    }
    assert.ok(dependencyRefs.has(bom.metadata.component['bom-ref']));

    const rust = bom.components.filter(component => /^pkg:cargo\//.test(component.purl ?? '')
      && component.externalReferences?.some(ref => ref.type === 'distribution' && ref.url.startsWith('https://crates.io/')));
    const registryPurls = new Set(rust.map(component => component.purl));
    assert.equal(rust.length, expectedCrates);
    assert.equal(registryPurls.size, expectedCrates);
    assert.equal(Number(metadata['athena:registry-component-count']), expectedCrates);
    for (const purl of ['pkg:cargo/tauri@2.12.7', 'pkg:cargo/wasmtime@51.0.1',
      'pkg:cargo/rusqlite@0.43.0', 'pkg:cargo/libsqlite3-sys@0.40.0', 'pkg:cargo/chrono@0.4.45']) {
      assert.ok(registryPurls.has(purl), purl);
    }
    assert.ok(!registryPurls.has('pkg:cargo/libsqlite3-sys@0.36.0'));
    assert.ok(!bom.components.some(component => component.name === 'athena-cli'));
    const byName = new Map(bom.components.map(component => [wholeName(component), component]));
    for (const [name, version, expression] of [
      ['athena-desktop', releaseVersion, 'Apache-2.0'],
      ['athena-sandbox', '0.0.1', 'Apache-2.0'],
      ['wasmtime', '51.0.1', 'Apache-2.0 WITH LLVM-exception'],
      ['CPython WASI', '3.15.2', 'PSF-2.0 AND Python-2.0'],
      ['QuickJS-ng WASI', '0.18.0', 'MIT'],
      ['pdfjs-dist', '6.5.438', 'Apache-2.0'],
      ['Lucide', '1.8.0', 'ISC'],
      ['Feather', undefined, 'MIT'],
      ['@yanaire/athena', releaseVersion, 'Apache-2.0'],
    ]) {
      const component = byName.get(name);
      assert.equal(component?.version, version, name);
      assert.deepEqual(component?.licenses, [{ expression }], name);
    }

    const mpl = new Map();
    for (const component of rust) {
      const { purl, name, version } = component;
      const checksum = hash(component, 'SHA-256');
      const url = distribution(component);
      assert.equal(purl, `pkg:cargo/${name}@${encodeURIComponent(version)}`);
      assert.equal(url, `https://crates.io/api/v1/crates/${name}/${version}/download`, purl);
      assert.match(checksum, /^[0-9a-f]{64}$/, purl);
      const properties = props(component);
      const shippedLocks = ['src-tauri', 'sandbox'].filter(graph => properties[`athena:cargo:${graph}:lockfile`]);
      assert.ok(shippedLocks.length, purl);
      for (const graph of shippedLocks) {
        const prefix = `athena:cargo:${graph}`;
        const lockfile = properties[`${prefix}:lockfile`];
        assert.equal(lockfile, `${graph}/Cargo.lock`, purl);
        assert.equal(properties[`${prefix}:manifest`], `${graph}/Cargo.toml`, purl);
        assert.equal(checksum, locks.get(lockfile).get(purl), `${lockfile}: ${purl}`);
        const kinds = JSON.parse(properties[`${prefix}:dep-kinds`]);
        assert.ok(kinds.length && kinds.every(kind => ['normal', 'build', 'dev'].includes(kind)), purl);
        const scope = JSON.parse(properties[`${prefix}:scope`]);
        assert.ok(scope.length && scope.every(kind => ['runtime', 'build', 'dev'].includes(kind)), purl);
      }
      for (const [lockfile, packages] of locks) {
        if (packages.has(purl)) assert.equal(checksum, packages.get(purl), `${lockfile}: ${purl}`);
      }
      if (component.licenses[0].expression.match(/[\w.-]+/g).includes('MPL-2.0')) {
        mpl.set(purl, { checksum, url });
      }
    }
    assert.equal(mplNotices.size, 5);
    assert.deepEqual(mpl, mplNotices);
    assert.deepEqual(JSON.parse(metadata['athena:mpl-2.0-components']).sort(), [...mpl.keys()].sort());
    const histogram = Object.fromEntries(Object.entries(Object.groupBy(bom.components,
      component => component.licenses[0].expression)).map(([license, components]) => [license, components.length]));
    assert.deepEqual(JSON.parse(metadata['athena:license-histogram']), histogram);

    for (const [version, pin] of wasmPins) {
      const component = bom.components.find(entry => entry.version === version && distribution(entry) === pin.url);
      assert.ok(component, pin.url);
      assert.equal(hash(component, 'SHA-256'), pin.checksum, pin.url);
    }
    const [pdfIntegrity] = read('src-tauri/frontend/native-assets/pdfjs/NOTICE.txt')
      .match(/(?<=sha512-)[A-Za-z0-9+/=]+/);
    const pdf = bom.components.find(component => component.version === '6.5.438' && hash(component, 'SHA-512'));
    assert.ok(pdf, 'PDF.js component');
    assert.equal(hash(pdf, 'SHA-512'), Buffer.from(pdfIntegrity, 'base64').toString('hex'));
    const storage = byName.get('athena-windows-private-storage');
    if (target === 'x86_64-pc-windows-msvc') {
      assert.equal(storage?.version, '1.0.0');
      assert.deepEqual(storage.licenses, [{ expression: 'Apache-2.0' }]);
      assert.equal(props(storage)['athena:artifact:framework'], '.NET Framework 4.8');
    } else assert.equal(storage, undefined);
  });
}

test('release npm lock and standalone launcher have no production dependencies', () => {
  const { packages } = json('package-lock.json');
  for (const manifest of [packages[''], json('package.json'), json('packages/launcher/package.json')]) {
    for (const field of ['dependencies', 'optionalDependencies', 'peerDependencies', 'bundleDependencies', 'bundledDependencies']) {
      assert.deepEqual(Object.keys(manifest[field] ?? {}), [], `${manifest.name} ${field}`);
    }
  }
  for (const [path, pkg] of Object.entries(packages)) {
    if (path === '') continue;
    assert.equal(pkg.dev, true, path);
    assert.doesNotMatch(path.split('node_modules/').at(-1), forbidden);
  }
});
