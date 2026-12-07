#!/usr/bin/env node
import { createHash } from 'node:crypto';
import { readFileSync, readdirSync, realpathSync } from 'node:fs';
import { extname, isAbsolute, relative, resolve, sep } from 'node:path';
import { fileURLToPath } from 'node:url';

const ui = 'athena-backend-handoff/athena-codex-ui';
const tauri = 'src-tauri/tauri.conf.json';
const catalogPath = 'skills/catalog.json';
const skillPackage = 'crates/athena-storage/src/extensions/package.rs';
const skillPackageModule = 'crates/athena-storage/src/extensions.rs';
let root;

class ContractError extends Error {}

function requireContract(condition, message) {
  if (!condition) throw new ContractError(message);
}

function location(path, optional = false) {
  try {
    const target = realpathSync(resolve(root, path));
    const rel = relative(root, target);
    requireContract(!isAbsolute(rel) && rel !== '..' && !rel.startsWith('..' + sep), path + ': outside fixture root');
    return target;
  } catch (error) {
    if (optional && error.code === 'ENOENT') return null;
    if (error.code === 'ENOENT') throw new ContractError(path + ': missing input');
    throw error;
  }
}

function read(path) {
  try {
    const content = readFileSync(location(path));
    return new TextDecoder('utf-8', { fatal: true, ignoreBOM: true }).decode(content);
  } catch (error) {
    if (error instanceof ContractError) throw error;
    throw new ContractError(path + ': cannot read UTF-8 input');
  }
}

function json(path) {
  const content = read(path);
  try {
    return JSON.parse(content);
  } catch {
    throw new ContractError(path + ': invalid JSON');
  }
}

function directory(path, optional = false) {
  try {
    const target = location(path, optional);
    return target ? readdirSync(target, { withFileTypes: true }).sort((a, b) => a.name.localeCompare(b.name, 'en')) : [];
  } catch (error) {
    if (error instanceof ContractError) throw error;
    throw new ContractError(path + ': cannot read directory');
  }
}

function walk(path, accepts) {
  const files = [];
  for (const entry of directory(path)) {
    const child = path + '/' + entry.name;
    if (entry.isDirectory() && !/^(?:tests?|fixtures?|__tests__|target|node_modules|pdfjs)$/.test(entry.name)) {
      files.push(...walk(child, accepts));
    } else if (entry.isFile() && accepts(child)) {
      files.push(child);
    } else if (entry.isSymbolicLink()) {
      throw new ContractError(child + ': symbolic link in scan directory');
    }
  }
  return files;
}

function section(content, title) {
  return content.split(/^(?=\[)/m)
    .find(part => part.split('\n', 1)[0].trimEnd() === '[' + title + ']') ?? '';
}

function members() {
  const workspace = section(read('Cargo.toml').replace(/\r\n/g, '\n').replace(/#[^\n]*/g, ''), 'workspace');
  const list = workspace.match(/^members\s*=\s*\[([^\]]*)\]/m)?.[1];
  requireContract(list, 'Cargo.toml: expected literal workspace member list');
  const paths = list.split(',').map(entry => entry.trim()).filter(Boolean)
    .map(entry => entry.match(/^["']([\w./-]+)["']$/)?.[1]);
  requireContract(paths.length && paths.every(path => path && !path.startsWith('/') && !path.split('/').includes('..')),
    'Cargo.toml: expected nonempty literal workspace member paths');
  return [...new Set(paths)];
}

function crateRoots(member) {
  const manifest = read(member + '/Cargo.toml').replace(/\r\n/g, '\n').replace(/#[^\n]*/g, '');
  const pkg = section(manifest, 'package');
  const lib = section(manifest, 'lib');
  const bins = manifest.split(/^(?=\[)/m).filter(part => /^\[\[bin\]\][ \t]*$/m.test(part.split('\n', 1)[0]));
  const files = new Set(directory(member + '/src', true)
    .filter(item => item.isFile() || item.isSymbolicLink()).map(item => item.name));
  const autoBins = directory(member + '/src/bin', true);
  const paths = new Set();
  function target(part, fallback) {
    const declaration = part.match(/^path\s*=\s*(.+)$/m);
    const path = declaration ? declaration[1].trim().match(/^["']([\w./-]+)["']$/)?.[1] : fallback;
    requireContract(path && !path.startsWith('/') && !path.split('/').includes('..'), member + '/Cargo.toml: expected a literal target path');
    paths.add(member + '/' + path);
  }

  requireContract(pkg, member + '/Cargo.toml: missing package section');
  if (lib || (files.has('lib.rs') && !/^autolib\s*=\s*false\b/m.test(pkg))) target(lib, 'src/lib.rs');
  for (const bin of bins) {
    const name = bin.match(/^name\s*=\s*["']([\w-]+)["']/m)?.[1];
    const packageName = pkg.match(/^name\s*=\s*["']([\w-]+)["']/m)?.[1];
    const fallback = name === packageName && files.has('main.rs') ? 'src/main.rs'
      : autoBins.some(item => item.isDirectory() && item.name === name) ? 'src/bin/' + name + '/main.rs'
      : 'src/bin/' + name + '.rs';
    target(bin, fallback);
  }
  if (!/^autobins\s*=\s*false\b/m.test(pkg)) {
    if (files.has('main.rs')) paths.add(member + '/src/main.rs');
    for (const item of autoBins) {
      const path = member + '/src/bin/' + item.name;
      if (item.isFile() && extname(path) === '.rs') paths.add(path);
      if (item.isDirectory() && directory(path).some(file => file.name === 'main.rs')) paths.add(path + '/main.rs');
      requireContract(!item.isSymbolicLink(), path + ': symbolic link in Cargo target directory');
    }
  }
  requireContract(paths.size > 0, member + '/Cargo.toml: no lib or bin crate roots found');
  return [...paths];
}

function unsafeRoots() {
  const paths = members().flatMap(crateRoots);
  const findings = [];
  for (const path of paths) {
    const source = rustCode(read(path));
    const header = source.match(/^(?:\s*#!\[[\s\S]*?\])*/)?.[0] ?? '';
    const lintLists = [...header.matchAll(/#!\[\s*forbid\s*\(([^)]*)\)\s*\]/g)];
    if (!lintLists.some(([, list]) => list.split(',').some(lint => lint.trim() === 'unsafe_code'))) {
      findings.push({ path, reason: 'missing unconditional crate-root forbid(unsafe_code)' });
    }
  }
  return { scanned: paths.length, paths, findings };
}

function wasmtimeLock() {
  const path = 'sandbox/Cargo.lock';
  const direct = ['wasmtime', 'wasmtime-wasi', 'wiggle'];
  const locked = read(path).split(/^\[\[package\]\]\s*$/m).slice(1).map(block => ({
    name: block.match(/^name\s*=\s*"([^"]+)"\s*$/m)?.[1],
    version: block.match(/^version\s*=\s*"([^"]+)"\s*$/m)?.[1],
  })).filter(pkg => /^(?:wasmtime|wiggle|pulley)(?:-|$)/.test(pkg.name ?? ''));
  const findings = [];
  for (const name of direct) {
    if (locked.filter(pkg => pkg.name === name).length !== 1) {
      findings.push({ path, reason: 'expected one locked ' + name + ' package' });
    }
  }
  if (locked.some(pkg => pkg.version !== '51.0.1')) {
    findings.push({ path, reason: 'Wasmtime, Wiggle and Pulley family lock entries must use 51.0.1' });
  }
  return { scanned: locked.length, findings };
}

function previewCsp(source) {
  const build = source.match(/^def build\s*\([^)]*\)\s*:\r?\n([\s\S]*?)(?=^\S|(?![\s\S]))/m)?.[1] ?? '';
  const start = build.match(/^[ \t]+standalone\s*=\s*\(/m);
  if (!start) return null;
  // shortcut: decode the leading adjacent Python literals, revisit if the preview builds its head dynamically.
  const literal = /\s*(?:#[^\n]*(?:\n|$)\s*)*[fF]?(['"])((?:\\.|(?!\1)[^\\\r\n])*)\1/y;
  literal.lastIndex = start.index + start[0].length;
  let markup = '';
  for (let match; (match = literal.exec(build));) {
    markup += match[2].replace(/\\(['"\\nr])/g, (_, ch) => ({ n: '\n', r: '\r' })[ch] ?? ch);
  }
  const tags = [...markup.matchAll(/<meta\b[^>]*>/gi)]
    .filter(([tag]) => /\bhttp-equiv\s*=\s*(['"])Content-Security-Policy\1/i.test(tag));
  if (tags.length !== 1) return null;
  return tags[0][0].match(/\bcontent\s*=\s*(['"])(.*?)\1/i)?.[2]
    .replace(/&#(?:39|x27);|&apos;/gi, "'") ?? null;
}

function policyIssue(policy, allowedConnections) {
  if (typeof policy !== 'string') return 'cannot read the effective CSP';
  const directives = new Map();
  for (const part of policy.split(';')) {
    if (!part.trim()) continue;
    const [name, ...sources] = part.trim().split(/\s+/);
    const directive = name.toLowerCase();
    if (directives.has(directive)) return 'duplicate CSP directive';
    directives.set(directive, sources);
  }
  const fallback = directives.get('default-src');
  if (fallback?.length !== 1 || fallback[0].toLowerCase() !== "'none'") {
    return "CSP default-src must be 'none'";
  }
  const scripts = ['script-src', 'script-src-elem', 'script-src-attr'].flatMap(name => directives.get(name) ?? []);
  if (scripts.some(source => /^'(?:unsafe-eval|wasm-unsafe-eval|unsafe-inline)'$/i.test(source))) {
    return 'CSP allows unsafe script execution';
  }
  if (directives.get('connect-src')?.some(source => !allowedConnections.includes(source))) {
    return 'CSP connect-src allows a destination outside the baseline local origins';
  }
  return null;
}

function contentPolicy() {
  const path = ui + '/build.py';
  const security = json(tauri)?.app?.security;
  const ipc = ["'none'", 'ipc:', 'http://ipc.localhost'];
  const policies = [
    [path, previewCsp(read(path)), ["'none'", "'self'", 'http://127.0.0.1:*', 'http://localhost:*']],
    [tauri, security?.csp, ipc],
  ];
  if (security?.devCsp != null) policies.push([tauri, security.devCsp, ipc]);
  const findings = [];
  for (const [source, policy, allowedConnections] of policies) {
    const reason = policyIssue(policy, allowedConnections);
    if (reason) findings.push({ path: source, reason });
  }
  return { scanned: policies.length, findings };
}

function skills() {
  const catalog = json(catalogPath);
  requireContract(Array.isArray(catalog?.skills), catalogPath + ': expected a skill list');
  const ids = catalog.skills.map(entry => entry?.id);
  requireContract(ids.length && ids.every(id => typeof id === 'string' && /^[a-z][a-z0-9-]{0,63}$/.test(id))
    && new Set(ids).size === ids.length, catalogPath + ': expected nonempty unique skill IDs');
  const listed = catalog.skills.map(entry => {
    requireContract(entry.path === entry.id + '/SKILL.md', catalogPath + ': invalid skill path');
    const path = 'skills/' + entry.path;
    return { entry, path, body: read(path) };
  });
  const unlisted = walk('skills', path => path.endsWith('/SKILL.md'))
    .filter(path => !listed.some(item => item.path === path));
  return { catalog, listed, unlisted };
}

function skillFrontmatter() {
  const { listed, unlisted } = skills();
  const findings = unlisted.map(path => ({ path, reason: 'skill is absent from the bundled catalog' }));
  for (const { entry, path, body } of listed) {
    const frontmatter = body.match(/^---\nname: ([^\n]+)\n([\s\S]*?)^---\n([\s\S]*)/m);
    // Bundled descriptions have one scalar line. Match the catalog text without interpreting YAML tags.
    const descriptions = [...(frontmatter?.[2] ?? '').matchAll(/^description:\s*([^\n]+)$/gm)];
    const expected = entry.description;
    const scalar = descriptions[0]?.[1].trim();
    if (frontmatter?.index !== 0 || frontmatter[1] !== entry.id || /^name:/m.test(frontmatter[2])
      || typeof expected !== 'string' || !expected.trim() || descriptions.length !== 1
      || ![expected, JSON.stringify(expected), "'" + expected.replaceAll("'", "''") + "'"].includes(scalar)
      || !frontmatter[3].trim()) {
      findings.push({ path, reason: 'expected opening frontmatter with the catalog name and description and a nonempty body' });
    }
  }
  return { scanned: listed.length, findings };
}

const sha256 = value => createHash('sha256').update(value).digest('hex');

function skillCatalogIntegrity() {
  const source = read(skillPackage);
  const { catalog, listed, unlisted } = skills();
  const pin = name => source.match(new RegExp('^const ' + name + ': &str = "([a-f0-9]+)";$', 'm'))?.[1];
  const pinnedBodies = source.match(/^const BODIES:[^\n]*= bodies!\(\s*([\s\S]*?)^\);/m)?.[1] ?? '';
  const expected = [...pinnedBodies.matchAll(/^\s*"([a-z0-9-]+)",?\s*$/gm)].map(([, id]) => id);
  const findings = unlisted.map(path => ({ path, reason: 'skill is absent from the bundled catalog' }));
  if (catalog.id !== 'athena-research-skills' || !expected.length
    || listed.length !== expected.length || !listed.every(({ entry }) => expected.includes(entry.id))
    || sha256(read(catalogPath)) !== pin('CATALOG_SHA')) {
    findings.push({ path: catalogPath, reason: 'catalog bytes or included bodies differ from the Rust loader pin' });
  }
  for (const { entry, path, body } of listed) {
    if (sha256(body) !== entry.sha256 || entry.sourceCommit !== pin('CATALOG_COMMIT') || !entry.sourceCommit) {
      findings.push({ path, reason: 'body bytes or catalog provenance differ from the reviewed pin' });
    }
  }
  return { scanned: listed.length + 1, findings };
}

function skillByteBudget() {
  const { catalog, listed } = skills();
  const limits = [
    [skillPackage, 'MAX_SKILL_BYTES', 64],
    [skillPackageModule, 'MAX_PACKAGE_BYTES', 512],
  ];
  const findings = [];
  for (const [path, name, kibibytes] of limits) {
    if (rustByteLimit(read(path), name) !== kibibytes * 1024) {
      findings.push({ path, reason: name + ' differs from the checked runtime budget' });
    }
  }
  for (const { path, body } of listed) {
    if (Buffer.byteLength(body) > 64 * 1024 || body.includes('\0')) {
      findings.push({ path, reason: 'skill body exceeds 64 KiB or contains a NUL byte' });
    }
  }
  // Manifest::validate counts the compact JSON with inline bodies, including frontmatter.
  const manifest = {
    schemaVersion: catalog.schemaVersion, id: catalog.id, name: catalog.name,
    description: catalog.description, version: catalog.version, mcpServers: [],
    skills: listed.map(({ entry, body }) => ({
      id: entry.id, name: entry.name, description: entry.description, version: entry.version,
      roles: entry.roles, requiredCapabilities: entry.requiredCapabilities, body,
    })),
  };
  const manifestBytes = Buffer.byteLength(JSON.stringify(manifest));
  if (manifestBytes > 512 * 1024) {
    findings.push({ path: catalogPath, reason: 'bundled manifest with inline bodies exceeds 512 KiB' });
  }
  return { scanned: listed.length, manifestBytes, findings };
}

function rustByteLimit(source, name) {
  const declaration = new RegExp('\\bconst\\s+' + name + '\\s*:\\s*usize\\s*=\\s*([0-9_\\s*]+);');
  const value = rustCode(source).match(declaration)?.[1];
  if (!value) return null;
  return value.split('*').reduce((bytes, factor) => bytes * Number(factor.replaceAll('_', '').trim()), 1);
}

function publicationBudget() {
  const path = 'crates/athena-storage/src/publication.rs';
  const source = read(path);
  const validate = rustCode(source).match(/\bfn validate\b[\s\S]*?^}/m)?.[0] ?? '';
  const preservesLimit = rustByteLimit(source, 'MAX_PUBLICATION_BYTES') === 8 * 1024 * 1024
    && /\|\|\s*bytes\.len\(\)\s*>\s*MAX_PUBLICATION_BYTES\s*\{\s*return Err\(invalid\(\)\)/.test(validate);
  return { scanned: 1, findings: preservesLimit ? [] : [{ path, reason: 'expected the 8 MiB cap in publication validation' }] };
}

function versionSync() {
  const paths = ['package.json', 'packages/launcher/package.json', tauri];
  const versions = paths.map(path => json(path)?.version);
  const findings = [];
  if (!versions.every(version => typeof version === 'string' && /^\d+\.\d+\.\d+$/.test(version) && version === versions[0])) {
    findings.push({ reason: 'root npm package, launcher and desktop must share a three-part numeric version' });
  }
  return { scanned: paths.length, paths, findings };
}

const sourceFile = path => /\.(?:rs|js|mjs|cjs|ts|tsx|jsx|py|cs|html|json|toml|ya?ml|sh|ps1|pem|key)$/.test(path)
  && !/(?:^|\/)(?:tests?\.|[^/]*(?:_tests?|\.test|\.spec|_test|[-.]fixture|[-.]test)\.)/i.test(path)
  && !path.endsWith('.min.js');

const blank = value => value.replace(/[^\r\n]/g, ' ');

// Keep offsets while masking strings and comments for the cfg(test) item boundary.
function rustCode(source) {
  return source.replace(/\/(?:\/[^\n]*|\*[\s\S]*?\*\/)|(?:br|cr|r)(#*)"[\s\S]*?"\1|"(?:\\.|[^"\\])*"|'(?:\\.|[^'\\\n])'/g, blank);
}

function withoutRustTests(source) {
  const code = rustCode(source);
  let result = source;
  for (const match of code.matchAll(/^\s*#\[cfg\((?:test|all\(\s*test\s*,[^\n]+\))\)\]\s*(?:#\[[^\]\n]*\]\s*)*(?:(?:pub(?:\([^)]*\))?\s+)?(?:mod|fn|async\s+fn|struct|impl|const|use)\b)([^;{]*)([;{])/gm)) {
    let end = match.index + match[0].length;
    if (match[2] === '{') {
      let depth = 1;
      for (; end < code.length && depth; end++) {
        if (code[end] === '{') depth++;
        if (code[end] === '}') depth--;
      }
      if (depth) continue;
    }
    result = result.slice(0, match.index) + blank(result.slice(match.index, end)) + result.slice(end);
  }
  return result;
}

const emgAcceptance = /^src-tauri\/src\/native\/research_bundle\/emg_acceptance\.(?:rs|py)$/;
function sourceText(path) {
  const source = read(path);
  return path.endsWith('.rs') ? withoutRustTests(source) : source;
}

function scan(paths, rules) {
  requireContract(paths.length > 0, 'no production sources to scan');
  const findings = [];
  for (const path of paths) {
    const source = sourceText(path);
    for (const [reason, rule] of rules) {
      for (const match of source.matchAll(rule)) {
        const line = source.slice(0, match.index).split('\n').length;
        findings.push({ path, line, reason });
      }
    }
  }
  return { scanned: paths.length, findings };
}

function researchProvenance() {
  const dataset = 'crates/athena-research/src/autonomous/dataset.rs';
  const required = [
    'crates/athena-research/src/lib.rs', dataset, 'src-tauri/src/native/research_api.rs',
    'src-tauri/src/native/research_bundle.rs', ui + '/ui/research-board.js', ui + '/integrations/native-desktop.js',
  ];
  for (const path of required) requireContract(read(path).trim(), path + ': empty production source');
  const paths = [
    ...walk('crates/athena-research/src', sourceFile),
    ...walk('src-tauri/src/native', path => sourceFile(path)
      && /^src-tauri\/src\/native\/(?:research|study)/.test(path) && !emgAcceptance.test(path)),
    ...walk(ui + '/ui', path => sourceFile(path) && /(?:research|study|literature|result|paper|manuscript|evidence)/.test(path)),
    ...walk(ui + '/integrations', sourceFile),
  ];
  const result = scan(paths, [
    ['research placeholder or fabricated-output marker',
      /\b(?:fabricated|fake|mock|demo)[_-]?(?:research[_-]?)?(?:results?|measurements?|evidence|citations?|observations?|data(?:sets?)?|records?|papers?)\b/gi],
    ['synthetic output marker',
      /\bsynthetic[_-](?:results?|measurements?|evidence|citations?|observations?|data(?:sets?)?|records?|papers?)\b/gi],
    ['synthetic output marker',
      /\b(?:Synthetic|synthetic)(?:Results?|Measurements?|Evidence|Citations?|Observations?|Data(?:sets?)?|Records?|Papers?)\b/g],
    ['synthetic fallback marker',
      /\b(?:fallback[_-]?synthetic|synthetic[_-]?fallback|undisclosed[_-]?synthetic|fabricated[_-]?as[_-]?real)\b/gi],
  ]);
  const admission = sourceText(dataset).match(/pub\s+fn\s+require_real_data\b[\s\S]*?^\s{4}\}/m)?.[0] ?? '';
  if (!/\bif\s+self\.origin\s*==\s*DataOrigin::Synthetic\s*\|\|\s*self\.preprocessing\.iter\(\)\.any\(/.test(admission)
    || !/step\.name\s*==\s*"source_ingest"\s*&&\s*step\.parameters\["origin"\]\s*==\s*json!\(\s*DataOrigin::Synthetic\s*\)/.test(admission)
    || !/return\s+Err\(\s*EngineError::new\(\s*"synthetic_data_not_real"/.test(admission)) {
    result.findings.push({ path: dataset, reason: 'expected real-data admission guards for direct and source-pinned synthetic provenance' });
  }
  return result;
}

function authSources() {
  const scopes = [
    ...members().map(member => member + '/src'), 'src-tauri/src', 'src-tauri/frontend',
    'sandbox/src', 'native', 'packages/launcher', ui + '/ui', ui + '/integrations',
    ui + '/motion', 'scripts', 'examples/plugins',
  ];
  const anchors = ['crates/athena-providers/src/secret.rs', 'src-tauri/src/native/provider_settings.rs', ui + '/ui/native-provider-settings.js'];
  for (const path of anchors) requireContract(read(path).trim(), path + ': empty production source');
  const sources = scopes.flatMap(path => {
    const files = walk(path, sourceFile).filter(file =>
      !emgAcceptance.test(file) && file !== 'scripts/check-agent-contracts.mjs');
    requireContract(files.length, path + ': no production sources to scan');
    return files;
  });
  return [...sources, ui + '/app.js', ui + '/build.py', tauri, 'package.json', 'Cargo.toml', 'src-tauri/Cargo.toml', 'sandbox/Cargo.toml'];
}

function hardcodedSecrets() {
  return scan(authSources(), [
    ['possible hardcoded provider or access credential',
      /(?<![\w-])(?:sk-(?:(?:proj|svcacct|admin)-)?[A-Za-z0-9_-]{20,}|(?:gh[pousr]_|github_pat_)[A-Za-z0-9_]{30,}|(?:AKIA|ASIA)[A-Z0-9]{16}|AIza[A-Za-z0-9_-]{35}|xox[baprs]-[A-Za-z0-9-]{20,}|ya29\.[A-Za-z0-9_-]{20,})(?![\w-])/g],
    ['possible hardcoded private key', /-----BEGIN (?:[A-Z0-9]+ )*PRIVATE KEY-----/g],
    ['possible hardcoded named credential',
      /\b(?:[\w-]+[_-])?(?:api[_-]?key|client[_-]?secret|access[_-]?token|refresh[_-]?token)\b["']?(?:\s*:\s*&?str)?\s*[:=]\s*(["'\x60])(?!(?:your|example|placeholder|redacted)[_-])[A-Za-z0-9_./+~=-]{8,}\1/gi],
    ['possible hardcoded bearer credential', /["'`]Bearer [A-Za-z0-9._~+/=-]{20,}["'`]/g],
  ]);
}

function oauthScraping() {
  return scan(authSources(), [
    ['external agent credential-store path',
      /(?:\.(?:codex|claude|cursor|config[\\/](?:opencode|github-copilot))[^\r\n]{0,72}(?:[\\/]|["']\)\s*\.\s*join\(\s*["'])(?:\.?(?:auth|credentials|tokens?)\.json|\.credentials)|\.claude\.json|\bCODEX_HOME\b[^\r\n]{0,72}\bauth\.json)\b/gi],
    ['browser session credential access marker', /\bdocument\s*\.\s*cookie\b|\bcookies\.sqlite\b|["'](?:Network\.getAllCookies|Storage\.getCookies)["']/gi],
    ['browser token storage access marker', /\b(?:localStorage|sessionStorage)\.getItem\(\s*["'](?:access[_-]?token|refresh[_-]?token|session[_-]?token)["']/gi],
    ['private OAuth session endpoint', /\b(?:chatgpt\.com|chat\.openai\.com)\/api\/auth\/session\b/gi],
  ]);
}

const checks = [
  ['unsafe-workspace-root', unsafeRoots],
  ['wasmtime-lock', wasmtimeLock],
  ['csp', contentPolicy],
  ['research-provenance', researchProvenance],
  ['skill-frontmatter', skillFrontmatter],
  ['skill-byte-budget', skillByteBudget],
  ['publication-byte-budget', publicationBudget],
  ['skill-catalog-integrity', skillCatalogIntegrity],
  ['version-sync', versionSync],
  ['hardcoded-secrets', hardcodedSecrets],
  ['oauth-scraping', oauthScraping],
];

function report(results) {
  const ok = results.every(check => check.ok);
  console.log(JSON.stringify({ ok, checks: results }, null, 2));
  process.exitCode = ok ? 0 : 1;
}

const args = process.argv.slice(2);
if (args.length && (args.length !== 2 || args[0] !== '--root' || !args[1] || args[1].startsWith('--'))) {
  report([{ id: 'arguments', ok: false, findings: [{ reason: 'Usage: node scripts/check-agent-contracts.mjs [--root <path>]' }] }]);
} else {
  const candidate = args.length ? resolve(args[1]) : fileURLToPath(new URL('..', import.meta.url));
  try {
    root = realpathSync(candidate);
  } catch {
    root = candidate;
  }
  report(checks.map(([id, check]) => {
    try {
      const result = check();
      return { id, ok: result.findings.length === 0, ...result };
    } catch (error) {
      const reason = error instanceof ContractError ? error.message : 'check could not inspect its repository inputs';
      return { id, ok: false, findings: [{ reason }] };
    }
  }));
}
