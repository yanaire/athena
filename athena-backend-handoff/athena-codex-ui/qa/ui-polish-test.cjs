'use strict';
const test = require('node:test');
const assert = require('node:assert/strict');
const fs = require('node:fs');
const path = require('node:path');
const vm = require('node:vm');
const { parseHTML } = require('linkedom');

const UI_ROOT = path.resolve(__dirname, '..');

function loadScript(window, relPath) {
  const code = fs.readFileSync(path.join(UI_ROOT, relPath), 'utf8');
  vm.runInContext(code, vm.createContext(window), { filename: relPath });
}

test('AthenaMarkdown safely renders headings, code, tables, math, images, and blocks XSS', () => {
  const dom = parseHTML('<!doctype html><html><body></body></html>');
  const win = dom.window;
  win.window = win;
  loadScript(win, 'ui/markdown.js');
  const md = win.AthenaMarkdown;
  assert.ok(md && typeof md.render === 'function');

  const input = [
    '# RC Filter Analysis',
    '',
    'Cutoff frequency: $f_c = \\frac{1}{2\\pi R C}$ and cost is $100.',
    '',
    '```python',
    'fc = 1 / (2 * 3.14159 * 1000 * 100e-9)',
    'print(fc)',
    '```',
    '',
    '| Parameter | Value |',
    '| --- | --- |',
    '| R | 1 kΩ |',
    '| C | 100 nF |',
    '',
    '<script>alert(1)</script> [bad](javascript:alert(1)) [ok](https://example.com) ![plot](data:image/png;base64,AAAA)'
  ].join('\n');

  const html = md.render(input);
  assert.match(html, /<h1 class="ac-md-h1">RC Filter Analysis<\/h1>/);
  assert.match(html, /class="ac-md-math"/);
  assert.match(html, /class="ac-md-frac"/);
  assert.match(html, /cost is \$100\./);
  assert.match(html, /class="ac-md-code-block"/);
  assert.match(html, /data-ac-copy-code/);
  assert.match(html, /class="ac-md-table-wrap"/);
  assert.match(html, /href="https:\/\/example\.com"/);
  assert.match(html, /class="ac-md-image"/);
  assert.ok(!html.includes('<script>'), 'raw script tags must be escaped');
  assert.ok(!html.includes('javascript:alert'), 'javascript: URLs must be blocked');
});

test('nested quotes bound DOM depth, retain escaped text and inherit the conversation media policy', () => {
  const win = parseHTML('<html><body></body></html>').window;
  loadScript(win, 'ui/markdown.js');
  const render = win.AthenaMarkdown.render;
  const ordinary = render('> > **answer** ![figure](https://example.org/image) [source](https://example.org)', { externalMedia: false });
  assert.equal((ordinary.match(/<blockquote /g) || []).length, 2);
  assert.match(ordinary, /<strong>answer<\/strong>/);
  assert.doesNotMatch(ordinary, /<(?:img|a) /);
  const nested = render('>'.repeat(10_000) + ' <quoted>\n\nnext paragraph');
  assert.equal((nested.match(/<blockquote /g) || []).length, 16);
  assert.match(nested, /&lt;quoted&gt;/);
  assert.match(nested, /next paragraph/);
});

test('AthenaSettings persists Light/Dark/System theme without losing existing preferences', () => {
  const dom = parseHTML('<!doctype html><html><body><div id="athena-codex"></div></body></html>');
  const win = dom.window;
  win.window = win;
  const store = new Map([
    ['athena.ui.settings.v1', JSON.stringify({ textSize: 'large', reducedMotion: true, defaultSideView: 'workflow', sendKey: 'mod-enter' })]
  ]);
  win.localStorage = {
    getItem: key => (store.has(key) ? store.get(key) : null),
    setItem: (key, val) => store.set(key, String(val))
  };
  win.matchMedia = () => ({ matches: true, addEventListener() {}, removeEventListener() {} });
  win.CustomEvent = class CustomEvent extends win.Event {
    constructor(type, init = {}) { super(type, init); this.detail = init.detail; }
  };
  if (win.HTMLSelectElement) {
    Object.defineProperty(win.HTMLSelectElement.prototype, 'value', {
      configurable: true,
      get() { return this._val ?? ''; },
      set(v) { this._val = String(v); }
    });
  }

  loadScript(win, 'ui/settings.js');
  const root = win.document.getElementById('athena-codex');
  const api = win.AthenaSettings.mount(root);

  // Existing preferences preserved; default theme is light
  assert.equal(api.getState().textSize, 'large');
  assert.equal(api.getState().reducedMotion, true);
  assert.equal(api.getState().defaultSideView, 'workflow');
  assert.equal(api.getState().sendKey, 'mod-enter');
  assert.equal(api.getState().theme, 'light');
  assert.equal(root.dataset.theme, 'light');

  // Switch to dark
  root.querySelector('[data-ast-theme="dark"]').click();
  assert.equal(api.getState().theme, 'dark');
  assert.equal(root.dataset.theme, 'dark');
  assert.equal(win.document.documentElement.dataset.athenaTheme, 'dark');

  // Switch to system (mocked matchMedia prefers dark)
  root.querySelector('[data-ast-theme="system"]').click();
  assert.equal(api.getState().theme, 'system');
  assert.equal(root.dataset.theme, 'dark');

  // Verify persisted JSON keeps all keys intact
  const saved = JSON.parse(store.get('athena.ui.settings.v1'));
  assert.equal(saved.theme, 'system');
  assert.equal(saved.textSize, 'large');
  assert.equal(saved.reducedMotion, true);
  assert.equal(saved.sendKey, 'mod-enter');
  api.destroy();
});

test('AthenaResearchTeam uses recorded actor IDs for attribution and cleans up on destroy', () => {
  const dom = parseHTML(`<!doctype html><html><body>
    <div id="athena-codex">
      <section id="ac-sidebar-team"></section>
      <div id="ac-mode-switcher"></div>
      <div id="ac-bot-direct-banner" hidden></div>
      <nav id="ac-inspector-nav">
        <button data-inspector-tab="team">Team</button>
        <button data-inspector-tab="flow">Flow</button>
        <button data-inspector-tab="results">Results</button>
        <button data-inspector-tab="tools">Tools</button>
      </nav>
      <button id="ac-panel-expand" data-action="toggle-panel-expand"></button>
      <div id="ac-inspector-team-slot"></div>
      <div id="ac-inspector-tools-slot"></div>
    </div>
  </body></html>`);
  const win = dom.window;
  win.window = win;
  const store = new Map();
  win.localStorage = {
    getItem: key => (store.has(key) ? store.get(key) : null),
    setItem: (key, val) => store.set(key, String(val))
  };
  loadScript(win, 'ui/agent-avatars.js');
  loadScript(win, 'ui/research-team.js');
  const root = win.document.getElementById('athena-codex');
  let selectedTab = null;
  const api = win.AthenaResearchTeam.mount(root, {
    onInspectorTab: tab => { selectedTab = tab; },
    getSnapshot: () => ({
      mode: 'runtime',
      run: { status: 'running' },
      tasks: [
        { id: 't1', parentTaskId: null, title: 'Coordinate EMG study', status: 'running' },
        { id: 't2', parentTaskId: 't1', title: 'Analyze EMG dataset', botId: 'data-analyst', status: 'running' },
        { id: 't3', parentTaskId: 't1', title: 'Verify the research', status: 'running' }
      ],
      artifacts: [],
      approvals: []
    })
  });

  // 5 built-in bots rendered with geometric avatars
  const botButtons = root.querySelectorAll('#ac-sidebar-team [data-art-bot]');
  assert.equal(botButtons.length, 5);
  assert.ok(root.querySelector('#ac-sidebar-team [data-art-bot="chief"]').textContent.includes('Coordinating'));
  assert.ok(root.querySelector('#ac-sidebar-team [data-art-bot="data-analyst"]').textContent.includes('Running'));

  assert.equal(root.querySelector('#ac-sidebar-team [data-art-bot="research-verifier"]').textContent.includes('Running'), false);
  assert.equal(root.querySelector('#ac-mode-switcher').hidden, true);

  // Clicking a bot enters Direct Bot Focus mode
  root.querySelector('#ac-sidebar-team [data-art-bot="paper-explorer"]').click();
  assert.equal(api.getActiveBot()?.id, 'paper-explorer');
  assert.equal(root.querySelector('#ac-bot-direct-banner').hidden, false);

  // Clicking Team chat button exits Direct Bot Focus
  root.querySelector('[data-art-action="exit-direct"]').click();
  assert.equal(api.getActiveBot(), null);
  assert.equal(root.querySelector('#ac-bot-direct-banner').hidden, true);

  // Inspector tabs & Tools capability honesty
  root.querySelector('[data-inspector-tab="tools"]').click();
  assert.equal(selectedTab, 'tools');
  assert.ok(root.querySelector('#ac-inspector-tools-slot').textContent.includes('Computer Use'));
  assert.ok(root.querySelector('#ac-inspector-tools-slot').textContent.includes('Unavailable'));

  // Fullscreen expand toggle
  root.querySelector('#ac-panel-expand').click();
  assert.equal(root.dataset.panelExpanded, 'true');

  // Clean destroy
  api.destroy();
  assert.equal(root.querySelector('#ac-sidebar-team').children.length, 0);
  assert.equal(root.dataset.panelExpanded, undefined);
});

