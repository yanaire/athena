(() => {
  'use strict';
  const C = window.AthenaSurfaceContract;
  const planes = { axial: [0, 1, 2], coronal: [0, 2, 1], sagittal: [1, 2, 0] };
  const ns = 'http://www.w3.org/2000/svg';

  // Sample a bounded preview while preserving the plane's aspect ratio. Each
  // grayscale level uses a single SVG path, even for multi-megapixel slices.
  function draw(svg, { width, height, min, max, values }) {
    const scale = Math.min(1, 192 / Math.max(width, height));
    const cols = Math.max(1, Math.round(width * scale)), rows = Math.max(1, Math.round(height * scale));
    svg.setAttribute('viewBox', '0 0 ' + cols + ' ' + rows);
    const paths = new Map();
    for (let y = 0; y < rows; y++) {
      const row = Math.floor((y + 0.5) * height / rows) * width;
      for (let x = 0; x < cols; x++) {
        const value = values[row + Math.floor((x + 0.5) * width / cols)];
        if (!Number.isFinite(value)) continue;
        const shade = min === max ? 128 : Math.round(255 * (value - min) / (max - min));
        paths.set(shade, (paths.get(shade) || '') + 'M' + x + ' ' + y + 'h1v1h-1z');
      }
    }
    for (const [shade, d] of paths) {
      const path = document.createElementNS(ns, 'path');
      path.setAttribute('fill', 'rgb(' + [shade, shade, shade].join(',') + ')');
      path.setAttribute('d', d);
      svg.append(path);
    }
  }

  function mount(host, options) {
    const ref = options.artifactRef;
    const check = () => C.scientificView(ref, options.view, options.getProjectId());
    check();
    const invoke = options.invoke || window.__TAURI__?.core.invoke;
    const axis = document.createElement('select');
    for (const name of Object.keys(planes)) {
      const option = document.createElement('option');
      option.value = name;
      option.textContent = name[0].toUpperCase() + name.slice(1);
      axis.append(option);
    }
    axis.options[0].selected = true;
    const slider = document.createElement('input');
    slider.type = 'range'; slider.min = '0'; slider.max = '0'; slider.value = '0';
    const axisLabel = document.createElement('label'), indexLabel = document.createElement('label');
    axisLabel.append('Axis ', axis); indexLabel.append('Slice index ', slider);
    const output = document.createElement('output'), status = document.createElement('p');
    status.setAttribute('role', 'status');
    const svg = document.createElementNS(ns, 'svg');
    svg.setAttribute('width', '100%'); svg.setAttribute('height', '256');
    svg.setAttribute('role', 'img'); svg.setAttribute('shape-rendering', 'crispEdges');
    const bot = document.createElement('button');
    bot.type = 'button'; bot.textContent = 'Ask Research Bot about slice';
    host.replaceChildren(axisLabel, indexLabel, output, svg, bot, status);

    let revision = 0, closed = false, selection;
    function clear() {
      selection = null;
      output.textContent = '';
      svg.replaceChildren();
      bot.disabled = true;
    }
    async function refresh() {
      const request = ++revision;
      const name = axis.value, index = Number(slider.value);
      clear();
      status.textContent = 'Reading slice…';
      try {
        check();
        const slice = await invoke('native_blob_nifti_slice', {
          projectId: ref.projectId, sha256: ref.sha256, axis: name, index
        });
        if (closed || revision !== request) return;
        check();
        const { dims, width, height, min, max, bricks_read, manifest_sha256, values } = slice;
        const [u, v, fixed] = planes[name];
        if (slice.axis !== name || slice.index !== index || dims?.length !== 3
            || !dims.every(d => Number.isSafeInteger(d) && d > 0) || index >= dims[fixed]
            || width !== dims[u] || height !== dims[v] || width * height > 4194304
            || values?.length !== width * height || !/^[a-f0-9]{64}$/.test(manifest_sha256)) {
          throw new Error('Invalid NIfTI slice.');
        }
        slider.max = String(dims[fixed] - 1);
        slider.disabled = dims[fixed] === 1;
        svg.setAttribute('aria-label', name + ' slice ' + index);
        draw(svg, slice);
        output.textContent = name + ' slice ' + index + ' · Dimensions ' + dims.join(' × ')
          + ' · Window ' + (min === null ? 'no finite voxels' : min + ' to ' + max)
          + ' · Bricks read ' + bricks_read + ' · Manifest SHA-256 ' + manifest_sha256;
        selection = { axis: name, index, dims, manifestSha256: manifest_sha256, min, max };
        bot.disabled = !options.onRerun;
        status.textContent = '';
      } catch (err) {
        if (!closed && revision === request) {
          clear();
          status.textContent = err?.message || String(err);
        }
      }
    }
    axis.onchange = () => { slider.value = '0'; slider.disabled = true; return refresh(); };
    slider.oninput = refresh;
    bot.onclick = () => {
      if (closed || !selection || !options.onRerun) return;
      try { check(); } catch (err) { clear(); status.textContent = err.message; return; }
      options.onRerun(ref, selection);
    };
    slider.disabled = true;
    return { ready: refresh(), destroy() { closed = true; host.replaceChildren(); } };
  }

  window.AthenaNiftiViewer = Object.freeze({ mount });
})();
