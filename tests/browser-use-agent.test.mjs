import assert from 'node:assert/strict';
import { execFile } from 'node:child_process';
import { once } from 'node:events';
import { readFileSync } from 'node:fs';
import { createServer } from 'node:http';
import { createRequire } from 'node:module';
import { test } from 'node:test';
import { fileURLToPath } from 'node:url';

const worker = fileURLToPath(new URL('../scripts/browser-use-agent.mjs', import.meta.url));
const policy = 'browser_sandboxed_only';
const pngSignature = Buffer.from([0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a]);
const ui = new URL('../athena-backend-handoff/athena-codex-ui/', import.meta.url);
const qaRequire = createRequire(new URL('qa/package.json', ui));
let playwrightAvailable = true;
try { qaRequire.resolve('playwright'); } catch { playwrightAvailable = false; }
const needsPlaywright = !playwrightAvailable && 'Playwright is not installed in this job';
const scope = { projectId: 'browser-project', sessionId: 'browser-session' };
const paper = {
  title: 'Fixture study on browser isolation',
  authors: ['Ada Example', 'Sam Example'],
  abstract: 'An abstract served by the disposable test origin.',
  sections: [{ heading: 'Methods', text: 'The fixture displays a local study.' },
    { heading: 'Results', text: 'The study remains in its assigned origin.' }],
};

function runWorker(request) {
  return new Promise((resolve, reject) => {
    const child = execFile(process.execPath, [worker], {
      timeout: 32_000,
      maxBuffer: 5 * 1024 * 1024,
    }, (error, stdout, stderr) => {
      if (error) return reject(new Error('Browser worker process failed: ' + stderr, { cause: error }));
      try {
        const result = JSON.parse(stdout);
        assert.equal(result.computerUsePolicy, policy);
        resolve(result);
      } catch (failure) {
        reject(failure);
      }
    });
    child.stdin.on('error', reject);
    child.stdin.end(JSON.stringify(request));
  });
}

async function serve(t, respond) {
  const server = createServer(respond);
  server.listen(0, '127.0.0.1');
  await once(server, 'listening');
  t.after(async () => {
    server.closeAllConnections();
    await new Promise((resolve, reject) => server.close(error => error ? reject(error) : resolve()));
  });
  return 'http://127.0.0.1:' + server.address().port;
}

function html(response, body) {
  response.writeHead(200, { 'content-type': 'text/html; charset=utf-8' }).end(body);
}

function paperPage() {
  return `<!doctype html><html><head><title>Fixture page</title>
    <meta name="citation_title" content="${paper.title}">
    ${paper.authors.map(author => `<meta name="citation_author" content="${author}">`).join('')}
    <meta name="citation_abstract" content="${paper.abstract}">
    <meta name="citation_pdf_url" content="/paper.pdf">
    <meta name="citation_doi" content="10.1234/athena-fixture">
    <meta name="citation_arxiv_id" content="2401.12345">
    </head><body><main><article><h1>${paper.title}</h1>
    ${paper.sections.map(({ heading, text }) => `<h2>${heading}</h2><p>${text}</p>`).join('')}
    <a href="/next">Next fixture page</a><a href="https://arxiv.org/">Outside fixture origin</a>
    <a id="next" href="/clicked">Activate fixture link</a>
    <label for="query">Query</label><input id="query"><output id="echo"></output>
    <script>document.querySelector('#query').addEventListener('input', event => {
      document.querySelector('#echo').textContent = event.target.value;
    });</script></article></main></body></html>`;
}

const actionPages = new Map([
  ['/paper', paperPage()],
  ['/clicked', '<!doctype html><title>Clicked fixture</title><main>Fixture click landed.</main>'],
  ['/challenge', `<!doctype html><title>Fixture challenge</title><main class="cf-turnstile">
    <form action="/challenge-submitted"><button id="submit">Fixture submit</button></form>
    </main>`],
]);

test('browser worker rejects requests outside its policy before starting Chromium', async () => {
  for (const input of [
    { url: 'file:///tmp/athena-test-fixture.html' },
    { url: 'data:text/plain,fixture' },
    { url: 'javascript:void(0)' },
    { url: 'http://127.1:4319/' },
    { url: 'https://127.0.0.1/' },
    { url: 'http://127.0.0.1:4319/', allowedHosts: ['doi.org'] },
    { url: 'https://169.254.169.254/', allowedHosts: ['169.254.169.254'] },
    { url: 'https://169.254.169.254/' },
    { url: 'https://arxiv.org/abs/2401.12345', allowedHosts: ['doi.org'] },
    { url: 'https://arxiv.org:8443/' },
  ]) {
    const response = await runWorker({ action: 'navigate', ...input });
    assert.equal(response.ok, false, JSON.stringify(response));
    assert.equal(response.blocked, 'url_policy', input.url);
    assert.ok(response.error);
  }
  const missingSelector = await runWorker({ action: 'click', url: 'http://127.0.0.1:4319/' });
  assert.equal(missingSelector.ok, false);
  assert.match(missingSelector.error, /selector/i);
});

async function verifyActions(origin, runAction, requests) {
  const url = origin + '/paper';
  async function execute(action, args) {
    const result = await runAction({ action, url, ...args });
    assert.equal(result.ok, true, JSON.stringify(result));
    assert.equal(result.computerUsePolicy, policy);
    return result;
  }

  const navigation = await execute('navigate');
  assert.equal(navigation.url, url);
  assert.deepEqual(Buffer.from(navigation.screenshotBase64, 'base64').subarray(0, 8), pngSignature);
  assert.equal(navigation.title, paper.title);
  assert.match(navigation.textExcerpt, /The fixture displays a local study/);
  assert.deepEqual(navigation.links, [
    { text: 'Next fixture page', url: origin + '/next' },
    { text: 'Activate fixture link', url: origin + '/clicked' },
  ]);
  assert.deepEqual(navigation.paperMeta, {
    title: paper.title, authors: paper.authors, abstract: paper.abstract,
    pdfUrl: origin + '/paper.pdf', doi: '10.1234/athena-fixture', arxivId: '2401.12345',
  });
  assert.deepEqual((await execute('extract_paper')).paper, { ...paper, url });

  const clicked = await execute('click', { selector: '#next' });
  assert.equal(clicked.url, origin + '/clicked');
  assert.match(clicked.textExcerpt, /Fixture click landed/);
  assert.ok(requests.includes('/clicked'));

  const typed = await execute('type', { selector: '#query', text: 'Sandbox fixture query Ω' });
  assert.match(typed.textExcerpt, /Sandbox fixture query Ω/);

  const capture = await execute('screenshot');
  assert.deepEqual(Buffer.from(capture.screenshotBase64, 'base64').subarray(0, 8), pngSignature);
}

test('loopback worker navigates, extracts academic data, clicks, types and captures PNG', { skip: needsPlaywright, timeout: 165_000 }, async t => {
  const requests = [];
  const origin = await serve(t, (req, res) => {
    requests.push(req.url);
    const body = actionPages.get(req.url);
    if (body) html(res, body);
    else res.writeHead(404).end();
  });
  await verifyActions(origin, runWorker, requests);
});

test('loopback worker confines subresources and redirects and stops at a CAPTCHA', { skip: needsPlaywright, timeout: 165_000 }, async t => {
  const outsideRequests = [];
  const localRequests = [];
  const outside = await serve(t, (req, res) => {
    outsideRequests.push(req.url);
    res.writeHead(200, { 'content-type': 'text/javascript' })
      .end("document.querySelector('main').textContent = 'Cross-origin script executed';");
  });
  const origin = await serve(t, (req, res) => {
    localRequests.push(req.url);
    switch (req.url) {
      case '/':
        return html(res, `<!doctype html><title>Origin fixture</title><main>Fixture content</main>
          <script src="/same.js"></script><script src="${outside}/outside.js"></script>
          <script src="/redirect-script"></script>`);
      case '/same.js':
        return res.writeHead(200, { 'content-type': 'text/javascript' })
          .end("document.querySelector('main').textContent += ' plus same-origin script';");
      case '/local-redirect':
        return res.writeHead(302, { location: '/' }).end();
      case '/external-redirect':
        return res.writeHead(302, { location: outside + '/redirect-target' }).end();
      case '/redirect-script':
        return res.writeHead(302, { location: outside + '/redirected-script.js' }).end();
      case '/challenge':
        return html(res, actionPages.get('/challenge'));
      default:
        return res.writeHead(404).end();
    }
  });
  const navigate = path => runWorker({ action: 'navigate', url: origin + path });

  const local = await navigate('/local-redirect');
  assert.equal(local.ok, true, JSON.stringify(local));
  assert.equal(local.url, origin + '/');
  assert.match(local.textExcerpt, /Fixture content plus same-origin script/);
  assert.ok(localRequests.includes('/same.js'));
  assert.ok(localRequests.includes('/redirect-script'));
  assert.deepEqual(outsideRequests, []);

  const crossOrigin = await navigate('/external-redirect');
  assert.equal(crossOrigin.ok, false);
  assert.equal(crossOrigin.blocked, 'url_policy');
  assert.deepEqual(outsideRequests, []);

  const challenge = await runWorker({ action: 'click', url: origin + '/challenge', selector: '#submit' });
  assert.equal(challenge.ok, false);
  assert.equal(challenge.blocked, 'captcha_detected');
  assert.equal(Boolean(challenge.screenshotBase64), false);
  assert.equal(Boolean(challenge.paper), false);
  assert.equal(localRequests.includes('/challenge-submitted'), false);
});

function launchFixtureChromium() {
  const { chromium } = qaRequire('playwright');
  return chromium.launch({
    executablePath: process.env.ATHENA_TEST_CHROMIUM,
    // The macOS command sandbox blocks Chromium's renderer process rendezvous.
    args: process.platform === 'darwin' ? ['--single-process'] : [],
  });
}

test('Chromium worker executes browser actions and enforces page policies with routed fixtures', { skip: needsPlaywright, timeout: 30_000 }, async () => {
  const { executeInContext } = await import('../scripts/browser-use-agent.mjs');
  const origin = 'http://127.0.0.1:4319';
  const outside = 'http://127.0.0.1:4320';
  const pages = new Map([...actionPages, ['/outside', `<!doctype html><main>
    <a id="outside" href="${outside}/cross-origin">Leave fixture origin</a>
    <script src="${outside}/external.js"></script></main>`]]);
  const requests = [];
  async function runAction(request) {
    const browser = await launchFixtureChromium();
    try {
      const context = await browser.newContext({ serviceWorkers: 'block' });
      await context.route('**/*', route => {
        const target = new URL(route.request().url());
        requests.push(target.origin === origin ? target.pathname : target.href);
        const body = target.origin === origin && pages.get(target.pathname);
        if (body) return route.fulfill({ contentType: 'text/html; charset=utf-8', body });
        return route.abort();
      });
      return await executeInContext(context, request);
    } finally {
      await browser.close();
    }
  }

  await verifyActions(origin, runAction, requests);
  await assert.rejects(
    runAction({ action: 'click', url: origin + '/challenge', selector: '#submit' }),
    { blocked: 'captcha_detected' },
  );
  assert.ok(requests.includes('/challenge'));
  assert.equal(requests.includes('/challenge-submitted'), false);

  await assert.rejects(
    runAction({ action: 'click', url: origin + '/outside', selector: '#outside' }),
    { blocked: 'url_policy' },
  );
  assert.ok(requests.includes('/outside'));
  assert.equal(requests.some(url => url.startsWith(outside)), false);
});

test('side-view runs scoped browser controls and hands extracted papers to the reader', { skip: needsPlaywright, timeout: 30_000 }, async t => {
  const browser = await launchFixtureChromium();
  t.after(() => browser.close());
  const page = await browser.newPage({ viewport: { width: 1440, height: 900 } });
  page.setDefaultTimeout(3500);
  const errors = [];
  page.on('pageerror', error => errors.push(error.message));
  const origin = 'http://tauri.localhost';
  const csp = JSON.parse(readFileSync(new URL('../src-tauri/tauri.conf.json', import.meta.url), 'utf8')).app.security.csp;
  const assets = new Map([
    ['/', ['text/html', '<!doctype html><link rel="stylesheet" href="/workbench.css"><main id="athena-codex"></main><script src="/workbench.js" defer></script>']],
    ['/workbench.js', ['text/javascript', readFileSync(new URL('ui/side-view-workbench.js', ui), 'utf8')]],
    ['/workbench.css', ['text/css', readFileSync(new URL('ui/side-view-workbench.css', ui), 'utf8')]],
  ]);
  const url = 'https://arxiv.org/abs/2401.12345';
  const result = {
    ok: true, url, title: 'Browser fixture', textExcerpt: 'Visible fixture result',
    links: [{ text: 'Follow fixture PDF', url: 'https://arxiv.org/pdf/2401.12345' },
      { text: 'Unsafe fixture link', url: 'file:///tmp/athena-test-fixture' }],
    computerUsePolicy: policy,
  };
  const expectedPaper = { ...paper, url };
  await page.addInitScript(({ scope, result, expectedPaper }) => {
    window.testScope = { ...scope };
    window.browserCalls = [];
    window.readerMounts = [];
    window.readerEvents = [];
    window.readerDisposals = 0;
    window.cspViolations = [];
    document.addEventListener('securitypolicyviolation', event => window.cspViolations.push(event.effectiveDirective));
    window.addEventListener('athena:open-paper-reader', event => window.readerEvents.push(event.detail));
    window.AthenaApp = { getState: () => window.testScope };
    window.AthenaPaperReader = {
      mount(host, detail) {
        window.readerMounts.push(detail);
        const open = paper => {
          const heading = document.createElement('h2');
          heading.textContent = paper?.title || 'Empty test reader';
          host.replaceChildren(heading);
          host.dataset.paperUrl = paper?.url || '';
        };
        const onPaper = event => {
          const { paper, projectId, sessionId } = event.detail;
          if (projectId === detail.projectId && sessionId === detail.sessionId) open(paper);
        };
        window.addEventListener('athena:open-paper-reader', onPaper);
        open(detail.paper);
        return { open, dispose() {
          window.removeEventListener('athena:open-paper-reader', onPaper);
          window.readerDisposals += 1;
        } };
      },
    };
    window.__TAURI__ = { core: { async invoke(command, args) {
      window.browserCalls.push([command, args]);
      if (command === 'native_browser_open') return true;
      if (command !== 'browser_use_execute_action') throw new Error('Unexpected IPC command ' + command);
      const { request } = args;
      const response = { ...result, url: request.url };
      if (request.action === 'extract_paper') response.paper = { ...expectedPaper, url: request.url };
      if (request.action === 'screenshot') {
        response.screenshotBase64 = 'iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mP8/x8AAwMCAO+aZ1sAAAAASUVORK5CYII=';
      }
      if (window.deferBrowserResult) return new Promise(resolve => { window.resolveBrowserResult = () => resolve(response); });
      if (window.blockBrowserResult) {
        return { ok: false, blocked: 'captcha_detected', paper: expectedPaper, computerUsePolicy: result.computerUsePolicy };
      }
      return response;
    } } };
  }, { scope, result, expectedPaper });
  await page.route('**/*', route => {
    const target = new URL(route.request().url());
    const asset = target.origin === origin && assets.get(target.pathname);
    assert.ok(asset, 'Unexpected browser request to ' + target.href);
    return route.fulfill({ headers: { 'content-type': asset[0] + '; charset=utf-8', 'content-security-policy': csp }, body: asset[1] });
  });
  await page.goto(origin);
  await page.evaluate(() => window.AthenaSideView.open('browser', { allowlist: ['arxiv.org'] }));

  const run = page.getByRole('button', { name: 'Run Browser Use', exact: true });
  const extract = page.getByRole('button', { name: 'Extract Paper → Reader', exact: true });
  const browserTab = page.getByRole('tab', { name: 'Browser Use', exact: true });
  const paperTab = page.getByRole('tab', { name: 'Paper', exact: true });
  const address = page.locator('#sv-url');
  const action = page.locator('#sv-action');
  const selector = page.locator('#sv-selector');
  const typeText = page.locator('#sv-type-text');
  const live = page.locator('#sv-live-result');
  const status = page.locator('#sv-browser-status');
  const calls = () => page.evaluate(() => window.browserCalls);

  assert.equal(await page.locator('#sv-address').isVisible(), true);
  assert.equal(await browserTab.getAttribute('aria-selected'), 'true');
  await address.fill('file:///tmp/athena-test-fixture.html');
  await run.click();
  assert.match(await status.innerText(), /Address blocked/);
  assert.deepEqual(await calls(), []);

  await address.fill(url);
  await run.click();
  await live.getByText('Visible fixture result', { exact: true }).waitFor();
  assert.deepEqual((await calls()).at(-1), ['browser_use_execute_action', {
    request: { action: 'navigate', url, allowedHosts: ['arxiv.org'] },
  }]);
  assert.equal(await live.getByRole('button', { name: 'Unsafe fixture link' }).count(), 0);
  assert.equal(await selector.isVisible(), false);

  await action.selectOption('click');
  assert.equal(await selector.isVisible(), true);
  assert.equal(await typeText.isVisible(), false);
  await run.click();
  assert.match(await status.innerText(), /Enter a CSS selector/);
  assert.equal((await calls()).length, 1);
  await selector.fill('#next');
  await run.click();
  assert.equal((await calls()).at(-1)[1].request.selector, '#next');
  assert.equal((await calls()).at(-1)[1].request.action, 'click');

  await action.selectOption('type');
  assert.equal(await typeText.isVisible(), true);
  await selector.fill('#query');
  await typeText.fill('Fixture query');
  await run.click();
  assert.deepEqual((await calls()).at(-1)[1].request,
    { action: 'type', url, selector: '#query', text: 'Fixture query', allowedHosts: ['arxiv.org'] });

  await action.selectOption('screenshot');
  assert.equal(await selector.isVisible(), false);
  assert.equal(await typeText.isVisible(), false);
  await run.click();
  const image = live.getByRole('img', { name: 'Chromium screenshot of Browser fixture' });
  await image.waitFor();
  await page.waitForFunction(() => document.querySelector('#sv-live-result img')?.naturalWidth === 1);
  assert.equal((await calls()).at(-1)[1].request.action, 'screenshot');

  await live.getByRole('button', { name: 'Follow fixture PDF' }).click();
  const linkedUrl = 'https://arxiv.org/pdf/2401.12345';
  assert.equal(await address.inputValue(), linkedUrl);
  assert.deepEqual((await calls()).at(-1)[1].request, {
    action: 'navigate', url: linkedUrl, allowedHosts: ['arxiv.org'],
  });
  await live.getByRole('button', { name: 'Open in Paper Reader' }).click();
  await page.locator('#sv-reader').getByText(paper.title, { exact: true }).waitFor();
  assert.equal(await paperTab.getAttribute('aria-selected'), 'true');
  assert.equal((await calls()).at(-1)[1].request.action, 'extract_paper');
  const linkedHandoff = { paper: { ...paper, url: linkedUrl }, ...scope };
  assert.deepEqual(await page.evaluate(() => window.readerMounts.at(-1)), linkedHandoff);
  assert.deepEqual(await page.evaluate(() => window.readerEvents), [linkedHandoff]);

  await browserTab.click();
  await address.fill(url);
  assert.equal(await browserTab.getAttribute('aria-selected'), 'true');
  await extract.click();
  await page.locator('#sv-reader').getByText(paper.title, { exact: true }).waitFor();
  const handoff = { paper: expectedPaper, ...scope };
  assert.deepEqual(await page.evaluate(() => window.readerEvents), [linkedHandoff, handoff]);
  assert.deepEqual(await page.evaluate(() => window.readerMounts), [linkedHandoff]);
  assert.equal(await page.locator('#sv-reader').getAttribute('data-paper-url'), url);

  await browserTab.click();
  await page.evaluate(() => { window.blockBrowserResult = true; });
  await extract.click();
  assert.match(await status.innerText(), /CAPTCHA/);
  assert.equal(await live.locator('*').count(), 0);
  assert.equal(await browserTab.getAttribute('aria-selected'), 'true');
  assert.deepEqual(await page.evaluate(() => window.readerEvents), [linkedHandoff, handoff]);

  await page.evaluate(() => { window.deferBrowserResult = true; });
  await extract.click();
  await page.waitForFunction(() => typeof window.resolveBrowserResult === 'function');
  assert.equal(await run.isDisabled(), true);
  await page.evaluate(() => {
    window.testScope = { projectId: 'next-project', sessionId: 'next-session' };
    Object.assign(document.querySelector('main').dataset, window.testScope);
    window.resolveBrowserResult();
  });
  assert.equal(await address.inputValue(), '');
  assert.equal(await run.isEnabled(), true);
  assert.equal(await live.locator('*').count(), 0);
  assert.equal(await browserTab.getAttribute('aria-selected'), 'true');
  assert.deepEqual(await page.evaluate(() => window.readerEvents), [linkedHandoff, handoff]);

  await paperTab.click();
  assert.equal(await page.locator('#sv-reader').innerText(), 'Empty test reader');
  assert.equal(await page.evaluate(() => window.readerDisposals), 1);
  await page.evaluate(() => {
    delete window.AthenaPaperReader;
    window.blockBrowserResult = false;
    window.deferBrowserResult = false;
    window.testScope = { projectId: 'fallback-project', sessionId: 'fallback-session' };
    Object.assign(document.querySelector('main').dataset, window.testScope);
  });
  await browserTab.click();
  await address.fill(url);
  await extract.click();
  const fallback = page.locator('#sv-reader');
  await fallback.getByRole('heading', { name: paper.title }).waitFor();
  assert.equal(await paperTab.getAttribute('aria-selected'), 'true');
  assert.equal(await fallback.getByText(paper.abstract, { exact: true }).isVisible(), true);
  for (const { heading, text } of paper.sections) {
    assert.equal(await fallback.getByRole('heading', { name: heading }).isVisible(), true);
    assert.equal(await fallback.getByText(text, { exact: true }).isVisible(), true);
  }
  assert.deepEqual(await page.evaluate(() => window.cspViolations), []);
  assert.deepEqual(errors, []);
});
