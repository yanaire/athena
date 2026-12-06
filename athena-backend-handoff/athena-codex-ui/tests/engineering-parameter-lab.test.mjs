import assert from 'node:assert/strict';
import { createHash } from 'node:crypto';
import { readFileSync } from 'node:fs';
import { createRequire } from 'node:module';
import test from 'node:test';
import { runInNewContext } from 'node:vm';
import '../ui/engineering-parameter-lab.js';

const read = path => readFileSync(new URL(path, import.meta.url), 'utf8');
const source = read('../ui/engineering-parameter-lab.js');
const scriptOptions = { filename: 'ui/engineering-parameter-lab.js' };
const csp = JSON.parse(read('../../../src-tauri/tauri.conf.json')).app.security.csp;
const {
  canonicalJSON, createSession, defaults, escapeXML, latex, magnitudeAt,
  receipt, responseAt, sha256Fallback, solve, svg
} = globalThis.AthenaParameterLab;

function near(actual, expected, tolerance = 1e-8) {
  assert.equal(typeof actual, 'number');
  assert.ok(Math.abs(actual - expected) <= tolerance, `${actual} should be within ${tolerance} of ${expected}`);
}

test('the classic browser script adds one Parameter Lab entry after shell startup', () => {
  const children = [];
  const host = { append(button) { button.parentNode = this; children.push(button); } };
  const root = {
    dataset: {},
    querySelector(selector) { return { '.ac-chat-suggestions': host, '.apl-home': children[0] }[selector]; }
  };
  const document = Object.assign(new EventTarget(), {
    readyState: 'loading',
    querySelector: selector => selector === '#athena-codex' ? root : null,
    createElement: () => new EventTarget()
  });
  const window = new EventTarget();
  class MutationObserver { observe() {} }
  runInNewContext(source, { document, window, MutationObserver }, scriptOptions);
  assert.equal(typeof window.AthenaParameterLab.open, 'function');
  assert.equal(children.length, 0);
  document.dispatchEvent(new Event('DOMContentLoaded'));
  window.dispatchEvent(new Event('athena:ready'));
  assert.deepEqual(children.map(button => button.textContent), ['Parameter Lab']);
  assert.equal(children[0].type, 'button');
});

test('RC cutoff and time constant match the magnitude and voltage step', () => {
  const params = { mode: 'RC', rKOhm: 2, cUF: 4, lMH: 10, vinV: 3 };
  const metrics = solve('circuit', params);
  near(metrics.tauS, 0.008);
  near(metrics.rcCutoffHz, 1 / (2 * Math.PI * 0.008));
  near(metrics.cutoffHz, metrics.rcCutoffHz);
  near(magnitudeAt(params, 0), 0);
  near(magnitudeAt(params, metrics.cutoffHz), -10 * Math.log10(2));
  near(responseAt('circuit', params, 0), 0);
  near(responseAt('circuit', params, metrics.tauS), 3 * (1 - Math.exp(-1)));
  assert.equal(metrics.resonantHz, null);
  assert.equal(metrics.zeta, null);
});

test('1 kΩ and 1 µF give a cutoff of 159.155 Hz and a 1 ms time constant', () => {
  const params = { ...defaults('circuit'), mode: 'RC', rKOhm: 1, cUF: 1 };
  const metrics = solve('circuit', params);
  near(metrics.cutoffHz, 159.155, 0.0005);
  near(metrics.tauS, 0.001);
  near(magnitudeAt(params, metrics.cutoffHz), -10 * Math.log10(2));
});

test('RLC reports the actual half-power crossing and only marks resonance when it exists', () => {
  const params = { mode: 'RLC', rKOhm: 0.1, cUF: 1, lMH: 40, vinV: 2 };
  const metrics = solve('circuit', params);
  const omega = 5000;
  const zeta = 0.25;
  const peakTime = Math.PI / (omega * Math.sqrt(1 - zeta ** 2));
  near(metrics.zeta, zeta);
  near(metrics.resonantHz, omega * Math.sqrt(1 - 2 * zeta ** 2) / (2 * Math.PI));
  near(metrics.cutoffHz, omega * Math.sqrt((1.75 + Math.sqrt(1.75 ** 2 + 4)) / 2) / (2 * Math.PI));
  near(magnitudeAt(params, 0), 0);
  near(magnitudeAt(params, metrics.cutoffHz), -10 * Math.log10(2));
  assert.ok(magnitudeAt(params, metrics.resonantHz) > 0);
  assert.ok(magnitudeAt(params, metrics.resonantHz) > magnitudeAt(params, metrics.resonantHz * 1.05));
  near(responseAt('circuit', params, 0), 0);
  near(responseAt('circuit', params, peakTime), 2 * (1 + Math.exp(-zeta * omega * peakTime)));
  near(responseAt('circuit', params, 1), 2);

  for (const rKOhm of [0.3, 0.4, 0.8]) {
    const nonresonant = { ...params, rKOhm };
    const result = solve('circuit', nonresonant);
    assert.equal(result.resonantHz, null);
    near(magnitudeAt(nonresonant, result.cutoffHz), -10 * Math.log10(2));
    assert.ok(responseAt('circuit', nonresonant, 1 / omega) > 0);
    near(responseAt('circuit', nonresonant, 1), 2);
  }
});

// Reference roots of |1 - y(t)/K| = 0.02 for ωₙ = 10 rad/s.
for (const [zeta, regime, expectedSettlingS] of [
  [0.2, 'Underdamped', 1.960190373],
  [0.5, 'Underdamped', 0.807634897],
  [0.9, 'Underdamped', 0.469959699],
  [1, 'Critically Damped', 0.583392170],
  [1.5, 'Overdamped', 1.065468544]
]) {
  test(`${regime} control step at ζ=${zeta} reports the exact last 2% crossing and correct peak`, () => {
    const omegaN = 10;
    const gain = 3;
    const params = { omegaN, zeta, gain };
    const { overshootPct, settlingS, peakS, regime: actualRegime } = solve('control', params);
    const error = time => Math.abs(responseAt('control', params, time) / gain - 1);
    assert.equal(actualRegime, regime);
    near(responseAt('control', params, 0), 0);
    near(responseAt('control', params, 25), gain);
    near(settlingS, expectedSettlingS, 1e-6);
    near(error(settlingS), 0.02, 1e-6);
    assert.ok(error(settlingS - 0.0001) > 0.02);
    for (let offset = 0.0001; offset < 8; offset += 0.001) {
      assert.ok(error(settlingS + offset) <= 0.020001, `Later excursion at ζ=${zeta}`);
    }

    if (zeta < 1) {
      const omegaD = omegaN * Math.sqrt(1 - zeta ** 2);
      near(peakS, Math.PI / omegaD);
      near(overshootPct, 100 * Math.exp(-zeta * omegaN * peakS));
      near(responseAt('control', params, peakS), gain * (1 + overshootPct / 100));
      if (zeta === 0.5) assert.ok(settlingS > 2 * peakS);
    } else {
      assert.equal(overshootPct, 0);
      assert.equal(peakS, null);
    }
  });
}

test('cantilever calculations use SI units for tip deflection, root stress, mass and safety factor', () => {
  const params = { lengthMM: 250, widthMM: 30, thicknessMM: 5, forceN: 50, material: 'aluminum' };
  const { tipMM, stressMPa, massG, safetyFactor } = solve('beam', params);
  const length = params.lengthMM / 1000;
  const width = params.widthMM / 1000;
  const thickness = params.thicknessMM / 1000;
  const secondMoment = width * thickness ** 3 / 12;
  near(tipMM, 1000 * params.forceN * length ** 3 / (3 * 68.9e9 * secondMoment));
  near(stressMPa, params.forceN * length * (thickness / 2) / secondMoment / 1e6);
  near(massG, 1000 * 2700 * length * width * thickness);
  near(safetyFactor, 276 / stressMPa);

  for (const material of ['titanium', 'steel', 'carbon']) {
    const result = solve('beam', { ...params, material });
    assert.ok(result.tipMM > 0 && result.massG > 0 && result.safetyFactor > 0);
    near(result.stressMPa, stressMPa);
  }
});

test('zero beam load preserves mass and has no finite safety factor', () => {
  const params = defaults('beam');
  const unloaded = solve('beam', { ...params, forceN: 0 });
  assert.equal(unloaded.tipMM, 0);
  assert.equal(unloaded.stressMPa, 0);
  assert.equal(unloaded.safetyFactor, null);
  assert.equal(unloaded.massG, solve('beam', params).massG);
});

test('pinning captures a baseline independent of later edits and snapshots', () => {
  const session = createSession('control');
  const start = session.snapshot();
  session.pin();
  session.set({ zeta: 1, omegaN: start.params.omegaN * 1.25 });
  const current = session.snapshot();
  assert.deepEqual(current.baseline.params, start.params);
  assert.deepEqual(current.baseline.metrics, start.metrics);
  near(current.delta.settlingS, current.metrics.settlingS - start.metrics.settlingS);
  assert.equal(current.delta.peakS, null);
  assert.deepEqual(start.params, defaults('control'));
  assert.deepEqual(current.params, session.snapshot().params);
  const exposedSnapshot = session.snapshot();
  Reflect.set(exposedSnapshot.baseline.params, 'zeta', 7);
  Reflect.set(exposedSnapshot.baseline.metrics, 'settlingS', 999);
  assert.deepEqual(session.snapshot().baseline, current.baseline);
  assert.deepEqual(session.snapshot().baseline.params, start.params);
  assert.deepEqual(session.snapshot().baseline.metrics, start.metrics);

  session.pin();
  const repinned = session.snapshot();
  assert.deepEqual(repinned.baseline.params, current.params);
  assert.equal(repinned.delta.settlingS, 0);
  assert.deepEqual(current.baseline.params, start.params);
});

test('rejecting an invalid parameter patch preserves both candidate and baseline', () => {
  const session = createSession('beam');
  session.pin();
  const snapshot = session.snapshot();
  assert.throws(() => session.set({ forceN: 40, lengthMM: -10 }), RangeError);
  assert.throws(() => session.set({ material: '<script>' }), RangeError);
  assert.deepEqual(session.snapshot(), snapshot);
});

const canonical = '{"a":[{"x":1,"y":2},null],"z":"한글 ⚙"}';
const nodeSHA256 = value => createHash('sha256').update(value, 'utf8').digest('hex');

test('canonical JSON recursively sorts object keys and preserves array order', () => {
  const first = { z: '한글 ⚙', a: [{ y: 2, x: 1 }, null] };
  const reordered = { a: [{ x: 1, y: 2 }, null], z: '한글 ⚙' };
  assert.equal(canonicalJSON(first), canonical);
  assert.equal(canonicalJSON(reordered), canonical);
});

test('SHA-256 fallback agrees with Node for UTF-8 and across padding block boundaries', () => {
  for (const value of ['', 'abc', canonical, 'a'.repeat(55), 'a'.repeat(56), '데이터'.repeat(90)]) {
    assert.equal(sha256Fallback(value), nodeSHA256(value));
  }
});

test('receipts are deterministic and change when a candidate changes', async () => {
  const session = createSession('beam');
  session.pin();
  const snapshot = session.snapshot();
  const proof = await receipt(snapshot);
  assert.equal(proof.sha256, nodeSHA256(proof.canonical));
  const fields = JSON.parse(proof.canonical);
  assert.equal(canonicalJSON(fields), proof.canonical);
  assert.equal(fields.id, snapshot.id);
  assert.equal(fields.units.forceN, 'N');
  assert.deepEqual(fields.candidate.params, snapshot.params);
  assert.deepEqual(fields.baseline.metrics, snapshot.baseline.metrics);
  assert.deepEqual(await receipt(snapshot), proof);
  session.set({ forceN: snapshot.params.forceN * 1.1 });
  assert.notEqual((await receipt(session.snapshot())).sha256, proof.sha256);
});

test('receipts still hash correctly when Web Crypto is unavailable', async () => {
  const isolated = { TextEncoder };
  runInNewContext(source, isolated, scriptOptions);
  const snapshot = createSession('circuit').snapshot();
  const proof = await isolated.AthenaParameterLab.receipt(snapshot);
  assert.equal(proof.sha256, nodeSHA256(proof.canonical));
  assert.equal(proof.canonical, (await receipt(snapshot)).canonical);
});

test('the Lab avoids inline scripts and dynamic evaluation under the native CSP', () => {
  const policy = csp.match(/(?:^|;)\s*script-src\s+([^;]+)/)?.[1];
  assert.match(policy, /'self'/);
  assert.doesNotMatch(policy, /'unsafe-(?:inline|eval)'/);
  assert.doesNotMatch(source, /\beval\s*\(|\bnew\s+Function\s*\(|<script\b|\son\w+\s*=["']|javascript:/i);
});

for (const id of ['circuit', 'control', 'beam']) {
  test(`${id} exports a LaTeX table and matching browser-safe vector figure`, () => {
    const session = createSession(id);
    session.pin();
    const snapshot = session.snapshot();
    const report = latex(snapshot);
    const table = report.match(/\\begin\{tabular\}\{lrr\}\n([\s\S]+?)\\end\{tabular\}/)?.[1];
    assert.ok(table);
    const rows = table.split('\n').filter(row => row.endsWith(String.raw` \\`));
    assert.ok(rows.length > 2);
    for (const row of rows) assert.equal(row.match(/(?<!\\)&/g)?.length, 2);
    assert.match(report, /\\(?:includesvg|includegraphics)\b/);
    assert.ok(report.includes(`athena-${id}`));
    assert.doesNotMatch(report, /NaN|Infinity|undefined/);

    const figure = svg(snapshot);
    assert.match(figure, /<svg\b[^>]*xmlns="http:\/\/www.w3.org\/2000\/svg"/);
    assert.match(figure, /<(?:path|line|polyline|polygon)\b/);
    assert.match(figure, /<polyline\b[^>]*stroke-dasharray=/);
    assert.match(figure, /Baseline \(v1\)/);
    assert.match(figure, /Candidate \(v2\)/);
    assert.doesNotMatch(figure, /<(?:script|foreignObject|image)\b|\son\w+\s*=|(?:javascript:|(?:href|src)\s*=\s*["']https?:)|NaN|Infinity|undefined/i);
    if (id === 'circuit') {
      assert.match(figure, /[−-]3(?:\.01)?\s*dB/);
      assert.match(figure, /<circle\b/);
    }
    if (id === 'beam') assert.notEqual(svg(snapshot, 15), svg(snapshot, 65));
  });
}

test('XML escapes characters that can change element and attribute boundaries', () => {
  const escaped = escapeXML(`<path data-foo="a'b"> &`)
    .replace(/&(?:apos|#39|#x27);/gi, '&apos;')
    .replace(/&(?:#34|#x22);/gi, '&quot;');
  assert.equal(escaped, '&lt;path data-foo=&quot;a&apos;b&quot;&gt; &amp;');
});

test('Parameter Lab integrates with the real Chat Canvas under the native CSP', { timeout: 20000 }, async t => {
  let chromium;
  try {
    const requireQa = createRequire(new URL('../qa/package.json', import.meta.url));
    ({ chromium } = requireQa('playwright'));
  } catch (error) {
    if (error.code === 'MODULE_NOT_FOUND') return t.skip('Playwright is absent from the QA dependencies');
    throw error;
  }
  let browser;
  try {
    browser = await chromium.launch({ args: process.platform === 'darwin' ? ['--single-process'] : [] });
  } catch (error) {
    if (/Executable doesn't exist/.test(error.message)) return t.skip('Playwright Chromium headless shell is absent');
    throw error;
  }
  t.after(() => browser.close());

  const page = await browser.newPage({ viewport: { width: 1280, height: 900 }, reducedMotion: 'reduce' });
  page.setDefaultTimeout(3500);
  const errors = [];
  page.on('pageerror', error => errors.push(error.message));
  await page.addInitScript(() => {
    window.labCspViolations = [];
    document.addEventListener('securitypolicyviolation', event => {
      window.labCspViolations.push([event.effectiveDirective, event.blockedURI]);
    });
  });
  const origin = 'http://tauri.localhost';
  const components = ['unified-chat-canvas', 'side-view-workbench', 'engineering-parameter-lab'];
  const assets = new Map();
  const tags = components.map(component => {
    assets.set(`/${component}.css`, { type: 'text/css', body: read(`../ui/${component}.css`) });
    assets.set(`/${component}.js`, { type: 'text/javascript', body: read(`../ui/${component}.js`) });
    return `<link rel="stylesheet" href="/${component}.css"><script src="/${component}.js" defer></script>`;
  });
  assets.set('/', { type: 'text/html', body: `<!doctype html><html lang="en"><head>${tags.join('')}</head>
    <body><main id="athena-codex" data-project-id="lab-project" data-session-id="lab-session"></main></body></html>` });
  await page.route('**/*', route => {
    const url = new URL(route.request().url());
    const asset = url.origin === origin && assets.get(url.pathname);
    return asset ? route.fulfill({ body: asset.body, headers: {
      'content-type': asset.type + '; charset=utf-8', 'content-security-policy': csp
    } }) : route.abort();
  });
  await page.goto(origin);

  const entry = page.locator('.auc-nav').getByRole('button', { name: 'Parameter Lab', exact: true });
  const lab = page.locator('#sv-canvas .apl-lab');
  const button = name => lab.getByRole('button', { name, exact: true });
  const resistance = lab.locator('#apl-input-rKOhm');
  const metrics = lab.getByRole('table', { name: 'Analytical results' });
  const figure = lab.getByRole('img');
  await entry.click();
  await lab.waitFor();
  assert.equal(await entry.count(), 1);
  assert.equal(await page.getByRole('tab', { name: 'Canvas' }).getAttribute('aria-selected'), 'true');
  await button('Pin Baseline (v1)').click();
  await resistance.fill('2.000031');
  const comparison = await metrics.innerText();
  const overlay = await figure.innerHTML();
  assert.match(comparison, /Δ \(v2 − v1\)/);
  const cutoffDelta = metrics.getByRole('row', { name: /Half-power cutoff/ }).getByRole('cell').last();
  near(Number(await cutoffDelta.innerText()), -79.579, 0.001);
  assert.match(overlay, /Baseline \(v1\)/);

  await page.locator('#athena-codex').evaluate(root => {
    root.dataset.projectId = root.dataset.projectId;
    root.dataset.sessionId = root.dataset.sessionId;
  });
  assert.equal(await lab.isVisible(), true);
  assert.equal(await resistance.inputValue(), '2.000031');
  assert.equal(await metrics.innerText(), comparison);
  assert.equal(await figure.innerHTML(), overlay);

  await page.evaluate(() => {
    window.AthenaSideView.open('canvas', { artifact: { title: 'External result', kind: 'table', data: { rows: [[1]] } } });
  });
  await lab.waitFor({ state: 'hidden' });
  await page.locator('#sv-artifact').getByText('External result', { exact: true }).waitFor();
  const openLab = () => page.evaluate(() => { window.AthenaParameterLab.open('circuit'); });
  await openLab();
  assert.equal(await resistance.inputValue(), '2.000031');
  assert.equal(await metrics.innerText(), comparison);

  await page.locator('#athena-codex').evaluate(root => { root.dataset.sessionId = 'next-session'; });
  await lab.waitFor({ state: 'hidden' });
  await openLab();
  assert.equal(await resistance.inputValue(), '1');
  assert.doesNotMatch(await metrics.innerText(), /Δ/);
  assert.doesNotMatch(await figure.innerHTML(), /Baseline \(v1\)/);
  assert.deepEqual(await page.evaluate(() => window.labCspViolations), []);
  assert.deepEqual(errors, []);
});
