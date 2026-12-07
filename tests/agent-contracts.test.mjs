import test from 'node:test';
import assert from 'node:assert/strict';
import { execFileSync, spawnSync } from 'node:child_process';
import { createHash } from 'node:crypto';
import { copyFileSync, existsSync, mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { dirname, join, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';

const root = resolve(dirname(fileURLToPath(import.meta.url)), '..');
const checker = join(root, 'scripts/check-agent-contracts.mjs');
const inventoryPath = join(root, 'docs/agent-text-inventory.json');
const copyFixture = fixture => {
  const paths = execFileSync('git', ['ls-files', '-z', '--cached', '--others', '--exclude-standard'], { cwd: root }).toString().split('\0').filter(Boolean);
  for (const path of paths) {
    const inScope = /^(?:crates\/[^/]+\/(?:Cargo\.toml$|src\/)|src-tauri\/src\/|src-tauri\/frontend\/|sandbox\/src\/|native\/|packages\/launcher\/|skills\/|scripts\/|examples\/plugins\/|athena-backend-handoff\/athena-codex-ui\/(?:ui\/|integrations\/|motion\/))/.test(path);
    const source = /\.(?:rs|js|mjs|cjs|ts|tsx|jsx|py|cs|html|json|toml|ya?ml|sh|ps1|pem|key)$/.test(path) || /^skills\/[^/]+\/SKILL\.md$/.test(path);
    if (!(inScope && source) && !['Cargo.toml', 'package.json', 'sandbox/Cargo.toml', 'sandbox/Cargo.lock', 'src-tauri/Cargo.toml', 'src-tauri/tauri.conf.json', 'athena-backend-handoff/athena-codex-ui/build.py', 'athena-backend-handoff/athena-codex-ui/app.js'].includes(path)) continue;
    const destination = join(fixture, path);
    mkdirSync(dirname(destination), { recursive: true });
    copyFileSync(join(root, path), destination);
  }
};
const isInstruction = path => /\.(?:md|markdown|mdc)$/i.test(path)
  || /(^|\/)(?:AGENTS|CLAUDE|GEMINI|COPILOT-INSTRUCTIONS)(?:\.override)?(?:\.(?:markdown|txt|mdc|rules))?$/i.test(path)
  || /(^|\/)\.(?:rules|cursorrules|windsurfrules|clinerules)$/i.test(path)
  || /(?:^|\/)(?:rules|\.rules|\.clinerules)\/(?:[^/]+\/)*[^/.]+(?:\.(?:md|markdown|txt|mdc|rules))?$/i.test(path);
const run = target => {
  const result = spawnSync(process.execPath, [checker, '--root', target], { encoding: 'utf8' });
  assert.equal(result.signal, null);
  let report;
  try { report = JSON.parse(result.stdout); } catch { assert.fail(`Invalid checker JSON: ${result.stdout}\n${result.stderr}`); }
  assert.equal(typeof report.ok, 'boolean');
  assert.ok(Array.isArray(report.checks));
  assert.equal(result.status, report.ok ? 0 : 1, result.stderr);
  return report;
};
const check = (report, id) => {
  const matches = report.checks.filter(item => item.id === id);
  assert.equal(matches.length, 1, `Expected exactly one ${id} check`);
  assert.equal(typeof matches[0].ok, 'boolean');
  return matches[0].ok;
};
const ids = ['unsafe-workspace-root', 'wasmtime-lock', 'csp', 'research-provenance', 'skill-frontmatter', 'skill-byte-budget', 'skill-catalog-integrity', 'version-sync', 'hardcoded-secrets', 'oauth-scraping', 'publication-byte-budget'];

test('instruction discovery excludes code and includes nested rules', () => {
  for (const path of ['ui/agents.js', 'ui/agents.css', 'gemini.rs']) assert.equal(isInstruction(path), false, path);
  for (const path of ['AGENTS', 'AGENTS.override.md', 'CLAUDE.txt', '.clinerules', '.claude/rules/nested/policy.md', '.roo/rules/guidance', '.cursor/rules/ui.mdc', '.rules/nested/policy.txt']) assert.equal(isInstruction(path), true, path);
});

test('CLI reports all contracts passing on the repository', () => {
  const report = run(root);
  assert.equal(report.ok, true, JSON.stringify(report.checks.filter(item => !item.ok)));
  for (const id of ids) assert.equal(check(report, id), true, id);
});

test('inventory independently covers repository text and matches its sources and summary', () => {
  const inventory = JSON.parse(readFileSync(inventoryPath, 'utf8'));
  assert.ok(inventory.baseline);
  assert.ok(inventory.scope);
  assert.ok(Array.isArray(inventory.files));
  const listed = inventory.files.map(file => file.path);
  assert.equal(new Set(listed).size, listed.length, 'duplicate inventory paths');
  const gitFiles = execFileSync('git', ['ls-files', '-z', '--cached', '--others', '--exclude-standard'], { cwd: root }).toString().split('\0').filter(Boolean);
  // Git for Windows commonly expands index LF to CRLF. Compare the repository bytes in that checkout.
  const autocrlf = spawnSync('git', ['config', '--get', 'core.autocrlf'], { cwd: root, encoding: 'utf8' }).stdout.trim();
  const expanded = new Set();
  if (autocrlf === 'true') {
    for (const entry of execFileSync('git', ['ls-files', '--eol', '-z'], { cwd: root }).toString().split('\0')) {
      const match = /^i\/lf\s+w\/crlf\s+[^\t]*\t([\s\S]+)$/.exec(entry);
      if (match) expanded.add(match[1]);
    }
  }
  const discovered = gitFiles.filter(path => existsSync(join(root, path)) && isInstruction(path));
  assert.deepEqual([...listed].sort(), [...new Set(discovered)].sort(), 'inventory paths differ from independently discovered files');
  const categories = {};
  const classifications = { restates_code: 0, mechanically_enforceable: 0, irreducible_judgment: 0 };
  const excerptBytes = { ...classifications };
  const uses = {};
  let bytes = 0, claims = 0, contextRecords = 0;
  for (const file of inventory.files) {
    const worktree = readFileSync(join(root, file.path));
    const data = expanded.has(file.path) ? Buffer.from(worktree.toString('utf8').replaceAll('\r\n', '\n')) : worktree;
    const lines = data.toString('utf8').split(/\r?\n/);
    assert.equal(file.bytes, data.length, file.path);
    assert.equal(file.sha256, createHash('sha256').update(data).digest('hex'), file.path);
    assert.ok(typeof file.category === 'string' && file.category, file.path);
    assert.ok(Array.isArray(file.claims) && file.claims.length, file.path);
    categories[file.category] = (categories[file.category] || 0) + 1;
    bytes += data.length;
    const records = [...file.claims, ...(file.context ?? [])].sort((a, b) => a.start - b.start);
    const covered = lines.map(() => []);
    for (const record of records) {
      assert.ok(Number.isInteger(record.start) && Number.isInteger(record.end) && record.start >= 1 && record.start <= record.end && record.end <= lines.length, `${file.path}: invalid range`);
      assert.ok(typeof record.text === 'string' && record.text.trim(), file.path);
      assert.ok(Number.isInteger(record.column) && record.column > 0, file.path);
      const excerpt = record.text.split('\n');
      assert.equal(excerpt.length, record.end - record.start + 1, file.path);
      for (const [index, part] of excerpt.entries()) {
        const n = record.start - 1 + index;
        const offset = index ? 0 : Array.from(lines[n]).slice(0, record.column - 1).join('').length;
        assert.ok(lines[n].startsWith(part, offset), `${file.path}:${n + 1}: invalid source excerpt`);
        covered[n].push([offset, offset + part.length]);
      }
    }
    contextRecords += file.context?.length ?? 0;
    for (const claim of file.claims) {
      assert.ok(Object.hasOwn(classifications, claim.classification), `${file.path}:${claim.start}: invalid classification`);
      if (claim.classification === 'mechanically_enforceable') assert.ok(ids.includes(claim.check), `${file.path}:${claim.start}: unknown check`);
      if (claim.classification === 'restates_code') assert.ok(gitFiles.includes(claim.source?.replace(/:\d+$/, '')), `${file.path}:${claim.start}: missing implementation source`);
      if (claim.classification === 'irreducible_judgment') uses[claim.use] = (uses[claim.use] || 0) + 1;
      classifications[claim.classification]++;
      excerptBytes[claim.classification] += Buffer.byteLength(claim.text);
      claims++;
    }
    let fenced = false;
    let frontmatter = lines[0] === '---';
    for (let index = 0; index < lines.length; index++) {
      const line = lines[index].trim();
      if (frontmatter) {
        if (index > 0 && line === '---') frontmatter = false;
        continue;
      }
      if (/^(`{3,}|~{3,})/.test(line)) { fenced = !fenced; continue; }
      if (fenced || !line || /^#{1,6}(?:\s|$)/.test(line) || /^[\s|:*=\-_]+$/.test(line) || (line.startsWith('<!--') && line.endsWith('-->')) || /^!?\[[^\]]*\]\([^)]*\)$/.test(line) || (line.includes('|') && /^\s*\|?[\s:|-]+\|?\s*$/.test(lines[index + 1] || '') && /-/.test(lines[index + 1] || ''))) continue;
      const uncovered = lines[index].split('');
      for (const [start, end] of covered[index]) uncovered.fill(' ', start, end);
      assert.ok(!/[\p{L}\p{N}]/u.test(uncovered.join('')), `${file.path}:${index + 1}: uncovered prose`);
    }
  }
  assert.equal(inventory.summary.total_files, inventory.files.length);
  assert.equal(inventory.summary.total_bytes, bytes);
  assert.equal(inventory.summary.total_claims, claims);
  assert.deepEqual(inventory.summary.by_category, categories);
  assert.deepEqual(inventory.summary.by_classification, classifications);
  assert.deepEqual(inventory.summary.irreducible_by_use, uses);
  assert.deepEqual(inventory.summary.claim_excerpt_bytes_by_classification, excerptBytes);
  assert.equal(inventory.summary.context_records, contextRecords);
  assert.equal(inventory.summary.source_bytes_outside_claim_excerpts, bytes - Object.values(excerptBytes).reduce((a, b) => a + b));
});

test('CLI detects contract regressions in isolated copies', async t => {
  const cases = [
    ['unsafe-workspace-root', 'crates/athena-core/src/lib.rs', s => s.replace('#![forbid(unsafe_code)]', '')],
    ['wasmtime-lock', 'sandbox/Cargo.lock', s => s.replace(/(name = "wasmtime"\nversion = ")[^"]+/, (_, prefix) => `${prefix}0.0.0`)],
    ['csp', 'src-tauri/tauri.conf.json', s => s.replace('connect-src ipc:', 'connect-src https: ipc:')],
    ['csp', 'athena-backend-handoff/athena-codex-ui/build.py', s => s.replace('script-src', "script-src 'unsafe-eval'")],
    ['csp', 'src-tauri/tauri.conf.json', s => s.replace("default-src 'none'", "default-src *")],
    ['csp', 'athena-backend-handoff/athena-codex-ui/build.py', s => {
      assert.ok(s.includes("default-src \\'none\\'"));
      return `${s.replace("default-src \\'none\\'", "default-src *")}\n# Decoy: default-src 'none'\n`;
    }],
    ['research-provenance', 'athena-backend-handoff/athena-codex-ui/ui/research-board.js', s => `${s}\nconst FABRICATED_RESULTS = [];\n`],
    ['research-provenance', 'crates/athena-research/src/lib.rs', s => `${s}\nconst FABRICATED_RESULTS: [u8; 0] = [];\n`],
    ['research-provenance', 'crates/athena-research/src/autonomous/dataset.rs', s => s.replace('self.origin == DataOrigin::Synthetic', 'false')],
    ['research-provenance', 'crates/athena-research/src/autonomous/dataset.rs', s => s.replace(/(self\.origin == DataOrigin::Synthetic\s*)\|\|/, '$1&&')],
    ['skill-frontmatter', 'skills/athena-data-quality/SKILL.md', s => s.replace(/^---/, 'invalid')],
    ['skill-frontmatter', 'skills/athena-data-quality/SKILL.md', s => s.replace(/^description:.+$/m, 'description: # empty')],
    ['skill-byte-budget', 'skills/athena-data-quality/SKILL.md', s => `${s}\n${'가'.repeat(25000)}`],
    ['skill-catalog-integrity', 'skills/catalog.json', s => `${s}\n`],
    ['publication-byte-budget', 'crates/athena-storage/src/publication.rs', s => s.replace('8 * 1024 * 1024;', '9 * 1024 * 1024;')],
    ['publication-byte-budget', 'crates/athena-storage/src/publication.rs', s => s.replace('bytes.len() > MAX_PUBLICATION_BYTES', 'false')],
    ['version-sync', 'package.json', s => {
      const value = JSON.parse(s);
      const parts = value.version.split('.').map(Number);
      parts[2]++;
      value.version = parts.join('.');
      return JSON.stringify(value);
    }],
    ['hardcoded-secrets', 'src-tauri/src/native/provider_settings.rs', s => `${s}\n// sk-proj-${'A'.repeat(32)}\n`],
    ['hardcoded-secrets', 'athena-backend-handoff/athena-codex-ui/ui/research-board.js', s => `${s}\nconst OPENAI_API_KEY = 'canary-unshaped-credential';\n`],
    ['oauth-scraping', 'src-tauri/src/native/provider_settings.rs', s => `${s}\nlet x = path.join(".codex/auth.json");\n`],
    ['wasmtime-lock', 'sandbox/Cargo.lock', () => null],
    ['csp', 'src-tauri/tauri.conf.json', () => null],
    ['skill-frontmatter', 'skills/athena-data-quality/SKILL.md', () => null],
  ];
  const fixture = mkdtempSync(join(tmpdir(), 'agent-contracts-'));
  try {
    copyFixture(fixture);
    const baseline = run(fixture);
    assert.ok(baseline.ok, JSON.stringify(baseline.checks.filter(item => !item.ok)));
    for (const [id, path, mutate] of cases) {
      await t.test(`${id}: ${path}`, () => {
        const target = join(fixture, path);
        const before = readFileSync(target, 'utf8');
        try {
          const after = mutate(before);
          assert.notEqual(after, before, `Fixture mutation did not change ${path}`);
          if (after === null) rmSync(target); else writeFileSync(target, after);
          const report = run(fixture);
          assert.equal(report.ok, false, `${id} unexpectedly passed`);
          assert.equal(check(report, id), false, `${id} unexpectedly passed`);
          if (id === 'hardcoded-secrets') {
            const finding = report.checks.find(item => item.id === id).findings.find(item => item.path === path);
            assert.ok(finding?.line > 0, 'credential finding must locate the affected source');
            assert.doesNotMatch(JSON.stringify(report), /A{32}|canary-unshaped-credential/);
          }
        } finally { writeFileSync(target, before); }
      });
    }
    await t.test('auto-discovered Rust binaries inherit the workspace contract', () => {
      const bin = join(fixture, 'crates/athena-core/src/bin/agent_contract_probe.rs');
      mkdirSync(dirname(bin), { recursive: true });
      const source = 'fn main() {}\n';
      writeFileSync(bin, source);
      assert.equal(check(run(fixture), 'unsafe-workspace-root'), false);
      writeFileSync(bin, '#![forbid(unsafe_code)]\n' + source);
      assert.equal(run(fixture).ok, true);
    });
  } finally { rmSync(fixture, { recursive: true, force: true }); }
});

test('disclosed synthetic examples are not fabricated production results', () => {
  const fixture = mkdtempSync(join(tmpdir(), 'agent-contracts-'));
  try {
    copyFixture(fixture);
    const path = join(fixture, 'athena-backend-handoff/athena-codex-ui/ui/research-board.js');
    writeFileSync(path, `${readFileSync(path, 'utf8')}\n// Explicitly disclosed synthetic example data for documentation.\n`);
    const rustPath = join(fixture, 'crates/athena-research/src/lib.rs');
    writeFileSync(rustPath, `${readFileSync(rustPath, 'utf8')}\n#[cfg(test)]\nmod checker_fixture { const FABRICATED_RESULTS: [u8; 0] = []; }\n`);
    const report = run(fixture);
    assert.ok(report.ok, JSON.stringify(report.checks.filter(item => !item.ok)));
  } finally { rmSync(fixture, { recursive: true, force: true }); }
});
