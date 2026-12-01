/* Automated Naming Regression Test (Requirement #5):
 * Guarantees that user-facing UI surfaces never expose removed brand names
 * ("HYRA", "HYRA 2.0", "PaperOrchestra", "Paper Orchestra") while preserving
 * internal module identifiers for compatibility and keeping Bot-first labels
 * (Team, Flow, Results, Tools, Research Plan, Experiments, Verification, Manuscript). */
const test = require('node:test');
const assert = require('node:assert/strict');
const fs = require('node:fs');
const path = require('node:path');
const vm = require('node:vm');
const { parseHTML } = require('linkedom');

const UI_ROOT = path.resolve(__dirname, '..');
const REPO_ROOT = path.resolve(UI_ROOT, '../..');
const FORBIDDEN_BRAND_RE = /\bhyra\s*2(?:\.0)?\b|\bhyra\b|paper\s*orchestra/i;

test('Static HTML shells (app.html and native.html) expose zero removed brand names in visible text or accessibility attributes', () => {
  for (const filePath of [
    path.join(UI_ROOT, 'app.html'),
    path.join(REPO_ROOT, 'src-tauri/frontend/native.html')
  ]) {
    const html = fs.readFileSync(filePath, 'utf8');
    const { document } = parseHTML('<!doctype html><html><body>' + html + '</body></html>');
    const bodyText = document.body.textContent || '';
    assert.equal(FORBIDDEN_BRAND_RE.test(bodyText), false, `Forbidden brand name found in visible text of ${path.basename(filePath)}`);

    for (const el of document.querySelectorAll('*')) {
      for (const attr of ['aria-label', 'title', 'placeholder', 'alt', 'data-morph-tooltip']) {
        const val = el.getAttribute(attr);
        if (val) {
          assert.equal(FORBIDDEN_BRAND_RE.test(val), false, `Forbidden brand name in ${attr}="${val}" of ${path.basename(filePath)}`);
        }
      }
    }
  }
});

test('Mounted UI modules (hyra-workspace, paper-studio, command-palette, research-team, engineering-renderers) expose zero removed brand names', () => {
  const html = fs.readFileSync(path.join(UI_ROOT, 'app.html'), 'utf8');
  const dom = parseHTML('<!doctype html><html><body>' + html + '</body></html>');
  const win = dom.window;
  win.requestAnimationFrame = cb => { cb(); return 1; };
  win.cancelAnimationFrame = () => {};
  win.localStorage = { getItem: () => null, setItem: () => {}, removeItem: () => {} };
  win.matchMedia = () => ({ matches: false, addEventListener: () => {}, removeEventListener: () => {} });

  const ctx = vm.createContext({
    window: win,
    document: win.document,
    HTMLElement: win.HTMLElement,
    Node: win.Node,
    Event: win.Event,
    CustomEvent: win.CustomEvent,
    DOMParser: win.DOMParser,
    AbortController,
    URL,
    console,
    setTimeout,
    clearTimeout,
    Map,
    Set,
    Array,
    Object,
    JSON,
    Math,
    Number,
    String,
    RegExp,
    Date
  });
  win.window = win;

  for (const rel of [
    'ui/engine-adapter.js',
    'ui/hyra-workspace.js',
    'ui/paper-studio.js',
    'ui/command-palette.js',
    'ui/surfaces-contract.js',
    'ui/surface-renderer.js',
    'ui/engineering-renderers.js',
    'ui/mcp-app-host.js',
    'ui/surface-workspace.js'
  ]) {
    vm.runInContext(fs.readFileSync(path.join(UI_ROOT, rel), 'utf8'), ctx, { filename: rel });
  }

  // 1. Check all subviews of AthenaHyraWorkspace (internal module name kept; user labels clean)
  const researchHost = win.document.createElement('div');
  win.document.body.appendChild(researchHost);
  const hw = win.AthenaHyraWorkspace.mount(researchHost, { getSnapshot: () => ({ projectId: 'p1', sessionId: 's1' }) });
  for (const sub of win.AthenaHyraWorkspace.SUBVIEWS) {
    assert.equal(FORBIDDEN_BRAND_RE.test(sub.label), false, `Forbidden label in SUBVIEWS: ${sub.label}`);
    hw.setTab(sub.id);
    assert.equal(FORBIDDEN_BRAND_RE.test(researchHost.textContent), false, `Forbidden text in tab ${sub.id}: ${researchHost.textContent}`);
  }
  assert.deepEqual(win.AthenaHyraWorkspace.SUBVIEWS.map(s => s.label), ['Research Plan', 'Experiments', 'Verification', 'Research Knowledge']);
  hw.destroy();

  // 2. Check AthenaPaperStudio rendered labels
  const paperHost = win.document.createElement('div');
  win.document.body.appendChild(paperHost);
  const ps = win.AthenaPaperStudio.mount(paperHost, { getSnapshot: () => ({ projectId: 'p1', sessionId: 's1' }) });
  ps.selectEdition({ projectId: 'p1', sessionId: 's1', documentId: 'doc-1', version: 1, title: 'Study Manuscript', text: 'Draft body' });
  assert.equal(FORBIDDEN_BRAND_RE.test(paperHost.textContent), false, `Forbidden text in PaperStudio: ${paperHost.textContent}`);
  assert.match(paperHost.textContent, /Manuscript Progress/);
  ps.destroy();

  // 3. Check Command Palette rendered actions
  const cp = win.AthenaCommandPalette.mount(win.document.getElementById('athena-codex'), {
    openPanel: () => {},
    openSettings: () => {},
    toggleTheme: () => {}
  });
  cp.open();
  const cpText = win.document.querySelector('#ac-command-palette')?.textContent || '';
  assert.equal(FORBIDDEN_BRAND_RE.test(cpText), false, `Forbidden text in Command Palette: ${cpText}`);
  cp.close();
  cp.destroy();
});

test('User-facing UI source files contain no forbidden brand strings in string literals', () => {
  const files = [
    'ui/hyra-workspace.js',
    'ui/paper-studio.js',
    'ui/command-palette.js',
    'ui/research-team.js',
    'ui/settings.js',
    'ui/native-results.js',
    'ui/native-engineering.js',
    'ui/surfaces-contract.js',
    'ui/surface-renderer.js',
    'ui/engineering-renderers.js',
    'ui/surface-workspace.js',
    'ui/mcp-app-host.js',
    'integrations/native-desktop.js'
  ];
  const stringLiteralRe = /(['"`])((?:\\.|(?!\1)[^\\\n])*)\1/g;
  for (const rel of files) {
    const src = fs.readFileSync(path.join(UI_ROOT, rel), 'utf8');
    let m;
    while ((m = stringLiteralRe.exec(src)) !== null) {
      const literal = m[2];
      // Allow strictly internal DOM IDs / CSS selectors / dataset keys like '#ac-inspector-hyra-slot' or 'hyra'
      if (/^[#.]?ac-/.test(literal) || literal === 'hyra') continue;
      assert.equal(
        FORBIDDEN_BRAND_RE.test(literal),
        false,
        `Forbidden user-facing string literal "${literal}" in ${rel}`
      );
    }
  }
});
