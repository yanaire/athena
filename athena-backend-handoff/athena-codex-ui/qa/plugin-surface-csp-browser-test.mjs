import assert from 'node:assert/strict';
import { execFileSync } from 'node:child_process';
import { createHash } from 'node:crypto';
import { readFileSync } from 'node:fs';
import { test } from 'node:test';
import { fileURLToPath } from 'node:url';
import { chromium } from 'playwright';
import fixture from './plugin-surface-fixture.cjs';

const root = new URL('../../../', import.meta.url);
const read = path => readFileSync(new URL(path, root), 'utf8');
const origin = 'http://tauri.localhost';
const csp = JSON.parse(read('src-tauri/tauri.conf.json')).app.security.csp;
const projectId = 'bench-a';

function input({ id, args }) {
  const dir = 'examples/plugins/' + id + '/';
  const manifest = JSON.parse(read(dir + 'plugin.json'));
  const html = read(dir + manifest.surfaces[0].entry);
  const result = execFileSync('python3', ['-I', '-B', '-c',
    'import json, runpy, sys; print(json.dumps(runpy.run_path(sys.argv[1])["execute"](sys.argv[2], json.loads(sys.argv[3])), allow_nan=False))',
    fileURLToPath(new URL(dir + 'tool.py', root)), manifest.tools[0].name, JSON.stringify(args)]);
  const ref = { projectId, artifactId: 'frozen-output', version: 2,
    sha256: createHash('sha256').update(result).digest('hex'), sizeBytes: result.length };
  return { plugin: { manifest, html }, data: JSON.parse(result), ref };
}

const mount = ({ plugin, data, ref, altered }) => {
  const grants = plugin.manifest.required_permissions.map(capability => ({ projectId: ref.projectId, capability }));
  window.selection = null;
  window.surface?.dispose();
  if (altered) plugin.html += '<script>window.alteredPackageRan = true</script>';
  window.surface = window.AthenaSurfaceSdk.mount(document.querySelector('main'), {
    plugin, placement: 'workspace', surfaceId: 'results', data, artifactRef: ref,
    getProjectId: () => ref.projectId, getGrants: () => grants, onSelection: value => { window.selection = value; }
  });
};

test('shipped CSP serves only the isolated built-in guest and preserves the verified result without a handshake',
  { timeout: 30000 }, async t => {
    const browser = await chromium.launch({ executablePath: process.env.ATHENA_TEST_CHROMIUM });
    t.after(() => browser.close());
    let externalRequests = 0;
    async function desktopPage(injectNativeBridge) {
      const page = await browser.newPage();
      await page.addInitScript(injected => {
        if (parent === window) window.__TAURI__ = {};
        else if (injected) Object.defineProperty(window, 'webkit', { value: { messageHandlers: { ipc: {} } } });
      }, injectNativeBridge);
      const assets = new Map([
        ['/native.html', ['text/html', '<!doctype html><script src="/native-assets/workspace.js" defer></script><main></main>']],
        ['/native-assets/workspace.js', ['text/javascript', read('src-tauri/frontend/native-assets/workspace.js')]],
        ['/native-assets/plugin-surface-guest.js', ['text/javascript', read('src-tauri/frontend/native-assets/plugin-surface-guest.js')]]
      ]);
      await page.route('**/*', route => {
        const url = new URL(route.request().url());
        const asset = url.origin === origin && assets.get(url.pathname);
        if (!asset) {
          externalRequests++;
          return route.abort();
        }
        return route.fulfill({ headers: { 'content-type': asset[0], 'content-security-policy': csp }, body: asset[1] });
      });
      await page.goto(origin + '/native.html');
      return page;
    }
    const page = await desktopPage(false);
    const hostDirective = await page.evaluate(() => new Promise(resolve => {
      document.addEventListener('securitypolicyviolation', e => resolve(e.effectiveDirective), { once: true });
      const script = document.createElement('script');
      script.textContent = 'window.hostInlineRan = true';
      document.head.append(script);
    }));
    assert.equal(hostDirective, 'script-src-elem');
    assert.equal(await page.evaluate(() => window.hostInlineRan), undefined);
    for (const example of fixture.examples) {
      const item = input(example);
      await page.evaluate(mount, item);
      const frame = page.locator('iframe');
      assert.equal(await frame.getAttribute('sandbox'), 'allow-scripts');
      const guest = frame.contentFrame();
      await guest.locator('select').selectOption(String(example.row));
      assert.deepEqual(await guest.locator('tbody tr').nth(example.row).locator('td').allTextContents(), example.cells);
      const integrity = await guest.locator('body').evaluate(async () => {
        let parentError;
        try { void window.parent.__TAURI__; } catch (e) { parentError = e.name; }
        const blocked = new Promise(resolve => document.addEventListener('securitypolicyviolation',
          event => resolve(event.effectiveDirective), { once: true }));
        await fetch('https://offline.example.invalid/').catch(() => {});
        return { origin: self.origin, parentError, directive: await blocked, internal: typeof window.__TAURI_INTERNALS__,
          native: typeof window.ipc, raw: typeof window.webkit?.messageHandlers?.ipc };
      });
      assert.deepEqual(integrity, { origin: 'null', parentError: 'SecurityError', directive: 'connect-src',
        internal: 'undefined', native: 'undefined', raw: 'undefined' });
      await guest.getByRole('button', { name: 'Send selection to Agent' }).click();
      await page.waitForFunction(() => window.selection);
      const selection = await page.evaluate(() => window.selection);
      assert.equal(selection.sha256, item.ref.sha256);
      assert.equal(selection.artifactVersion, item.ref.version);
      assert.equal(selection.provenance.sourceId, example.id + '/results');
      example.selection(selection, item.data);
    }
    await assert.rejects(page.evaluate(mount, { ...input(fixture.examples[0]), altered: true }), /does not match the shipped package/);
    assert.equal(await page.locator('iframe').count(), 0);

    const guarded = await desktopPage(true);
    const item = input(fixture.examples[0]);
    await guarded.evaluate(mount, item);
    const unconnected = guarded.locator('iframe');
    await unconnected.contentFrame().locator('script').waitFor({ state: 'attached' });
    assert.deepEqual(await unconnected.contentFrame().locator('body').evaluate(() => ({
      bridge: typeof window.webkit.messageHandlers.ipc, sdk: typeof window.athenaSurface, body: document.body.textContent
    })), { bridge: 'object', sdk: 'undefined', body: '' });
    assert.equal(await unconnected.isVisible(), false);
    const output = guarded.getByLabel('Verified plugin output');
    assert.equal(await output.isVisible(), true);
    assert.deepEqual(JSON.parse(await output.textContent()), item.data);
    assert.match(await guarded.getByRole('status').last().textContent(), /guest without desktop APIs/);
    assert.equal(await guarded.evaluate(() => window.selection), null);
    assert.equal(externalRequests, 0);
  });
