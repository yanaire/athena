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
