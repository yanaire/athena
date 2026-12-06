// Self-contained analytical presets for Athena's Canvas and the Node verification suite.
(() => {
  'use strict';

  const TAU = 2 * Math.PI;
  const band = 0.02;
  const materials = {
    aluminum: {name: 'Aluminum 6061-T6', modulusGPa: 68.9, densityKgM3: 2700, strengthMPa: 276, basis: 'Kaiser 6061-T6 typical yield',
      reference: 'https://online.kaiseraluminum.com/depot/PublicProductInformation/Document/1015/Kaiser_Aluminum_6061_Sheet_Coil_and_Plate.pdf'},
    titanium: {name: 'Titanium Ti-6Al-4V', modulusGPa: 113.8, densityKgM3: 4420, strengthMPa: 828, basis: 'TIMET annealed grade 5 minimum yield',
      reference: 'https://www.timet.com/assets/local/documents/datasheets/alphaandbetaalloys/6-4.pdf'},
    steel: {name: 'Steel 304', modulusGPa: 193, densityKgM3: 7900, strengthMPa: 193, basis: 'Carpenter annealed 304/304L typical yield',
      reference: 'https://www.carpentertechnology.com/hubfs/7407324/Material%20Saftey%20Data%20Sheets/304L.pdf'},
    carbon: {name: 'Carbon fiber (longitudinal)', modulusGPa: 150, densityKgM3: 1600, strengthMPa: 1690, basis: 'Illustrative longitudinal laminate using Toray TL-series density and T700S/epoxy coupon flexural strength',
      reference: 'https://www.toraycma.com/wp-content/uploads/T700S-Data-Sheet.pdf', densityReference: 'https://www.cf-composites.toray/resources/data_sheets/modal2.html'}
  };
  const presets = {
    circuit: {name: 'Circuit & Bode', tab: 'Circuit', params: {mode: 'RC', rKOhm: 1, cUF: 1, lMH: 10, vinV: 5}},
    control: {name: 'Second-order dynamics', tab: 'Control', params: {omegaN: 10, zeta: 0.5, gain: 1}},
    beam: {name: 'Cantilever beam', tab: 'Beam', params: {lengthMM: 200, widthMM: 25, thicknessMM: 5, forceN: 10, material: 'aluminum'}}
  };
  // Quantities share one unit contract across controls, plots, tables and receipts.
  const quantities = {
    mode: ['Topology', '', ''], rKOhm: ['Resistance R', 'kΩ', '\\mathrm{k}\\Omega', 0.01, 100, 0.01],
    cUF: ['Capacitance C', 'µF', '\\mu\\mathrm{F}', 0.01, 100, 0.01],
    lMH: ['Inductance L', 'mH', '\\mathrm{mH}', 0.1, 100, 0.1],
    vinV: ['Input step', 'V', '\\mathrm{V}', 0.01, 50, 0.01],
    omegaN: ['Natural frequency', 'rad/s', '\\mathrm{rad\\,s^{-1}}', 0.1, 100, 0.1],
    zeta: ['Damping ratio', '', '', 0.01, 5, 0.01], gain: ['DC gain', '', '', 0.01, 20, 0.01],
    material: ['Material', '', ''], lengthMM: ['Length L', 'mm', '\\mathrm{mm}', 10, 500, 1],
    widthMM: ['Width W', 'mm', '\\mathrm{mm}', 1, 100, 0.5], thicknessMM: ['Thickness H', 'mm', '\\mathrm{mm}', 0.5, 50, 0.1],
    forceN: ['Tip load F', 'N', '\\mathrm{N}', 0, 100, 0.1],
    cutoffHz: ['Half-power cutoff', 'Hz', '\\mathrm{Hz}'], tauS: ['RC product', 's', '\\mathrm{s}'],
    rcCutoffHz: ['1 / (2πRC)', 'Hz', '\\mathrm{Hz}'], naturalHz: ['LC frequency f₀', 'Hz', '\\mathrm{Hz}'],
    resonantHz: ['Bode peak frequency', 'Hz', '\\mathrm{Hz}'], overshootPct: ['Overshoot', '%', '\\%'],
    settlingS: ['2% settling time', 's', '\\mathrm{s}'], peakS: ['First peak time', 's', '\\mathrm{s}'], regime: ['Stable response', '', ''],
    tipMM: ['Tip deflection', 'mm', '\\mathrm{mm}'], stressMPa: ['Root bending stress', 'MPa', '\\mathrm{MPa}'],
    safetyFactor: ['Safety factor', '', ''], massG: ['Mass', 'g', '\\mathrm{g}'],
    modulusGPa: ['Elastic modulus', 'GPa', '\\mathrm{GPa}'], densityKgM3: ['Density', 'kg/m³', '\\mathrm{kg\\,m^{-3}}'],
    strengthMPa: ['Reference strength', 'MPa', '\\mathrm{MPa}']
  };
  function defaults(id) {
    if (!Object.hasOwn(presets, id)) throw new RangeError('Unknown lab preset.');
    return {...presets[id].params};
  }
  function parameters(id, input) {
    const p = defaults(id);
    for (const [key, value] of Object.entries(input)) {
      if (!Object.hasOwn(p, key)) throw new RangeError('Unknown parameter: ' + key);
      const [, , , min, max] = quantities[key];
      const valid = key === 'mode' ? ['RC', 'RLC'].includes(value)
        : key === 'material' ? typeof value === 'string' && Object.hasOwn(materials, value)
        : Number.isFinite(value) && value >= min && value <= max;
      if (!valid) throw new RangeError('Out of range: ' + key);
      p[key] = value;
    }
    return Object.freeze(p);
  }
  function oscillatorError(x, z) {
    if (z < 1) {
      const b = Math.sqrt((1 - z) * (1 + z));
      return Math.exp(-z * x) * (Math.cos(b * x) + z * Math.sin(b * x) / b);
    }
    if (z === 1) return (1 + x) * Math.exp(-x);
    const gap = 2 * Math.sqrt((z - 1) * (z + 1));
    const slow = 1 / (z + gap / 2);
    return Math.exp(-slow * x) * (1 - slow * Math.expm1(-gap * x) / gap);
  }
  function settlingTime(w, z) {
    let left = 0, limit = Infinity, sign = 1;
    if (z < 1) {
      const halfPeriod = Math.PI / Math.sqrt((1 - z) * (1 + z));
      // Extrema occur at nπ/β. Start at the last extremum strictly outside the band.
      const periods = -Math.log(band) / (z * halfPeriod);
      const n = Math.max(0, Math.ceil(periods - 8 * Number.EPSILON * Math.max(1, periods)) - 1);
      left = n * halfPeriod;
      limit = (n + 1) * halfPeriod;
      sign = n % 2 ? -1 : 1;
    }
    let right = Math.min(limit, left + 1);
    while (sign * oscillatorError(right, z) > band) right = Math.min(limit, left + 2 * (right - left));
    for (let i = 0; i < 64; i++) {
      const mid = (left + right) / 2;
      if (sign * oscillatorError(mid, z) > band) left = mid;
      else right = mid;
    }
    return right / w;
  }
  function circuitModel(p) {
    const r = p.rKOhm * 1000, c = p.cUF * 1e-6, l = p.lMH * 1e-3;
    return {tau: r * c, w: 1 / Math.sqrt(l * c), z: r / 2 * Math.sqrt(c / l)};
  }
  function metricsFor(id, p) {
    if (id === 'circuit') {
      const {tau, w, z} = circuitModel(p), rc = 1 / (TAU * tau), rlc = p.mode === 'RLC';
      const a = 1 - 2 * z * z;
      const u = a < 0 ? 1 / (Math.hypot(a, 1) - a) : Math.hypot(a, 1) + a;
      return {cutoffHz: rlc ? w * Math.sqrt(u) / TAU : rc, tauS: tau, rcCutoffHz: rc,
        naturalHz: rlc ? w / TAU : null, resonantHz: rlc && a > 0 ? w * Math.sqrt(a) / TAU : null,
        zeta: rlc ? z : null};
    }
    if (id === 'control') {
      const {omegaN: w, zeta: z} = p;
      const peakS = z < 1 ? Math.PI / (w * Math.sqrt((1 - z) * (1 + z))) : null;
      return {overshootPct: peakS === null ? 0 : 100 * Math.exp(-z * w * peakS),
        settlingS: settlingTime(w, z), peakS, regime: z < 1 ? 'Underdamped' : z === 1 ? 'Critically Damped' : 'Overdamped'};
    }
    const mat = materials[p.material];
    // N and mm give stress in MPa, E in N/mm² and deflection in mm.
    const I = p.widthMM * p.thicknessMM ** 3 / 12;
    const stressMPa = p.forceN * p.lengthMM * (p.thicknessMM / 2) / I;
    return {tipMM: p.forceN * p.lengthMM ** 3 / (3 * mat.modulusGPa * 1000 * I), stressMPa,
      safetyFactor: stressMPa === 0 ? null : mat.strengthMPa / stressMPa,
      massG: p.lengthMM * p.widthMM * p.thicknessMM * mat.densityKgM3 * 1e-6};
  }
  const solve = (id, input) => metricsFor(id, parameters(id, input));
  function stepModel(id, p) {
    if (id === 'beam') throw new RangeError('The beam model is static.');
    const {w, z, tau} = id === 'circuit' ? circuitModel(p) : {w: p.omegaN, z: p.zeta};
    if (p.mode === 'RC') return {at: t => -p.vinV * Math.expm1(-t / tau), end: 6 * tau, halfPeriod: null};
    const gain = id === 'circuit' ? p.vinV : p.gain;
    return {at: t => gain * (1 - oscillatorError(w * t, z)), get end() { return 1.4 * settlingTime(w, z); },
      halfPeriod: z < 1 ? Math.PI / (w * Math.sqrt((1 - z) * (1 + z))) : null};
  }
  function responseAt(id, input, t) {
    if (!Number.isFinite(t) || t < 0) throw new RangeError('Time must be finite and nonnegative.');
    return stepModel(id, parameters(id, input)).at(t);
  }
  function bode(p) {
    const {tau, w, z} = circuitModel(p);
    return f => {
      const a = TAU * f, u = a / w;
      return -20 * Math.log10(p.mode === 'RC' ? Math.hypot(1, a * tau) : Math.hypot(1 - u * u, 2 * z * u));
    };
  }
  function magnitudeAt(input, hz) {
    if (!Number.isFinite(hz) || hz < 0) throw new RangeError('Frequency must be finite and nonnegative.');
    return bode(parameters('circuit', input))(hz);
  }
  function createSession(id) {
    let params = parameters(id, {}), metrics = Object.freeze(metricsFor(id, params)), baseline = null;
    function snapshot() {
      const delta = {};
      if (baseline) for (const [key, value] of Object.entries(metrics)) {
        const old = baseline.metrics[key];
        delta[key] = typeof old === 'number' && typeof value === 'number' ? value - old : null;
      }
      return {id, params, metrics, baseline, delta};
    }
    return {snapshot, set(patch) {
      const next = parameters(id, {...params, ...patch});
      metrics = Object.freeze(metricsFor(id, next));
      params = next;
      return snapshot();
    }, pin() {
      baseline = Object.freeze({params, metrics});
      return snapshot();
    }};
  }
  function escapeXML(value) {
    return String(value).replace(/[&<>"']/g, c => ({'&': '&amp;', '<': '&lt;', '>': '&gt;', '"': '&quot;', "'": '&apos;'})[c]);
  }
  function canonicalJSON(value) {
    if (Array.isArray(value)) return '[' + value.map(canonicalJSON).join(',') + ']';
    if (value && typeof value === 'object') {
      return '{' + Object.keys(value).sort().map(k => JSON.stringify(k) + ':' + canonicalJSON(value[k])).join(',') + '}';
    }
    if (value === null || ['string', 'boolean'].includes(typeof value) || Number.isFinite(value)) return JSON.stringify(value);
    throw new TypeError('Receipts require finite JSON values.');
  }
  const shaConstants = [
    0x428a2f98,0x71374491,0xb5c0fbcf,0xe9b5dba5,0x3956c25b,0x59f111f1,0x923f82a4,0xab1c5ed5,
    0xd807aa98,0x12835b01,0x243185be,0x550c7dc3,0x72be5d74,0x80deb1fe,0x9bdc06a7,0xc19bf174,
    0xe49b69c1,0xefbe4786,0x0fc19dc6,0x240ca1cc,0x2de92c6f,0x4a7484aa,0x5cb0a9dc,0x76f988da,
    0x983e5152,0xa831c66d,0xb00327c8,0xbf597fc7,0xc6e00bf3,0xd5a79147,0x06ca6351,0x14292967,
    0x27b70a85,0x2e1b2138,0x4d2c6dfc,0x53380d13,0x650a7354,0x766a0abb,0x81c2c92e,0x92722c85,
    0xa2bfe8a1,0xa81a664b,0xc24b8b70,0xc76c51a3,0xd192e819,0xd6990624,0xf40e3585,0x106aa070,
    0x19a4c116,0x1e376c08,0x2748774c,0x34b0bcb5,0x391c0cb3,0x4ed8aa4a,0x5b9cca4f,0x682e6ff3,
    0x748f82ee,0x78a5636f,0x84c87814,0x8cc70208,0x90befffa,0xa4506ceb,0xbef9a3f7,0xc67178f2
  ];
  function sha256Fallback(text) {
    const bytes = new TextEncoder().encode(text);
    const buffer = new Uint8Array(Math.ceil((bytes.length + 9) / 64) * 64);
    buffer.set(bytes);
    buffer[bytes.length] = 0x80;
    const view = new DataView(buffer.buffer);
    view.setUint32(buffer.length - 8, Math.floor(bytes.length / 0x20000000));
    view.setUint32(buffer.length - 4, bytes.length * 8);
    const hash = new Uint32Array([0x6a09e667,0xbb67ae85,0x3c6ef372,0xa54ff53a,0x510e527f,0x9b05688c,0x1f83d9ab,0x5be0cd19]);
    const words = new Uint32Array(64);
    const rot = (x, n) => (x >>> n) | (x << (32 - n));
    for (let offset = 0; offset < buffer.length; offset += 64) {
      for (let i = 0; i < 16; i++) words[i] = view.getUint32(offset + i * 4);
      for (let i = 16; i < 64; i++) {
        const x = words[i - 15], y = words[i - 2];
        words[i] = words[i - 16] + (rot(x, 7) ^ rot(x, 18) ^ (x >>> 3)) + words[i - 7] + (rot(y, 17) ^ rot(y, 19) ^ (y >>> 10));
      }
      let [a,b,c,d,e,f,g,h] = hash;
      for (let i = 0; i < 64; i++) {
        const t1 = h + (rot(e,6) ^ rot(e,11) ^ rot(e,25)) + ((e & f) ^ (~e & g)) + shaConstants[i] + words[i];
        const t2 = (rot(a,2) ^ rot(a,13) ^ rot(a,22)) + ((a & b) ^ (a & c) ^ (b & c));
        h = g; g = f; f = e; e = (d + t1) >>> 0;
        d = c; c = b; b = a; a = (t1 + t2) >>> 0;
      }
      [a,b,c,d,e,f,g,h].forEach((word,i) => { hash[i] += word; });
    }
    return Array.from(hash, x => x.toString(16).padStart(8, '0')).join('');
  }
  function record(id, p) {
    const params = parameters(id, p);
    const data = {params, metrics: metricsFor(id, params)};
    if (id === 'beam') data.materialProperties = {...materials[params.material]};
    return data;
  }
  async function receipt({id, params, baseline}) {
    const candidate = record(id, params);
    const units = Object.fromEntries([...Object.keys(candidate.params), ...Object.keys(candidate.metrics)].map(k => [k, quantities[k][1]]));
    const canonical = canonicalJSON({schema: 'athena.parameter-lab/v1', id, units, candidate,
      baseline: baseline ? record(id, baseline.params) : null});
    if (globalThis.crypto?.subtle?.digest) {
      try {
        const bytes = await globalThis.crypto.subtle.digest('SHA-256', new TextEncoder().encode(canonical));
        return {canonical, sha256: Array.from(new Uint8Array(bytes), x => x.toString(16).padStart(2, '0')).join('')};
      } catch { /* Some embedded WebViews expose crypto but reject digest operations. */ }
    }
    return {canonical, sha256: sha256Fallback(canonical)};
  }
  const fmt = (n, digits = 6) => n == null ? '—' : String(Number(n.toPrecision(digits)));
  const coord = n => Number(n.toFixed(2));
  const sequence = (n, fn) => Array.from({length: n + 1}, (_, i) => fn(i / n));
  const colors = {ink: '#263744', muted: '#506571', grid: '#d6e2e1', live: '#00746b', base: '#8154a3'};
  function label(x, y, value, opts = '') {
    return '<text x="' + coord(x) + '" y="' + coord(y) + '" ' + opts + '>' + escapeXML(value) + '</text>';
  }
  function line(x, y, endX, endY, opts) {
    return '<line x1="' + coord(x) + '" y1="' + coord(y) + '" x2="' + coord(endX) + '" y2="' + coord(endY) + '" ' + opts + '/>';
  }
  function trace(points, baseline, width = 2.1) {
    const coords = points.map(([x,y]) => coord(x) + ',' + coord(y)).join(' ');
    return '<polyline fill="none" stroke="' + (baseline ? colors.base : colors.live) +
      '" stroke-width="' + width + '" ' + (baseline ? 'stroke-dasharray="5 4" ' : '') + 'points="' + coords + '"/>';
  }
  function curvePlot(runs, bodePlot, offset) {
    const x0 = 54, x1 = 451, y0 = offset + 25, y1 = y0 + 86;
    let minX = 0, maxX, xValues, ticks, xLabel, title;
    if (bodePlot) {
      const frequencies = runs.flatMap(r => [r.metrics.cutoffHz, r.metrics.resonantHz].filter(f => f > 0));
      minX = Math.floor(Math.log10(Math.min(...frequencies))) - 1;
      maxX = Math.ceil(Math.log10(Math.max(...frequencies))) + 1;
      const special = frequencies.map(Math.log10);
      for (const r of runs) {
        if (r.metrics.resonantHz && r.metrics.zeta < 0.1) {
          // Resolve a narrow resonance on both flanks of the peak, in bandwidth units.
          const center = Math.log10(r.metrics.resonantHz);
          for (const width of sequence(64, u => Math.expm1(u * Math.log(33)) * r.metrics.zeta / Math.LN10)) {
            if (center - width > minX) special.push(center - width);
            if (center + width < maxX) special.push(center + width);
          }
        }
      }
      xValues = sequence(220, u => minX + (maxX - minX) * u).concat(special).sort((a,b) => a - b);
      ticks = [];
      const every = Math.ceil((maxX - minX) / 4);
      for (let i = minX; i <= maxX; i += every) ticks.push(i);
      xLabel = x => fmt(10 ** x, 3);
      title = 'Bode magnitude · dB';
    } else {
      maxX = Math.max(...runs.map(r => r.step.end));
      // Each trace contributes its own transient samples even on a much slower shared time axis.
      const times = runs.flatMap(r => {
        const end = r.step.end, half = r.step.halfPeriod;
        const count = half ? Math.max(150, Math.ceil(12 * end / half)) : 150;
        return sequence(count, u => u * end);
      });
      xValues = [...new Set(times)].sort((a,b) => a - b);
      ticks = sequence(4, u => u * maxX);
      xLabel = x => fmt(x, 3);
      title = runs[0].params.mode ? 'Step response · V' : 'Unit-step response · output';
    }
    const curves = runs.map(r => {
      const at = bodePlot ? bode(r.params) : r.step.at;
      return xValues.map(x => [x, at(bodePlot ? 10 ** x : x)]);
    });
    let lo = 0, hi = 0;
    for (const curve of curves) for (const [,y] of curve) { lo = Math.min(lo, y); hi = Math.max(hi, y); }
    if (!bodePlot && !runs[0].params.mode) hi = Math.max(hi, runs[0].params.gain * (1 + band));
    const pad = (hi - lo) * 0.07 || 1;
    hi += pad;
    lo -= pad;
    const X = x => x0 + (x - minX) / (maxX - minX) * (x1 - x0);
    const Y = y => y1 - (y - lo) / (hi - lo) * (y1 - y0);
    let out = label(x0, y0 - 8, title, 'font-weight="600"') +
      label(x1, y0 - 8, bodePlot ? 'Frequency (Hz, log)' : 'Time (s)', 'text-anchor="end" fill="' + colors.muted + '"');
    if (!bodePlot && !runs[0].params.mode) {
      const gain = runs[0].params.gain;
      out += '<rect x="' + x0 + '" y="' + coord(Y(gain * (1 + band))) + '" width="' + (x1 - x0) +
        '" height="' + coord(Y(gain * (1 - band)) - Y(gain * (1 + band))) + '" fill="#c7e8df"/>';
    }
    const grid = 'stroke="' + colors.grid + '" stroke-width="0.8"';
    for (const x of ticks) out += line(X(x), y0, X(x), y1, grid) + label(X(x), y1 + 15, xLabel(x), 'text-anchor="middle"');
    for (const y of [lo + pad, (hi + lo) / 2, hi - pad]) {
      out += line(x0, Y(y), x1, Y(y), grid) + label(x0 - 6, Y(y) + 4, fmt(y, 3), 'text-anchor="end"');
    }
    for (const [i, curve] of curves.entries()) out += trace(curve.map(([x,y]) => [X(x), Y(y)]), i > 0);
    if (bodePlot) {
      const x = X(Math.log10(runs[0].metrics.cutoffHz)), y = Y(-10 * Math.log10(2));
      out += line(x, y0, x, y1, 'stroke="' + colors.muted + '" stroke-dasharray="2 4"') +
        '<circle cx="' + coord(x) + '" cy="' + coord(y) + '" r="3.5" fill="' + colors.live + '" stroke="white"/>' +
        label(x + (x > 360 ? -6 : 6), Math.min(y1 - 3, y + 16), '−3.01 dB', 'text-anchor="' + (x > 360 ? 'end' : 'start') + '"');
    }
    return out;
  }
  function beamPlot(runs, degrees) {
    if (!Number.isFinite(degrees)) throw new RangeError('View angle must be finite.');
    const radians = (degrees % 360) * Math.PI / 180;
    const cs = Math.cos(radians), sn = Math.sin(radians);
    const maxL = Math.max(...runs.map(r => r.params.lengthMM));
    const maxD = Math.max(...runs.map(r => r.metrics.tipMM));
    const exaggeration = maxD > 0 ? Math.max(1, Math.min(100, 0.16 * maxL / maxD)) : 1;
    function project(x, y, z) {
      return [x * cs - y * sn, (x * sn + y * cs) / Math.sqrt(3) + z * Math.sqrt(2 / 3)];
    }
    const wires = [];
    for (const [index, {params: p, metrics: m}] of runs.entries()) {
      function corner(u, side, face) {
        const d = m.tipMM * u ** 2 * (3 - u) / 2;
        return project(u * p.lengthMM, side * p.widthMM / 2, face * p.thicknessMM / 2 + d * exaggeration);
      }
      for (const side of [-1, 1]) for (const face of [-1, 1]) {
        wires.push({index, points: sequence(40, u => corner(u, side, face))});
      }
      for (const u of [0, 0.25, 0.5, 0.75, 1]) {
        wires.push({index, points: [[-1,-1],[1,-1],[1,1],[-1,1],[-1,-1]].map(([s,f]) => corner(u,s,f))});
      }
    }
    const axis = [project(0,0,0), project(maxL,0,0)];
    const pts = wires.flatMap(w => w.points).concat(axis);
    const xs = pts.map(p => p[0]), ys = pts.map(p => p[1]);
    const cx = (Math.max(...xs) + Math.min(...xs)) / 2, cy = (Math.max(...ys) + Math.min(...ys)) / 2;
    const scale = Math.min(400 / (Math.max(...xs) - Math.min(...xs) || 1), 138 / (Math.max(...ys) - Math.min(...ys) || 1));
    const fit = ([x, y]) => [240 + (x - cx) * scale, 132 + (y - cy) * scale];
    const [root, tip] = axis.map(fit);
    let out = line(...root, ...tip, 'stroke="' + colors.muted + '" stroke-dasharray="2 3"');
    for (const wire of wires) out += trace(wire.points.map(fit), wire.index > 0, 1.4);
    const clampLabelY = root[1] < 132 ? 53 : 212;
    out += line(...root, root[0], clampLabelY + (root[1] < 132 ? 3 : -12), 'stroke="' + colors.muted + '"') +
      '<circle cx="' + coord(root[0]) + '" cy="' + coord(root[1]) + '" r="3.3" fill="' + colors.ink + '"/>' +
      label(root[0], clampLabelY, 'Fixed', 'text-anchor="middle"') +
      label(23, 228, 'Deflection ×' + fmt(exaggeration, 3)) + label(457, 228, 'Azimuth ' + fmt(degrees, 4) + '°', 'text-anchor="end"');
    return out;
  }
  function svg({id, params, baseline}, angleDegrees = -45) {
    const runs = [record(id, params)];
    if (baseline) runs.push(record(id, baseline.params));
    const h = id === 'beam' ? 245 : id === 'control' ? 177 : 313;
    let out = '<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 480 ' + h + '" width="480" height="' + h +
      '" role="img" aria-label="' + escapeXML(presets[id].name) + '"><title>' + escapeXML(presets[id].name) + '</title>' +
      '<rect width="480" height="' + h + '" rx="8" fill="#f6faf9"/><g font-family="system-ui, sans-serif" font-size="12" fill="' + colors.ink + '">';
    out += trace([[22,21],[42,21]], false) + label(48, 25, baseline ? 'Candidate (v2)' : 'Current');
    if (baseline) out += trace([[167,21],[187,21]], true) + label(193, 25, 'Baseline (v1)');
    if (id === 'beam') out += beamPlot(runs, angleDegrees);
    else {
      runs.forEach(r => { r.step = stepModel(id, r.params); });
      if (id === 'circuit') out += curvePlot(runs, true, 37);
      out += curvePlot(runs, false, id === 'circuit' ? 173 : 37);
    }
    return out + '</g></svg>';
  }
  function modelNote(id, p) {
    if (id === 'circuit') return p.mode === 'RC' ? 'Ideal RC low-pass, measured across C. The half-power point is −3.0103 dB relative to DC.'
      : 'Series RLC, output across C. The LC natural frequency and damped Bode peak are distinct. The cutoff is half power relative to DC.';
    if (id === 'control') return 'Positive-gain unit step, zero initial conditions. Shading marks ±2% of the current final value. Settling time is the last band crossing.';
    const m = materials[p.material];
    return 'Uniform rectangular Euler–Bernoulli beam with a rigid clamp and a static tip load. Assumes small elastic deflection. E = ' +
      m.modulusGPa + ' GPa, density = ' + m.densityKgM3 + ' kg/m³. Safety factor uses ' + m.strengthMPa + ' MPa / root stress. ' + m.basis + '.';
  }
  function texText(s) {
    const escapes = {'\\':'\\textbackslash{}','{':'\\{','}':'\\}','&':'\\&','%':'\\%','$':'\\$','#':'\\#','_':'\\_','~':'\\textasciitilde{}','^':'\\textasciicircum{}'};
    return String(s).replace(/[\\{}&%$#_~^]/g, c => escapes[c]);
  }
  function texValue(key, value, exact) {
    if (value == null) return '--';
    if (typeof value !== 'number') return texText(key === 'material' ? materials[value].name : value);
    const [mantissa, exponent] = (exact ? String(value) : fmt(value, 7)).split('e');
    return '$' + mantissa + (exponent ? '\\times 10^{' + Number(exponent) + '}' : '') + '$';
  }
  function latex({id, params, baseline}) {
    const current = record(id, params), first = baseline && record(id, baseline.params);
    const keys = Object.keys(current.params).filter(k => k !== 'lMH' || current.params.mode === 'RLC' || first?.params.mode === 'RLC');
    keys.push(...Object.keys(current.metrics).filter(k => current.metrics[k] != null || first?.metrics[k] != null || id !== 'circuit'));
    if (id === 'beam') keys.push('modulusGPa', 'densityKgM3', 'strengthMPa');
    const value = (r, k) => k === 'lMH' && r.params.mode === 'RC' ? null : (r.params[k] ?? r.metrics[k] ?? r.materialProperties?.[k]);
    const name = presets[id].name, file = 'athena-' + id;
    const titles = {tauS: '$RC$', rcCutoffHz: '$1/(2\\pi RC)$', naturalHz: 'LC frequency $f_0$'};
    const rows = keys.map(k => {
      const [desc,,unit] = quantities[k], heading = titles[k] || texText(desc);
      const exact = Object.hasOwn(current.params, k);
      return [heading + (unit ? ' ($' + unit + '$)' : ''), ...(first ? [texValue(k, value(first,k), exact)] : []), texValue(k, value(current,k), exact)].join(' & ') + ' \\\\';
    });
    let assumptions = '';
    if (id === 'beam') {
      const sources = new Set([first?.materialProperties?.basis, current.materialProperties.basis].filter(Boolean));
      assumptions = ' The model assumes linear elastic tip loading and uses ' + [...sources].map(texText).join(' and ') + '.';
    }
    return ['% Load \\usepackage{svg} in the preamble. Place the downloaded SVG beside the manuscript.',
      '% The svg package uses Inkscape and shell escape for conversion. For a submission server,',
      '% convert the SVG to PDF locally and use \\includegraphics with the graphicx package.',
      '\\begin{table' + (first ? '*' : '') + '}[tb]', '\\centering', '\\small', '\\caption{' + texText(name) + ' parameters and analytical results.' + assumptions + '}',
      '\\label{tab:' + file + '}', '\\begin{tabular}{l' + (first ? 'rr' : 'r') + '}', '\\hline',
      'Quantity & ' + (first ? 'Baseline (v1) & Candidate (v2)' : 'Value') + ' \\\\', '\\hline', ...rows, '\\hline', '\\end{tabular}', '\\end{table' + (first ? '*' : '') + '}', '',
      '\\begin{figure}[tb]', '\\centering', '\\includesvg[inkscapelatex=false,width=\\linewidth]{' + file + '}',
      '\\caption{' + texText(name) + (first ? ' with baseline and candidate overlaid.' : '.') + '}', '\\label{fig:' + file + '}', '\\end{figure}'].join('\n');
  }
  const node = (tag, cls, text) => {
    const el = document.createElement(tag);
    if (cls) el.className = cls;
    if (text != null) el.textContent = text;
    return el;
  };
  function button(text, action, cls) {
    const el = node('button', cls, text);
    el.type = 'button';
    el.addEventListener('click', action);
    return el;
  }
  function createWorkbench(onExit) {
    const lab = node('section', 'apl-lab');
    lab.setAttribute('aria-label', 'Parameter Lab');
    const head = node('header', 'apl-head'), title = node('h2', '', 'Parameter Lab');
    const exit = button('Back to Canvas', onExit, 'apl-back');
    head.append(title, exit);
    const tabs = node('div', 'apl-tabs');
    tabs.setAttribute('role', 'group');
    tabs.setAttribute('aria-label', 'Engineering preset');
    const card = node('section', 'apl-card'), plotName = node('h3'), plot = node('div', 'apl-plot');
    const rotation = node('label', 'apl-rotation', 'Rotate beam'), angleInput = node('input');
    angleInput.type = 'range'; angleInput.min = -180; angleInput.max = 180; angleInput.step = 1;
    rotation.append(angleInput);
    card.append(plotName, plot, rotation);
    const fields = node('div', 'apl-fields'), inputGroup = node('section', 'apl-inputs');
    inputGroup.append(node('h3', '', 'Parameters'), fields);
    const resultHead = node('div', 'apl-result-head'), metrics = node('div', 'apl-metrics');
    const note = node('details', 'apl-note'), noteBody = node('p');
    note.append(node('summary', '', 'Model assumptions'), noteBody);
    const feedback = node('p', 'apl-feedback');
    feedback.setAttribute('role', 'status');
    const footer = node('div', 'apl-actions');
    const results = node('section', 'apl-results');
    results.append(resultHead, metrics);
    lab.append(head, tabs, card, inputGroup, results, note, footer, feedback);
    const sessions = new Map(), controls = new Map();
    let id, session, angle = -45, drag, revision = 0;
    const pin = button('Pin Baseline (v1)', () => { session.pin(); draw(); feedback.textContent = 'Baseline pinned.'; }, 'apl-pin');
    resultHead.append(node('h3', '', 'Results'), pin);
    const tabButtons = new Map();
    for (const [key, preset] of Object.entries(presets)) {
      const b = button(preset.tab, () => show(key));
      tabButtons.set(key, b); tabs.append(b);
    }
    function show(next) {
      if (!sessions.has(next)) sessions.set(next, createSession(next));
      id = next; activePreset = next; session = sessions.get(id);
      for (const [key, b] of tabButtons) b.setAttribute('aria-pressed', String(key === id));
      controls.clear(); fields.replaceChildren();
      const p = session.snapshot().params;
      if (id === 'circuit' || id === 'beam') {
        const key = id === 'circuit' ? 'mode' : 'material';
        const label = node('label', 'apl-choice', quantities[key][0]), select = node('select');
        const options = key === 'mode' ? [['RC','RC low-pass'], ['RLC','Series RLC low-pass']]
          : Object.entries(materials).map(([k,v]) => [k, v.name]);
        for (const [value, name] of options) {
          const option = node('option', '', name); option.value = value; select.append(option);
        }
        select.value = p[key];
        select.addEventListener('change', () => { session.set({[key]: select.value}); draw(); });
        label.append(select); fields.append(label);
      }
      for (const [key, value] of Object.entries(p)) {
        if (typeof value !== 'number') continue;
        const [name, unit,, min, max, step] = quantities[key];
        const row = node('div', 'apl-field'), exact = node('input', 'apl-number'), slider = node('input', 'apl-slider');
        exact.type = 'number'; exact.required = true; exact.step = 'any'; slider.type = 'range'; slider.step = step;
        exact.id = 'apl-input-' + key;
        const fieldLabel = node('label', '', name); fieldLabel.htmlFor = exact.id;
        const suffix = node('span', 'apl-unit', unit);
        fieldLabel.append(suffix);
        const inputName = name + (unit ? ' (' + unit + ')' : '');
        exact.setAttribute('aria-label', inputName); slider.setAttribute('aria-label', inputName + ' slider');
        for (const input of [exact, slider]) { input.min = min; input.max = max; input.value = value; }
        row.append(fieldLabel, slider, exact); fields.append(row);
        controls.set(key, {exact, slider});
        exact.addEventListener('input', () => {
          if (exact.validity.valid) {
            const val = exact.valueAsNumber;
            session.set({[key]: val}); slider.value = val;
          }
          draw();
        });
        slider.addEventListener('input', () => {
          const val = slider.valueAsNumber;
          session.set({[key]: val}); exact.value = val; draw();
        });
      }
      plotName.textContent = presets[id].name;
      rotation.hidden = id !== 'beam';
      plot.classList.toggle('apl-cad', id === 'beam');
      draw();
    }
    function draw() {
      revision++;
      const s = session.snapshot();
      const inductance = controls.get('lMH');
      if (inductance) {
        const disabled = s.params.mode === 'RC';
        inductance.exact.disabled = inductance.slider.disabled = disabled;
        inductance.exact.closest('.apl-field').classList.toggle('apl-off', disabled);
        if (disabled) inductance.exact.value = s.params.lMH;
      }
      let invalid;
      for (const [key, {exact}] of controls) {
        const bad = !exact.disabled && !exact.validity.valid;
        exact.setAttribute('aria-invalid', String(bad));
        if (bad && !invalid) invalid = key;
      }
      for (const b of [pin, ...footer.children]) b.disabled = !!invalid;
      feedback.textContent = invalid ? quantities[invalid][0] + ' must be between ' + quantities[invalid][3] + ' and ' + quantities[invalid][4] +
        '. Plot shows the last valid value.' : '';
      angleInput.value = angle;
      plot.innerHTML = svg(s, angle);
      noteBody.textContent = modelNote(id, s.params);
      const table = node('table'), header = table.createTHead().insertRow();
      table.setAttribute('aria-label', 'Analytical results');
      for (const name of s.baseline ? ['Quantity','v1','v2','Δ (v2 − v1)'] : ['Quantity','Current']) {
        const th = node('th', '', name); th.scope = 'col'; header.append(th);
      }
      const body = table.createTBody();
      const changed = s.baseline ? Object.keys(s.params).filter(k => s.params[k] !== s.baseline.params[k]) : [];
      for (const key of [...Object.keys(s.metrics), ...changed]) {
        const isInput = Object.hasOwn(s.params, key);
        const value = isInput ? s.params[key] : s.metrics[key];
        const old = isInput ? s.baseline.params[key] : s.baseline?.metrics[key];
        if (id === 'circuit' && value == null && old == null) continue;
        const row = body.insertRow(), [desc, unit] = quantities[key];
        const name = key === 'tauS' && s.params.mode === 'RC' && s.baseline?.params.mode !== 'RLC' ? 'Time constant τ' : desc;
        const heading = node('th', '', name + (unit ? ' (' + unit + ')' : '')); heading.scope = 'row'; row.append(heading);
        const data = (v, delta = false) => {
          const cell = row.insertCell();
          cell.textContent = typeof v === 'number' ? (delta && v > 0 ? '+' : '') + (isInput && !delta ? String(v) : fmt(v))
            : key === 'material' && v ? materials[v].name : v ?? (key === 'safetyFactor' && !delta ? 'Unloaded' : '—');
          if (key === 'regime' && v) cell.replaceChildren(node('span', 'apl-regime', v));
        };
        if (s.baseline) data(old);
        data(value);
        if (s.baseline) data(isInput && typeof value === 'number' ? value - old : s.delta[key], true);
      }
      metrics.replaceChildren(table);
      pin.textContent = s.baseline ? 'Re-pin baseline' : 'Pin Baseline (v1)';
    }
    function rotate(next) {
      angle = Math.round(((next + 180) % 360 + 360) % 360 - 180);
      angleInput.value = angle;
      plot.innerHTML = svg(session.snapshot(), angle);
    }
    angleInput.addEventListener('input', () => rotate(angleInput.valueAsNumber));
    plot.addEventListener('pointerdown', e => {
      if (id !== 'beam' || e.button !== 0 || !e.isPrimary) return;
      drag = {id: e.pointerId, x: e.clientX, angle}; plot.setPointerCapture(e.pointerId);
    });
    plot.addEventListener('pointermove', e => { if (drag?.id === e.pointerId) rotate(drag.angle + 0.6 * (e.clientX - drag.x)); });
    plot.addEventListener('lostpointercapture', () => { drag = null; });
    function download() {
      const bytes = new Blob([svg(session.snapshot(), angle)], {type: 'image/svg+xml;charset=utf-8'});
      const url = URL.createObjectURL(bytes), link = node('a');
      link.download = 'athena-' + id + '.svg'; link.href = url; link.hidden = true;
      document.body.append(link);
      try { link.click(); feedback.textContent = 'SVG download requested.'; }
      finally { link.remove(); setTimeout(() => URL.revokeObjectURL(url), 1000); }
    }
    const proofText = async s => {
      const {canonical, sha256} = await receipt(s);
      return JSON.stringify({canonical, sha256}, null, 2);
    };
    async function copy(kind) {
      const s = session.snapshot(), version = revision, isTex = kind === 'LaTeX';
      try {
        // Safari requires the clipboard call within the click, before the digest resolves.
        if (!isTex && navigator.clipboard?.write && typeof ClipboardItem !== 'undefined' && globalThis.Blob) {
          const blob = proofText(s).then(text => new Blob([text], {type: 'text/plain'}));
          await navigator.clipboard.write([new ClipboardItem({'text/plain': blob})]);
        } else {
          const text = isTex ? latex(s) : await proofText(s);
          await navigator.clipboard.writeText(text);
        }
        if (version === revision) feedback.textContent = kind + ' copied.';
      } catch {
        if (version === revision) feedback.textContent = 'Clipboard unavailable. Allow clipboard access and try again.';
      }
    }
    footer.append(button('Copy LaTeX (IEEE/Nature)', () => copy('LaTeX')),
      button('Copy SHA-256 Receipt', () => copy('SHA-256 receipt')), button('Download SVG', download));
    return {lab, show, focus: () => tabButtons.get(id).focus({preventScroll: true})};
  }

  let homeRoot, homeObserver, scopeObserver, scope, canvasObserver, panel, artifact, view, launch, activePreset = 'circuit';
  function closeLab() {
    if (!view) return;
    view.lab.hidden = true;
    artifact.hidden = false;
    launch.hidden = false;
  }
  function bindCanvas() {
    const stage = document.querySelector('#sv-canvas'), next = stage?.querySelector('#sv-artifact');
    if (!next || next === artifact) return;
    canvasObserver?.disconnect();
    panel = stage; artifact = next;
    launch = button('Parameter Lab', () => open(activePreset), 'apl-chip apl-launch');
    view = createWorkbench(() => { closeLab(); launch.focus(); });
    stage.prepend(launch, view.lab); view.lab.hidden = true;
    canvasObserver = new MutationObserver(closeLab);
    canvasObserver.observe(artifact, {childList: true});
  }
  function open(id = activePreset) {
    defaults(id);
    if (typeof document === 'undefined') throw new Error('Opening the lab requires a browser Canvas.');
    install();
    window.AthenaSideView?.open('canvas');
    bindCanvas();
    if (!view || !panel.isConnected) throw new Error('The Athena Side View Canvas is unavailable.');
    canvasObserver.takeRecords();
    activePreset = id;
    view.show(id);
    artifact.hidden = launch.hidden = true;
    view.lab.hidden = false; view.focus();
    return view.lab;
  }
  function install() {
    const root = document.querySelector('#athena-codex');
    if (!root) return;
    const nextScope = JSON.stringify([root.dataset.projectId, root.dataset.sessionId]);
    if (root !== homeRoot || nextScope !== scope) {
      if (view) {
        closeLab(); view.lab.remove(); launch.remove();
        canvasObserver.disconnect(); artifact = null; view = null;
      }
      activePreset = 'circuit'; scope = nextScope;
    }
    if (root !== homeRoot) {
      homeRoot = root; homeObserver?.disconnect(); scopeObserver?.disconnect();
      const hosts = '.ac-chat-suggestions,.ac-composer-dock,.auc-nav,#sv-canvas';
      homeObserver = new MutationObserver(changes => {
        if (changes.some(change => !view?.lab.contains(change.target) && [...change.addedNodes].some(n =>
          n.nodeType === 1 && (n.matches(hosts) || n.querySelector(hosts))))) install();
      });
      homeObserver.observe(root, {childList: true, subtree: true});
      scopeObserver = new MutationObserver(install);
      scopeObserver.observe(root, {attributes: true, attributeFilter: ['data-project-id','data-session-id']});
    }
    const host = root.querySelector('.ac-chat-suggestions') || root.querySelector('.ac-composer-dock') || root.querySelector('.auc-nav');
    if (host) {
      const chip = root.querySelector('.apl-home') || button('Parameter Lab', () => open(activePreset), 'apl-chip apl-home');
      chip.disabled = typeof window.AthenaSideView?.open !== 'function';
      if (chip.parentNode !== host) host.append(chip);
    }
    bindCanvas();
  }
  const api = Object.freeze({open, defaults, solve, responseAt, magnitudeAt, createSession, canonicalJSON, sha256Fallback, receipt, latex, svg, escapeXML});
  if (typeof module !== 'undefined' && module.exports) module.exports = api;
  if (typeof window !== 'undefined' && typeof document !== 'undefined') {
    window.AthenaParameterLab = api;
    if (document.readyState === 'loading') document.addEventListener('DOMContentLoaded', install, {once: true});
    else install();
    window.addEventListener('athena:ready', install);
  } else globalThis.AthenaParameterLab = api;
})();
