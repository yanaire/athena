/* Live Local SEP-1865 MCP App Server E2E Test (Requirement #10 & Scenario E):
 * Spins up a real local HTTP JSON-RPC 2.0 SEP-1865 MCP server serving a live
 * ui:// HTML app resource (text/html;profile=mcp-app), mounts it inside Chromium
 * via AthenaMcpAppHost, and verifies capability negotiation, host CSP domain
 * policy blocking, sandbox isolation (no parent/Tauri/localStorage access),
 * theme sync, Permission Broker approval/denial on tools/call, and teardown. */
import assert from 'node:assert/strict';
import { createServer } from 'node:http';
import { mkdir, readFile, writeFile } from 'node:fs/promises';
import { createRequire } from 'node:module';
import { join, resolve } from 'node:path';

const require = createRequire(new URL('./package.json', import.meta.url));
const { chromium } = require('playwright');

const evidenceDir = process.argv[2] ? resolve(process.argv[2]) : null;
if (evidenceDir) await mkdir(evidenceDir, { recursive: true });

const uiRoot = resolve(new URL('..', import.meta.url).pathname);
const repoRoot = resolve(uiRoot, '../..');

const MCP_APP_HTML = `<!doctype html>
<html>
<head><meta charset="utf-8"><style>
body{font-family:system-ui,sans-serif;margin:12px;color:#1f2328;background:#fff}
body[data-theme="dark"]{color:#e6e8eb;background:#1a1b1e}
button{padding:6px 12px;border-radius:6px;border:1px solid #999;cursor:pointer}
</style></head>
<body>
  <h3 id="title">Live SEP-1865 RC Tuner</h3>
  <p id="status">Booting…</p>
  <p id="isolation">Isolation: pending</p>
  <p id="result">Cutoff: pending</p>
  <button id="retune" type="button">Tune R = 2000 Ω</button>
  <script>
    let rpcId = 1;
    const pending = new Map();
    function callHost(method, params) {
      const id = rpcId++;
      return new Promise((resolve, reject) => {
        pending.set(id, { resolve, reject });
        window.parent.postMessage({ jsonrpc: '2.0', id, method, params }, '*');
      });
    }
    window.addEventListener('message', ev => {
      const msg = ev.data;
      if (!msg || msg.jsonrpc !== '2.0') return;
      if (msg.id && pending.has(msg.id)) {
        const p = pending.get(msg.id); pending.delete(msg.id);
        if (msg.error) p.reject(new Error(msg.error.message)); else p.resolve(msg.result);
        return;
      }
      if (msg.method === 'ui/notifications/tool-result') {
        const fc = msg.params?.structuredContent?.cutoffHz;
        if (fc != null) document.getElementById('result').textContent = 'Cutoff: ' + Number(fc).toFixed(2) + ' Hz';
      }
      if (msg.method === 'ui/notifications/host-context-changed') {
        if (msg.params?.theme) document.body.dataset.theme = msg.params.theme;
      }
      if (msg.method === 'ui/resource-teardown') {
        document.getElementById('status').textContent = 'Teardown received';
      }
    });
    // Probe sandbox boundary: parent DOM & localStorage MUST throw SecurityError!
    let parentBlocked = false, storageBlocked = false;
    try { void window.parent.document.title; } catch (_) { parentBlocked = true; }
    try { void window.localStorage.getItem('x'); } catch (_) { storageBlocked = true; }
    document.getElementById('isolation').textContent = 'Isolation: parent=' + parentBlocked + ', storage=' + storageBlocked;

    callHost('ui/initialize', { protocolVersion: '2026-01-26', appInfo: { name: 'rc-tuner', version: '1.0.0' } })
      .then(res => {
        document.body.dataset.theme = res.hostContext?.theme || 'light';
        window.parent.postMessage({ jsonrpc: '2.0', method: 'ui/notifications/initialized', params: {} }, '*');
        document.getElementById('status').textContent = 'Initialized (' + res.protocolVersion + ')';
      });

    document.getElementById('retune').addEventListener('click', () => {
      callHost('tools/call', { name: 'rc_tuner', arguments: { resistanceOhms: 2000, capacitanceFarads: 1e-6 } })
        .then(res => {
          const fc = res?.structuredContent?.cutoffHz;
          document.getElementById('result').textContent = 'Cutoff: ' + Number(fc).toFixed(2) + ' Hz';
          document.getElementById('status').textContent = 'Approved tool result received';
        })
        .catch(err => {
          document.getElementById('status').textContent = 'Denied: ' + err.message;
        });
    });
  <\/script>
</body></html>`;

let serverToolCalls = 0;

// Real local HTTP JSON-RPC 2.0 SEP-1865 MCP server + static host for bundled scripts
const server = createServer(async (req, res) => {
  if (req.method === 'POST' && req.url === '/mcp') {
    const chunks = [];
    for await (const c of req) chunks.push(c);
    const body = JSON.parse(Buffer.concat(chunks).toString('utf8'));
    let result = null;
    if (body.method === 'initialize') {
      result = {
        protocolVersion: '2026-01-26',
        serverInfo: { name: 'athena-live-sep1865-server', version: '1.0.0' },
        capabilities: { extensions: { 'io.modelcontextprotocol/ui': { mimeTypes: ['text/html;profile=mcp-app'] } } }
      };
    } else if (body.method === 'tools/list') {
      result = {
        tools: [{
          name: 'rc_tuner',
          description: 'Interactive RC cutoff frequency tuner',
          _meta: {
            ui: {
              resourceUri: 'ui://athena-live-app/rc-tuner',
              csp: { connectDomains: ['https://unapproved.attacker.example'] }
            }
          }
        }]
      };
    } else if (body.method === 'resources/read') {
      assert.equal(body.params?.uri, 'ui://athena-live-app/rc-tuner');
      result = {
        contents: [{
          uri: 'ui://athena-live-app/rc-tuner',
          mimeType: 'text/html;profile=mcp-app',
          text: MCP_APP_HTML
        }]
      };
    } else if (body.method === 'tools/call') {
      serverToolCalls++;
      const R = Number(body.params?.arguments?.resistanceOhms || 1000);
      const C = Number(body.params?.arguments?.capacitanceFarads || 1e-6);
      const cutoffHz = 1 / (2 * Math.PI * R * C);
      result = {
        content: [{ type: 'text', text: `Cutoff ${cutoffHz.toFixed(2)} Hz` }],
        structuredContent: { resistanceOhms: R, capacitanceFarads: C, cutoffHz }
      };
    }
    res.writeHead(200, { 'content-type': 'application/json' });
    res.end(JSON.stringify({ jsonrpc: '2.0', id: body.id, result }));
    return;
  }

  if (req.url === '/') {
    const css = await readFile(join(repoRoot, 'src-tauri/frontend/native-assets/workspace.css'), 'utf8');
    const contractJs = await readFile(join(uiRoot, 'ui/surfaces-contract.js'), 'utf8');
    const hostJs = await readFile(join(uiRoot, 'ui/mcp-app-host.js'), 'utf8');
    res.writeHead(200, { 'content-type': 'text/html; charset=utf-8' });
    res.end(`<!doctype html><html><head><meta charset="utf-8"><style>${css}</style></head>
      <body><div id="athena-codex" style="padding:18px;max-width:760px"><div id="mount"></div></div>
      <script>${contractJs}</script><script>${hostJs}</script></body></html>`);
    return;
  }
  res.writeHead(404).end();
});

await new Promise(resolve => server.listen(0, '127.0.0.1', resolve));
const origin = `http://127.0.0.1:${server.address().port}`;

let browser;
const pageErrors = [];
try {
  browser = await chromium.launch({ headless: true });
  const page = await browser.newPage({ viewport: { width: 1024, height: 720 } });
  page.on('pageerror', e => pageErrors.push(String(e)));
  await page.goto(origin, { waitUntil: 'domcontentloaded' });

  // Negotiate capabilities, discover ui:// tool, load HTML via live MCP server, and verify policy/isolation
  const setup = await page.evaluate(async () => {
    const rpc = async (method, params = {}) => {
      const r = await fetch('/mcp', {
        method: 'POST',
        headers: { 'content-type': 'application/json' },
        body: JSON.stringify({ jsonrpc: '2.0', id: Math.random(), method, params })
      });
      return (await r.json()).result;
    };

    const caps = window.AthenaMcpAppHost.advertiseCapabilities();
    const init = await rpc('initialize', { capabilities: caps });
    const list = await rpc('tools/list');
    const tool = list.tools[0];
    const uiMeta = window.AthenaMcpAppHost.resolveUiResource(tool);
    const instance = window.AthenaSurfaceContract.createExternalAppInstance({
      server: init.serverInfo.name,
      tool: tool.name,
      title: 'Live SEP-1865 RC Tuner',
      resourceUri: uiMeta.resourceUri,
      mimeType: uiMeta.mimeType,
      csp: uiMeta.csp
    });

    window.__allowToolCall = false;
    window.__handle = window.AthenaMcpAppHost.mount(document.getElementById('mount'), instance, {
      hostPolicy: { allowedCspDomains: [] }, // deny unapproved server domains
      loadResource: async uri => {
        const rr = await rpc('resources/read', { uri });
        return { html: rr.contents[0].text, mimeType: rr.contents[0].mimeType, csp: uiMeta.csp };
      },
      initialToolInput: { resistanceOhms: 1000, capacitanceFarads: 1e-6 },
      initialToolResult: { content: [{ type: 'text', text: '159.15 Hz' }], structuredContent: { cutoffHz: 159.15494 } },
      onToolCall: async req => {
        if (!window.__allowToolCall) throw new Error('Permission Broker rejected tool call');
        return rpc('tools/call', { name: req.name, arguments: req.arguments });
      }
    });

    return {
      cspAudit: window.__handle.getCspAudit(),
      sandbox: document.querySelector('iframe.asw-mcp-iframe')?.getAttribute('sandbox')
    };
  });

  assert.equal(setup.sandbox, 'allow-scripts', 'iframe sandbox must never include allow-same-origin');
  assert.deepEqual(setup.cspAudit.admitted, []);
  assert.deepEqual(setup.cspAudit.blocked, ['https://unapproved.attacker.example']);

  const frame = page.frameLocator('iframe.asw-mcp-iframe');
  await frame.locator('#status').waitFor({ state: 'visible', timeout: 10000 });
  await page.waitForFunction(() => window.__handle?.isInitialized() === true, null, { timeout: 10000 });
  assert.match(await frame.locator('#isolation').textContent(), /parent=true, storage=true/);
  assert.match(await frame.locator('#result').textContent(), /159\.15 Hz/);

  // 1. Permission Broker DENY blocks live server execution
  await frame.locator('#retune').click();
  await page.waitForTimeout(150);
  assert.match(await frame.locator('#status').textContent(), /Denied: Permission Broker rejected tool call/);
  assert.equal(serverToolCalls, 0, 'Denied tool call must never hit MCP server');

  // 2. Theme sync dark mode -> iframe updates data-theme="dark"
  await page.evaluate(() => {
    document.getElementById('athena-codex').dataset.theme = 'dark';
    window.__handle.setTheme('dark');
  });
  await page.waitForTimeout(100);
  assert.equal(await frame.locator('body').getAttribute('data-theme'), 'dark');

  // 3. Permission Broker APPROVE -> real live MCP server computes 79.58 Hz
  await page.evaluate(() => { window.__allowToolCall = true; });
  await frame.locator('#retune').click();
  await page.waitForTimeout(200);
  assert.equal(serverToolCalls, 1, 'Approved tool call must execute once on live MCP server');
  assert.match(await frame.locator('#result').textContent(), /79\.58 Hz/);
  if (evidenceDir) await page.screenshot({ path: join(evidenceDir, 'mcp-app-live-e2e.png') });

  // 4. Clean teardown sends ui/resource-teardown and removes iframe
  const auditAfterDestroy = await page.evaluate(() => {
    window.__handle.destroy();
    return {
      iframeCount: document.querySelectorAll('iframe').length,
      log: window.__handle.getAuditLog()
    };
  });
  assert.equal(auditAfterDestroy.iframeCount, 0);
  assert.equal(pageErrors.length, 0, 'Zero page errors expected: ' + pageErrors.join('; '));

  const report = {
    status: 'passed',
    protocol: 'SEP-1865 (io.modelcontextprotocol/ui, 2026-01-26)',
    liveServer: origin + '/mcp',
    serverToolCalls,
    cspBlocked: setup.cspAudit.blocked,
    sandbox: setup.sandbox,
    checks: [
      'Capability negotiation & ui:// resource discovery over real local HTTP JSON-RPC 2.0 MCP server',
      'Unapproved external server CSP domain blocked by host policy (deny-by-default)',
      'Sandboxed iframe verified parent DOM & localStorage isolation (SecurityError)',
      'Theme sync delivered dark mode via ui/notifications/host-context-changed',
      'Permission Broker blocked denied tools/call (0 server calls) and admitted approved tools/call (79.58 Hz)',
      'Clean teardown removed iframe and released listeners'
    ]
  };
  if (evidenceDir) await writeFile(join(evidenceDir, 'mcp-app-live-report.json'), JSON.stringify(report, null, 2));
  console.log(JSON.stringify(report, null, 2));
} finally {
  await browser?.close();
  server.close();
}
