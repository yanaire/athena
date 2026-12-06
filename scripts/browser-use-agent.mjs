import { lookup } from 'node:dns/promises';
import http from 'node:http';
import { createRequire } from 'node:module';
import net from 'node:net';
import { delimiter, isAbsolute, join } from 'node:path';
import { pathToFileURL } from 'node:url';

const POLICY = 'browser_sandboxed_only';
const PUBLIC_HOSTS = new Set([
  'arxiv.org', 'www.arxiv.org', 'doi.org', 'dx.doi.org',
  'pubmed.ncbi.nlm.nih.gov', 'pmc.ncbi.nlm.nih.gov',
]);
const LOCAL_HOSTS = new Set(['localhost', '127.0.0.1']);
const ALLOWED_HOSTS = new Set([...PUBLIC_HOSTS, ...LOCAL_HOSTS]);
const ACTIONS = new Set(['navigate', 'extract_paper', 'screenshot', 'click', 'type']);
const MAX_OUTPUT = 4 * 1024 * 1024;
const MAX_TRAFFIC = 24 * 1024 * 1024;
const DEADLINE = 25_000;
const MAX_URL = 8192;
const statusOnly = process.argv.length === 3 && process.argv[2] === '--status';

class WorkerError extends Error {
  constructor(message, blocked) {
    super(message);
    this.blocked = blocked;
  }
}

function parseUrl(raw, base) {
  try { return new URL(raw, base); } catch { return null; }
}

function parsedUrl(raw) {
  if (typeof raw !== 'string' || Buffer.byteLength(raw) > MAX_URL || /[\s\\\x00-\x1f\x7f]/u.test(raw)) return null;
  const authority = raw.match(/^https?:\/\/([a-z0-9.-]+)(?::([0-9]+))?(?=[/?#]|$)/i);
  if (!authority) return null;
  const url = parseUrl(raw);
  if (!url || url.hostname !== authority[1].toLowerCase() || url.port === '0' || url.href.length > MAX_URL) return null;
  return url;
}

function publicIp(address) {
  if (net.isIPv4(address)) {
    const [a, b, c] = address.split('.').map(Number);
    return a > 0 && a < 224 && a !== 10 && a !== 127
      && !(a === 100 && b >= 64 && b <= 127)
      && !(a === 169 && b === 254)
      && !(a === 172 && b >= 16 && b <= 31)
      && !(a === 192 && (b === 168 || (b === 0 && (c === 0 || c === 2)) || (b === 88 && c === 99)))
      && !(a === 198 && (b === 18 || b === 19 || (b === 51 && c === 100)))
      && !(a === 203 && b === 0 && c === 113);
  }
  if (!net.isIPv6(address) || address.includes('%')) return false;
  const [a, b] = address.split(':').map(segment => Number.parseInt(segment || '0', 16));
  return a >= 0x2000 && a < 0x3fff && a !== 0x2002
    && !(a === 0x2001 && (b <= 0x01ff || b === 0x0db8));
}

async function readRequest() {
  const chunks = [];
  let size = 0;
  for await (const chunk of process.stdin) {
    size += chunk.length;
    if (size > 32768) throw new WorkerError('Browser request exceeds the input limit.');
    chunks.push(chunk);
  }
  let request;
  try {
    request = JSON.parse(Buffer.concat(chunks).toString('utf8'));
  } catch {
    throw new WorkerError('Expected one browser request as JSON.');
  }
  return validateRequest(request);
}

function validateRequest(request) {
  if (!request || !ACTIONS.has(request.action) || typeof request.url !== 'string'
      || Buffer.byteLength(request.url) > MAX_URL
      || Object.keys(request).some(key => !['action', 'url', 'selector', 'text', 'allowedHosts'].includes(key))) {
    throw new WorkerError('Invalid browser action or URL.');
  }
  if (request.action === 'click' || request.action === 'type') {
    if (typeof request.selector !== 'string' || !request.selector.trim()
        || request.selector.includes('\0') || Buffer.byteLength(request.selector) > 1024) {
      throw new WorkerError('Click and type require a bounded CSS selector.');
    }
  } else if (Object.hasOwn(request, 'selector')) {
    throw new WorkerError('A CSS selector is only accepted for click or type.');
  }
  if (request.action === 'type') {
    if (typeof request.text !== 'string' || Buffer.byteLength(request.text) > 8192) {
      throw new WorkerError('Type requires bounded text.');
    }
  } else if (Object.hasOwn(request, 'text')) {
    throw new WorkerError('Text is only accepted for type.');
  }
  if (Object.hasOwn(request, 'allowedHosts') && (!Array.isArray(request.allowedHosts)
      || request.allowedHosts.length > ALLOWED_HOSTS.size
      || request.allowedHosts.some(host => typeof host !== 'string' || !ALLOWED_HOSTS.has(host.toLowerCase())))) {
    throw new WorkerError('Allowed hosts must be selected from the approved academic or local test hosts.', 'url_policy');
  }
  return request;
}

function policyFor(request) {
  const start = parsedUrl(request?.url);
  const local = start?.protocol === 'http:' && LOCAL_HOSTS.has(start.hostname);
  const hosts = request?.allowedHosts ? new Set(request.allowedHosts.map(host => host.toLowerCase())) : ALLOWED_HOSTS;
  const allows = url => Boolean(url && hosts.has(url.hostname) && (local
    ? url.origin === start.origin
    : url.protocol === 'https:' && url.port === '' && PUBLIC_HOSTS.has(url.hostname)));
  if (request && !allows(start)) {
    throw new WorkerError('Browser policy blocked the address. Use an approved academic HTTPS host or a local HTTP test origin.', 'url_policy');
  }
  return { start, local, allows };
}

const sockets = new Set();
function watch(socket) {
  sockets.add(socket);
  socket.setTimeout(10_000, () => socket.destroy());
  socket.on('error', () => socket.destroy());
  socket.once('close', () => sockets.delete(socket));
}

let proxy;
async function startProxy(policy) {
  const ips = new Map();
  let traffic = 0;
  function account(stream, ...destroy) {
    stream.on('data', chunk => {
      traffic += chunk.length;
      if (traffic > MAX_TRAFFIC) {
        for (const item of destroy) item.destroy();
      }
    });
  }
  function pin(host) {
    if (!ips.has(host)) {
      // Dial the validated address itself so Chromium can never re-resolve it.
      ips.set(host, lookup(host, { all: true }).then(addresses => {
        if (!addresses.length || addresses.some(({ address }) => !publicIp(address))) {
          throw new Error('non-public DNS answer');
        }
        return (addresses.find(({ family }) => family === 4) ?? addresses[0]).address;
      }));
    }
    return ips.get(host);
  }

  proxy = http.createServer({ maxHeaderSize: 16384 }, (req, res) => {
    const url = parsedUrl(req.url);
    if (traffic > MAX_TRAFFIC || !policy.local || !policy.allows(url)) {
      res.writeHead(403).end();
      return;
    }
    const headers = { ...req.headers, host: url.host };
    delete headers['proxy-authorization'];
    delete headers['proxy-connection'];
    delete headers.connection;
    delete headers.upgrade;

    const upstream = http.request({
      hostname: url.hostname,
      autoSelectFamily: true,
      lookup(_host, options, callback) {
        const addresses = [{ address: '127.0.0.1', family: 4 }, { address: '::1', family: 6 }];
        if (options.all) callback(null, addresses);
        else callback(null, '127.0.0.1', 4);
      },
      port: url.port || 80,
      method: req.method,
      path: url.pathname + url.search,
      headers,
      agent: false,
    }, reply => {
      res.writeHead(reply.statusCode, reply.headers);
      reply.on('error', () => res.destroy());
      account(reply, upstream, res);
      reply.pipe(res);
    });
    upstream.on('socket', watch);
    upstream.on('error', () => {
      if (res.headersSent) res.destroy();
      else res.writeHead(502).end();
    });
    res.on('close', () => upstream.destroy());
    req.on('error', () => upstream.destroy());
    account(req, upstream, res);
    req.pipe(upstream);
  });
  proxy.maxConnections = 48;
  proxy.on('connection', watch);
  proxy.on('upgrade', (_req, socket) => socket.destroy());
  proxy.on('connect', async (req, socket, head) => {
    const url = /^[a-z0-9.-]+:443$/i.test(req.url) ? parsedUrl('https://' + req.url) : null;
    if (!url || !policy.allows(url) || traffic > MAX_TRAFFIC) {
      socket.end('HTTP/1.1 403 Forbidden\r\nConnection: close\r\n\r\n');
      return;
    }
    try {
      const address = await pin(url.hostname);
      if (socket.destroyed) return;
      const upstream = net.connect({ host: address, port: 443 });
      watch(upstream);
      upstream.once('close', () => socket.destroy());
      socket.once('close', () => upstream.destroy());
      upstream.once('connect', () => {
        socket.write('HTTP/1.1 200 Connection Established\r\n\r\n');
        if (head.length) upstream.write(head);
        account(socket, socket, upstream);
        account(upstream, socket, upstream);
        socket.pipe(upstream).pipe(socket);
      });
    } catch {
      socket.end('HTTP/1.1 502 Bad Gateway\r\nConnection: close\r\n\r\n');
    }
  });
  await new Promise((resolve, reject) => {
    proxy.once('error', reject);
    proxy.listen(0, '127.0.0.1', resolve);
  });
  return proxy.address().port;
}

function playwright() {
  const require = createRequire(import.meta.url);
  const modules = ['playwright', 'playwright-core'];
  const explicitPaths = (process.env.NODE_PATH || '').split(delimiter).filter(isAbsolute)
    .flatMap(directory => modules.map(name => join(directory, name)));
  const repoPaths = modules.map(name => '../athena-backend-handoff/athena-codex-ui/qa/node_modules/' + name);
  const candidates = process.env.ATHENA_BROWSER_USE_EMBEDDED === '1'
    ? explicitPaths : [...modules, ...explicitPaths, ...repoPaths];
  for (const id of candidates) {
    try {
      const { chromium } = require(id);
      if (chromium?.launch) return chromium;
    } catch {}
  }
  throw new WorkerError('Local Playwright is unavailable.');
}

function challengeUrl(raw) {
  const url = parseUrl(raw);
  if (!url) return false;
  const host = url.hostname;
  return /(?:^|\.)(?:hcaptcha\.com|arkoselabs\.com|captcha-delivery\.com)$/.test(host)
    || host === 'challenges.cloudflare.com'
    || (/(?:^|\.)(?:google\.com|recaptcha\.net|gstatic\.com)$/.test(host) && url.pathname.startsWith('/recaptcha/'))
    || url.pathname.startsWith('/cdn-cgi/challenge-platform/');
}

export function captchaMarker() {
  const challengeSelector = [
    '.g-recaptcha', '.h-captcha', '.cf-turnstile', '#challenge-form', '#challenge-stage',
    '#cf-challenge-running', '#cf-challenge-container', '#cf-turnstile',
    '#px-captcha', '#captcha', 'form[action*="captcha" i]',
    'input[name="cf-turnstile-response"]', 'textarea[name="g-recaptcha-response"]',
    'textarea[name="h-captcha-response"]', 'input[name="aws-waf-token"]',
    'iframe[src*="recaptcha" i]', 'iframe[src*="hcaptcha" i]',
    'iframe[src*="challenges.cloudflare.com" i]', 'iframe[src*="arkoselabs" i]',
    'iframe[src*="captcha-delivery.com" i]', 'iframe[title*="captcha" i]',
    'iframe[title*="security challenge" i]',
  ].join(',');
  const title = document.title.slice(0, 500).trim();
  const prompt = /^(?:please\s+)?(?:verify (?:that )?you are (?:a )?human|checking (?:your browser|if the site connection is secure)|(?:complete|solve) the (?:security check|captcha)|enable javascript and cookies to continue)\b/i;
  return Boolean(document.querySelector(challengeSelector)
    || /^(?:just a moment|attention required)\b/i.test(title)
    || /^(?:security check|captcha(?: challenge| required| verification)?)\W*$/i.test(title)
    || prompt.test(title)
    || prompt.test((document.body?.innerText ?? '').slice(0, 2000).trim()));
}

export function readPage(includeSections) {
  const clean = (value, max = 1000) => value?.slice(0, max * 4).replace(/\s+/g, ' ').trim().slice(0, max) ?? '';
  function boundedText(element, limit) {
    if (!element) return '';
    const walker = document.createTreeWalker(element, NodeFilter.SHOW_TEXT);
    let text = '';
    let previousBlock;
    for (let count = 0; count < 1200 && text.length < limit * 2; count += 1) {
      const node = walker.nextNode();
      if (!node) break;
      const parent = node.parentElement;
      if (parent?.closest('script,style,template,noscript,[hidden],[aria-hidden="true"]')) continue;
      if (parent && !parent.getClientRects().length && getComputedStyle(parent).display !== 'contents') continue;
      const block = parent?.closest('article,section,main,div,p,li,h1,h2,h3,h4,h5,h6,pre,blockquote,dd');
      if (previousBlock !== block) text += ' ';
      text += node.data.slice(0, limit * 2 - text.length);
      previousBlock = block;
    }
    return clean(text, limit);
  }
  const fields = new Map();
  const tags = document.getElementsByTagName('meta');
  for (let index = 0; index < Math.min(tags.length, 180); index += 1) {
    const tag = tags[index];
    const name = (tag.name || tag.getAttribute('property') || '').slice(0, 80).toLowerCase();
    if (!fields.has(name)) fields.set(name, []);
    const values = fields.get(name);
    if (values.length === 40) continue;
    const value = clean(tag.content, 10000);
    if (value) values.push(value);
  }
  const meta = (...names) => names.flatMap(name => fields.get(name) ?? []);
  const article = document.querySelector('main article, article')
    ?? document.querySelector('main, [role="main"], #content');
  const content = article ?? document.body;
  const textExcerpt = boundedText(content, 10000);
  const title = clean(meta('citation_title', 'dc.title', 'og:title')[0]
    || boundedText(content?.querySelector('h1'), 1000) || document.title);
  const authors = meta('citation_author', 'dc.creator', 'author');
  if (!authors.length) {
    const byline = document.querySelector('.authors-list, .authors');
    if (byline) {
      const items = byline.getElementsByTagName('a');
      for (let index = 0; index < Math.min(items.length, 100) && authors.length < 40; index += 1) {
        const name = boundedText(items[index].querySelector('.full-name') ?? items[index], 160);
        if (name) authors.push(name);
      }
    }
  }
  const abstract = clean(meta('citation_abstract', 'dc.description')[0]
    || boundedText(document.querySelector('#abstract, .abstract, [role="doc-abstract"]'), 8000)
    || meta('description', 'og:description')[0], 8000).replace(/^abstract\b\s*:?\s*/i, '');
  const links = [];
  for (let index = 0; index < Math.min(document.links.length, 2000) && links.length < 150; index += 1) {
    const anchor = document.links[index];
    if (anchor.href.length <= 4096) links.push({ text: boundedText(anchor, 200), url: anchor.href });
  }
  const sections = [];
  let hasArticleText = Boolean(article && textExcerpt && textExcerpt !== title);
  if (includeSections && content) {
    let section = { heading: '', text: '' };
    const walker = document.createTreeWalker(content, NodeFilter.SHOW_ELEMENT);
    for (let count = 0; count < 3200; count += 1) {
      const item = walker.nextNode();
      if (!item) break;
      if (!item.matches('h2,h3,h4,h5,h6,p,li,pre,blockquote,dd')) continue;
      if (item.closest('nav,header,footer,aside') || !item.getClientRects().length) continue;
      if (/^H[2-6]$/.test(item.tagName)) {
        if (section.text) sections.push(section);
        if (sections.length === 20) break;
        section = { heading: boundedText(item, 200), text: '' };
      } else if (section.text.length < 3000) {
        const value = boundedText(item, 3000);
        if (value) section.text = [section.text, value].filter(Boolean).join('\n\n').slice(0, 3000);
      }
    }
    if (sections.length < 20 && section.text) sections.push(section);
    hasArticleText ||= sections.some(({ text }) => text !== title);
    if (!sections.length && textExcerpt) sections.push({ heading: '', text: textExcerpt.slice(0, 3000) });
  }
  return {
    title, textExcerpt, links, sections, hasArticleText,
    authors: [...new Set(authors.slice(0, 40).map(name => name.slice(0, 160)))],
    abstract, pdf: clean(meta('citation_pdf_url')[0], 4096),
    doi: clean(meta('citation_doi', 'dc.identifier', 'prism.doi')[0], 300),
    arxivId: clean(meta('citation_arxiv_id')[0], 80),
  };
}

let browser;
let responseUrl = '';
let finishing = false;
function failure(error) {
  return {
    ok: false, url: responseUrl, title: '', textExcerpt: '', links: [], screenshotBase64: null,
    paperMeta: { title: null, authors: [], abstract: null, pdfUrl: null, doi: null, arxivId: null },
    ...(error.blocked ? { blocked: error.blocked } : {}), error: error.message,
  };
}

let timeout;
async function finish(result) {
  if (finishing) return;
  finishing = true;
  clearTimeout(timeout);
  for (const socket of sockets) socket.destroy();
  proxy?.close();
  if (browser) {
    let cleanupTimer;
    await Promise.race([
      browser.close().catch(() => {}),
      new Promise(resolve => { cleanupTimer = setTimeout(resolve, 500); }),
    ]);
    clearTimeout(cleanupTimer);
  }
  let output = JSON.stringify({ ...result, computerUsePolicy: POLICY });
  if (Buffer.byteLength(output) + 1 > MAX_OUTPUT) {
    output = JSON.stringify({
      ...failure(new WorkerError('Browser output exceeds the output limit.')),
      computerUsePolicy: POLICY,
    });
  }
  process.stdout.write(output + '\n', () => process.exit(0));
}

async function run() {
  const request = statusOnly ? null : await readRequest();
  const policy = policyFor(request);
  responseUrl = policy.start?.href ?? '';
  const chromium = playwright();
  let proxyPort;
  try {
    proxyPort = await startProxy(policy);
  } catch {
    throw new WorkerError('The sandboxed browser could not start its local network filter.');
  }
  try {
    browser = await chromium.launch({
      executablePath: process.env.ATHENA_TEST_CHROMIUM || undefined,
      chromiumSandbox: true,
      headless: true,
      timeout: 8000,
      proxy: { server: `http://127.0.0.1:${proxyPort}`, bypass: '<-loopback>' },
      args: [
        '--host-resolver-rules=MAP * ~NOTFOUND, EXCLUDE 127.0.0.1',
        '--disable-quic',
        '--force-webrtc-ip-handling-policy=disable_non_proxied_udp',
      ],
    });
  } catch {
    throw new WorkerError('Local Chromium could not launch with its sandbox enabled.');
  }
  const context = await browser.newContext({
    acceptDownloads: false,
    serviceWorkers: 'block',
    viewport: { width: 1120, height: 760 },
    deviceScaleFactor: 1,
  });
  return executeInContext(context, request);
}

export async function executeInContext(context, request) {
  if (request !== null) validateRequest(request);
  const policy = policyFor(request);
  if (!context.routeWebSocket) throw new WorkerError('Local Playwright must support WebSocket routing.');
  await context.routeWebSocket(/.*/, socket => socket.close());
  await context.addInitScript(() => {
    // Page WebSocket routing does not cover WebSockets created inside workers.
    for (const name of ['Worker', 'SharedWorker', 'RTCPeerConnection', 'webkitRTCPeerConnection', 'WebTransport']) {
      Object.defineProperty(globalThis, name, { configurable: false, value: undefined, writable: false });
    }
  });
  let page;
  let blockedNavigation = false;
  let challenged = false;
  let accessDenied = false;
  let pdfDocument = false;
  await context.route('**/*', async route => {
    const pending = route.request();
    if (challengeUrl(pending.url())) {
      challenged = true;
      return route.abort('blockedbyclient');
    }
    if (pending.isNavigationRequest()) {
      try {
        const frame = pending.frame();
        if (frame.page() !== page) return route.abort('blockedbyclient');
        if (!frame.parentFrame() && !policy.allows(parsedUrl(pending.url()))) blockedNavigation = true;
      } catch {
        return route.abort('blockedbyclient');
      }
    }
    if (!policy.allows(parsedUrl(pending.url()))) return route.abort('blockedbyclient');
    return route.fallback();
  });
  page = await context.newPage();
  context.on('page', popup => void popup.close().catch(() => {}));
  page.on('download', download => void download.cancel().catch(() => {}));
  page.on('filechooser', () => {});
  page.on('dialog', dialog => void dialog.dismiss().catch(() => {}));
  page.on('framenavigated', frame => {
    if (frame === page.mainFrame() && !policy.allows(parsedUrl(frame.url()))) blockedNavigation = true;
  });
  page.on('request', request => {
    if (challengeUrl(request.url())) challenged = true;
  });
  page.on('response', response => {
    const headers = response.headers();
    if (headers['cf-mitigated'] === 'challenge') challenged = true;
    const pending = response.request();
    if (!pending.isNavigationRequest()) return;
    const location = headers.location && response.status() >= 300 && response.status() < 400;
    const destination = location ? parseUrl(headers.location, response.url()) : null;
    if (destination && challengeUrl(destination.href)) challenged = true;
    try {
      if (pending.frame() === page.mainFrame()) {
        if (location && !policy.allows(parsedUrl(destination?.href))) blockedNavigation = true;
        accessDenied = [401, 403, 429].includes(response.status());
        pdfDocument = /^application\/pdf\b/i.test(headers['content-type'] ?? '');
      }
    } catch {
      // A popup's navigation can begin before there is a frame to inspect.
    }
  });
  if (request === null) return { available: true, computerUsePolicy: POLICY };

  const policyError = () => new WorkerError('Browser policy blocked the page navigation.', 'url_policy');
  const captchaError = () => new WorkerError('The page requires human verification or a CAPTCHA.', 'captcha_detected');
  const accessError = () => new WorkerError('The site denied automated access or requires verification.', 'access_denied');
  const pdfError = () => new WorkerError('This source is a PDF. Open it in the Paper Reader.');
  async function checkPage() {
    if (challenged) throw captchaError();
    if (blockedNavigation || !policy.allows(parsedUrl(page.url()))) throw policyError();
    try {
      const frames = page.frames();
      if (frames.length > 30) throw new Error('too many frames');
      for (const frame of frames) {
        if (await frame.evaluate(captchaMarker)) throw captchaError();
      }
      if (challenged) throw captchaError();
    } catch (error) {
      if (error instanceof WorkerError) throw error;
      throw new WorkerError('The page could not be checked for human verification.', 'captcha_detected');
    }
    if (accessDenied) throw accessError();
  }

  let response;
  try {
    response = await page.goto(policy.start.href, { waitUntil: 'domcontentloaded', timeout: 9000 });
  } catch (error) {
    if (challenged) throw captchaError();
    if (blockedNavigation) throw policyError();
    if (request.action === 'extract_paper' && pdfDocument) throw pdfError();
    if (accessDenied || /net::ERR_(?:INVALID_AUTH_CREDENTIALS|MISSING_AUTH_CREDENTIALS|UNSUPPORTED_AUTH_SCHEME)\b/.test(error.message)) {
      throw accessError();
    }
    throw new WorkerError('The page could not be loaded in the sandboxed browser.');
  }
  if (request.action === 'extract_paper' && pdfDocument && !challenged) throw pdfError();
  await checkPage();
  if ([401, 403, 429].includes(response?.status())) throw accessError();
  if (!response?.ok()) throw new WorkerError('The site did not return a successful page response.');
  if (request.action === 'click' || request.action === 'type') {
    try {
      const target = page.locator('css=' + request.selector);
      if (request.action === 'click') await target.click({ trial: true, timeout: 3000 });
      else await target.waitFor({ state: 'visible', timeout: 3000 });
      await checkPage();
      if (request.action === 'click') await target.click({ timeout: 3000 });
      else await target.fill(request.text, { timeout: 3000 });
      await page.waitForLoadState('domcontentloaded', { timeout: 2000 });
    } catch (error) {
      if (challenged) throw captchaError();
      if (blockedNavigation) throw policyError();
      if (error instanceof WorkerError) throw error;
      if (accessDenied) throw accessError();
      throw new WorkerError('The browser could not interact with the requested element.');
    }
  }
  await checkPage();
  const screenshot = request.action !== 'extract_paper'
    ? await page.screenshot({ type: 'png', animations: 'disabled', timeout: 4000 })
    : null;
  const url = page.url();
  const data = await page.evaluate(readPage, request.action === 'extract_paper');
  await checkPage();
  if (page.url() !== url) throw new WorkerError('The page changed while the browser collected its result.');
  if (request.action === 'extract_paper' && !data.hasArticleText && !data.abstract) {
    throw new WorkerError('The page has no readable article text or abstract.');
  }

  const approvedLink = raw => {
    const link = raw && parseUrl(raw, url);
    return link && policy.allows(parsedUrl(link.href)) ? link.href : null;
  };
  const links = [];
  const seen = new Set();
  for (const link of data.links) {
    const address = approvedLink(link.url);
    if (address && !seen.has(address)) {
      links.push({ text: link.text, url: address });
      seen.add(address);
      if (links.length === 40) break;
    }
  }
  const address = new URL(url);
  const arxivId = data.arxivId || (/^(?:www\.)?arxiv\.org$/.test(address.hostname)
    ? address.pathname.match(/^\/(?:abs|pdf|html)\/(.+?)(?:\.pdf)?\/?$/)?.[1] ?? '' : '');
  const validArxiv = /^(?:\d{4}\.\d{4,5}|[a-z.-]{1,48}\/\d{7})(?:v\d{1,6})?$/i.test(arxivId);
  const doi = (data.doi || (/^(?:dx\.)?doi\.org$/.test(address.hostname) ? address.pathname.slice(1) : ''))
    .replace(/^(?:doi:\s*|https?:\/\/(?:dx\.)?doi\.org\/)/i, '');
  const paperMeta = {
    title: data.title || null,
    authors: data.authors,
    abstract: data.abstract || null,
    pdfUrl: approvedLink(data.pdf) || links.find(link => /\.pdf(?:[?#]|$)|arxiv\.org\/pdf\//i.test(link.url))?.url || null,
    doi: /^10\.\d{4,9}\/[a-z0-9._;()/:+-]+$/i.test(doi) ? doi : null,
    arxivId: validArxiv ? arxivId : null,
  };
  return {
    ok: true, url, title: data.title, textExcerpt: data.textExcerpt, links,
    screenshotBase64: screenshot?.toString('base64') ?? null,
    paperMeta,
    computerUsePolicy: POLICY,
    ...(request.action === 'extract_paper' ? {
      paper: { title: data.title, authors: data.authors, abstract: data.abstract, sections: data.sections, url },
    } : {}),
  };
}

function fail(error) {
  const safeError = error instanceof WorkerError ? error : new WorkerError('The sandboxed browser operation failed.');
  return finish(statusOnly ? { available: false, error: safeError.message } : failure(safeError));
}
const entryPoint = import.meta.main ?? (process.argv[1] && pathToFileURL(process.argv[1]).href === import.meta.url);
if (entryPoint) {
  timeout = setTimeout(() => void fail(new WorkerError('The browser action exceeded its time limit.')), DEADLINE);
  process.once('SIGTERM', () => void fail(new WorkerError('The browser action was interrupted.')));
  process.once('SIGINT', () => void fail(new WorkerError('The browser action was interrupted.')));
  run().then(finish, fail);
}
