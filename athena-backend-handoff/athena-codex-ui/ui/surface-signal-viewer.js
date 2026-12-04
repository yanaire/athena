/* Interleaved little-endian Float32 frames. Keep extrema at their original sample indices. */
(() => {
  'use strict';
  const C = window.AthenaSurfaceContract;
  const maxBins = 512;

  async function envelope(ref, read, start, end, selected) {
    const channels = ref.signal.channels;
    const stride = channels.length * 4;
    if (!Number.isSafeInteger(start) || !Number.isSafeInteger(end) || start < 0 || end <= start
        || end > ref.bytes / stride) throw new RangeError('Invalid sample interval.');
    const bins = Math.min(end - start, maxBins);
    const series = selected.map(name => {
      const channel = channels.indexOf(name);
      if (channel < 0) throw new Error('Unknown signal channel.');
      return { name, channel, buckets: new Array(bins) };
    });
    const chunkFrames = Math.floor(C.rangeBytes / stride);
    for (let frame = start; frame < end; frame += chunkFrames) {
      const count = Math.min(chunkFrames, end - frame);
      const bytes = await read(frame * stride, count * stride);
      const data = new DataView(bytes.buffer, bytes.byteOffset, bytes.byteLength);
      for (let i = 0; i < count; i++) {
        const t = frame + i;
        const b = Math.floor((t - start) / (end - start) * bins);
        for (const { channel, buckets } of series) {
          const v = data.getFloat32(i * stride + channel * 4, true);
          if (!Number.isFinite(v)) continue;
          const ext = buckets[b];
          if (!ext) buckets[b] = { min: v, max: v, minAt: t, maxAt: t };
          else if (v < ext.min) { ext.min = v; ext.minAt = t; }
          else if (v > ext.max) { ext.max = v; ext.maxAt = t; }
        }
      }
    }
    return series;
  }

  function mount(host, options) {
    const { artifactRef: ref, store } = options;
    const source = C.openScientificSource(ref, options);
    const { channels, samplingHz, modality } = ref.signal;
    const frames = ref.bytes / (4 * channels.length);
    const invoke = options.invoke || window.__TAURI__?.core.invoke;
    let usePyramid = typeof invoke === 'function' && options.usePyramid !== false
      && (ref.signal.pyramid === true || options.usePyramid === true);
    const key = ref.dataVersionKey;
    function firstFrame(time) {
      let lo = 0, hi = frames;
      while (lo < hi) {
        const mid = Math.floor((lo + hi) / 2);
        if (mid / samplingHz < time) lo = mid + 1; else hi = mid;
      }
      return lo;
    }
    const [initialStart, initialEnd] = options.initialRange?.map(firstFrame) ||
      [0, Math.min(frames, Math.max(1, Math.round(10 * samplingHz)))];
    let start = initialStart, end = initialEnd, revision = 0, closed = false;
    host.innerHTML = '<h3></h3><fieldset><legend>Channels</legend></fieldset><div class="asw-toolbar"></div>' +
      '<output></output><div class="signal-traces"></div><label>Interval start (s) <input type="number" step="any" min="0"></label>' +
      '<label>Interval end (s) <input type="number" step="any" min="0"></label><button type="button" class="rerun">Use interval in chat</button><p role="status"></p>';
    const q = s => host.querySelector(s);
    const status = q('p'), plot = q('.signal-traces'), rerun = q('.rerun');
    const [from, to] = host.querySelectorAll('input');
    q('h3').textContent = modality + ' · ' + samplingHz + ' Hz' + (ref.signal.unit ? ' · ' + ref.signal.unit : '');
    if (options.initialRange) {
      q('fieldset').hidden = true;
      from.parentElement.hidden = to.parentElement.hidden = rerun.hidden = true;
    }
    const selection = () => store.getSelection(key) || {};
    const selected = () => selection().selectedChannels?.length ? selection().selectedChannels : channels;
    function set(patch) { store.setSelection(key, { ...selection(), ...patch }); }
    for (const name of channels) {
      const label = document.createElement('label');
      const box = document.createElement('input');
      box.type = 'checkbox'; box.value = name;
      box.onchange = () => {
        const next = channels.filter(c => c === name ? box.checked : selected().includes(c));
        if (!next.length) { box.checked = true; return; }
        set({ selectedChannels: next });
      };
      label.append(box, name); q('fieldset').append(label);
    }
    function draw(series) {
      const ns = 'http://www.w3.org/2000/svg';
      plot.replaceChildren();
      for (const { name, buckets } of series) {
        const extrema = buckets.filter(Boolean);
        const low = Math.min(...extrema.map(b => b.min)), high = Math.max(...extrema.map(b => b.max));
        const label = document.createElement('div');
        label.textContent = name + (extrema.length ? ' · ' + low.toPrecision(4) + ' to ' + high.toPrecision(4) : ' · No finite samples');
        const svg = document.createElementNS(ns, 'svg');
        svg.setAttribute('viewBox', '0 0 1024 64'); svg.setAttribute('width', '100%'); svg.setAttribute('height', '64');
        svg.setAttribute('preserveAspectRatio', 'none'); svg.setAttribute('aria-label', name);
        const path = document.createElementNS(ns, 'path');
        let d = '', move = true;
        for (const b of buckets) {
          if (!b) { move = true; continue; }
          const points = [[b.minAt, b.min], [b.maxAt, b.max]].sort((a, v) => a[0] - v[0]);
          for (const [frame, value] of points) {
            const x = 1024 * (frame - start) / Math.max(1, end - start - 1);
            const y = high === low ? 32 : 62 - 60 * (value - low) / (high - low);
            d += (move ? 'M' : 'L') + x.toFixed(2) + ' ' + y.toFixed(2);
            move = false;
          }
        }
        path.setAttribute('d', d); path.setAttribute('fill', 'none'); path.setAttribute('stroke', 'currentColor');
        svg.append(path); plot.append(label, svg);
      }
    }
    async function refresh() {
      const request = ++revision;
      const active = selected();
      for (const box of host.querySelectorAll('fieldset input')) box.checked = active.includes(box.value);
      q('output').textContent = 'View ' + start / samplingHz + '–' + end / samplingHz + ' s';
      status.textContent = 'Reading signal…';
      try {
        if (usePyramid) {
          C.scientificView(ref, options.view, options.getProjectId());
          let result;
          try {
            result = await invoke('native_blob_signal_viewport', {
              projectId: ref.projectId, sha256: ref.sha256, channels, startFrame: start,
              endFrame: end, maxBins, dtype: 'f32'
            });
          } catch (err) {
            // Older hosts only expose range reads. Surface integrity and project errors.
            if (!/unknown command|unsupported command|command .*not found/i.test(err?.message || String(err))) throw err;
            usePyramid = false;
          }
          if (closed || revision !== request) return;
          C.scientificView(ref, options.view, options.getProjectId());
          if (usePyramid) {
            if (result?.source !== 'pyramid' || result.start_frame !== start || result.end_frame !== end
                || !Number.isInteger(result.bins) || result.bins < 1 || result.bins > maxBins
                || result.channels?.length !== channels.length) throw new Error('Invalid pyramid viewport.');
            const series = result.channels.map(({ name, buckets }, i) => {
              if (name !== channels[i] || buckets.length !== result.bins) throw new Error('Invalid pyramid channel.');
              return { name, buckets: buckets.map(b => b && ({
                min: b.min, max: b.max, minAt: b.min_at, maxAt: b.max_at
              })) };
            });
            draw(series.filter(s => active.includes(s.name)));
            status.textContent = 'Pyramid';
            return;
          }
        }
        const series = await envelope(ref, async (offset, length) => {
          if (closed || revision !== request) throw new Error('View changed.');
          return source(offset, length);
        }, start, end, active);
        if (!closed && revision === request) { draw(series); status.textContent = ''; }
      } catch (err) {
        if (!closed && revision === request) { plot.replaceChildren(); status.textContent = err?.message || String(err); }
      }
    }
    function navigate(scale, direction) {
      const width = Math.min(frames, Math.max(1, Math.round((end - start) * scale)));
      start = Math.max(0, Math.min(frames - width, Math.round((start + end - width) / 2 + direction * width / 2)));
      end = start + width;
      return refresh();
    }
    for (const [title, scale, direction] of [['Pan left',1,-1], ['Zoom in',0.5,0], ['Zoom out',2,0], ['Pan right',1,1]]) {
      const btn = document.createElement('button');
      btn.type = 'button'; btn.textContent = title;
      btn.onclick = () => navigate(scale, direction); q('.asw-toolbar').append(btn);
    }
    function syncInterval() {
      const interval = selection().timeRange || [start / samplingHz, end / samplingHz];
      from.value = String(interval[0]); to.value = String(interval[1]);
      rerun.disabled = !options.onRerun;
    }
    function editInterval() {
      const a = Number(from.value), b = Number(to.value);
      rerun.disabled = !from.value || !to.value || !(a >= 0 && b > a && b <= frames / samplingHz) || !options.onRerun;
      if (!rerun.disabled) set({ timeRange: [a, b] });
    }
    from.oninput = to.oninput = editInterval;
    rerun.onclick = () => {
      C.scientificView(ref, options.view, options.getProjectId());
      if (!rerun.disabled) options.onRerun(ref, { ...selection(), selectedChannels: [...selected()], timeRange: [Number(from.value), Number(to.value)] });
    };
    let shownChannels = selected().join('\0');
    const off = store.subscribe(change => {
      if (change.dataVersionKey !== key) return;
      syncInterval();
      const next = selected().join('\0');
      if (next !== shownChannels) { shownChannels = next; void refresh(); }
    });
    syncInterval();
    return { ready: refresh(), navigate, destroy() { closed = true; off(); host.replaceChildren(); } };
  }
  window.AthenaSignalViewer = Object.freeze({ envelope, maxBins, mount });
})();
