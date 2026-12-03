(() => {
  'use strict';
  const C = window.AthenaSurfaceContract;
  const planes = { axial: [0, 1, 2], coronal: [0, 2, 1], sagittal: [1, 2, 0] };
  const commands = {
    slice: 'native_blob_nifti_slice', mip: 'native_blob_nifti_mip', overview: 'native_blob_nifti_overview'
  };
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

  function select(choices) {
    const control = document.createElement('select');
    for (const [value, label] of choices) {
      const option = document.createElement('option');
      option.value = value;
      option.textContent = label;
      control.append(option);
    }
    control.options[0].selected = true;
    return control;
  }

  function validDims(dims) {
    return Array.isArray(dims) && dims.length === 3 && dims.every(d => Number.isSafeInteger(d) && d > 0);
  }

  function validatePlane(plane, mode, axis, index, thickness) {
    const { dims, width, height, min, max, bricks_read, manifest_sha256, values } = plane || {};
    const [u, v, fixed] = planes[axis];
    if (plane?.axis !== axis || !validDims(dims) || width !== dims[u] || height !== dims[v]
        || width * height > 4194304 || !Array.isArray(values) || values.length !== width * height
        || !Number.isSafeInteger(bricks_read) || bricks_read < 0
        || typeof manifest_sha256 !== 'string' || !/^[a-f0-9]{64}$/.test(manifest_sha256)
        || !(min === null && max === null || Number.isFinite(min) && Number.isFinite(max) && min <= max)
        || !values.every(value => value === null || Number.isFinite(value) && min !== null && value >= min && value <= max)
        || (mode === 'mip' ? plane.start !== index || plane.thickness !== thickness || index > dims[fixed] - thickness
          : plane.index !== index || index >= dims[fixed])
        || (mode === 'overview' && (plane.factor !== 4 || !validDims(plane.source_dims)
          || !dims.every((d, i) => d === Math.ceil(plane.source_dims[i] / 4))))) {
      throw new Error('Invalid NIfTI ' + mode + '.');
    }
  }

  function mount(host, options) {
    const ref = options.artifactRef;
    const check = () => C.scientificView(ref, options.view, options.getProjectId());
    check();
    const invoke = options.invoke || window.__TAURI__?.core.invoke;
    const axis = select(Object.keys(planes).map(name => [name, name[0].toUpperCase() + name.slice(1)]));
    const mode = select([['slice', 'Single Slice'], ['mip', 'Slab MIP'], ['overview', '4× Overview']]);
    mode.setAttribute('aria-label', 'NIfTI view mode');
    const thickness = document.createElement('input');
    thickness.type = 'number'; thickness.min = '1'; thickness.max = '64';
    thickness.setAttribute('value', '16'); thickness.disabled = true;
    thickness.setAttribute('aria-label', 'Slab thickness');
    const slider = document.createElement('input');
    slider.type = 'range'; slider.min = '0'; slider.max = '0'; slider.value = '0';
    const axisLabel = document.createElement('label'), indexLabel = document.createElement('label');
    const modeLabel = document.createElement('label'), thicknessLabel = document.createElement('label');
    const indexText = document.createTextNode('Slice index ');
    axisLabel.append('Axis ', axis); indexLabel.append(indexText, slider);
    modeLabel.append('Mode ', mode); thicknessLabel.append('Slab thickness ', thickness);
    const output = document.createElement('output'), status = document.createElement('p');
    status.setAttribute('role', 'status');
    const svg = document.createElementNS(ns, 'svg');
    svg.setAttribute('width', '100%'); svg.setAttribute('height', '256');
    svg.setAttribute('role', 'img'); svg.setAttribute('shape-rendering', 'crispEdges');
    const bot = document.createElement('button');
    bot.type = 'button'; bot.textContent = 'Ask Research Bot about slice';
    host.replaceChildren(axisLabel, indexLabel, modeLabel, thicknessLabel, output, svg, bot, status);

    let revision = 0, closed = false, selection, sourceDims, requestedThickness;
    function clear() {
      selection = null;
      output.textContent = '';
      svg.replaceChildren();
      svg.removeAttribute('aria-label');
      bot.disabled = true;
    }
    function limitIndex(last) {
      slider.max = String(last);
      if (Number(slider.value) > last) slider.value = String(last);
      slider.disabled = last === 0;
    }
    async function refresh() {
      if (closed) return;
      const request = ++revision;
      const name = axis.value, view = mode.value, fixed = planes[name][2];
      clear();
      status.textContent = 'Reading ' + (view === 'mip' ? 'slab MIP' : view) + '…';
      try {
        check();
        let span = 1;
        if (view === 'mip') {
          requestedThickness = thickness.value;
          span = Number(requestedThickness);
          if (!Number.isInteger(span) || span < 1 || span > 64) {
            throw new Error('Slab thickness must be a whole number from 1 to 64.');
          }
          if (sourceDims) {
            span = Math.min(span, sourceDims[fixed]);
            thickness.value = requestedThickness = String(span);
            limitIndex(sourceDims[fixed] - span);
          }
        }
        const index = Number(slider.value);
        if (!Number.isSafeInteger(index) || index < 0) throw new Error('Invalid NIfTI index.');
        const position = view === 'mip' ? { start: index, thickness: span } : { index };
        const slice = await invoke(commands[view], { projectId: ref.projectId, sha256: ref.sha256, axis: name, ...position });
        if (closed || revision !== request) return;
        check();
        validatePlane(slice, view, name, index, span);
        const { dims, min, max, bricks_read, manifest_sha256 } = slice;
        sourceDims = view === 'overview' ? slice.source_dims : dims;
        limitIndex(dims[fixed] - span);
        let label = name + ' slice ' + index, dimensions = 'Dimensions ' + dims.join(' × ');
        const provenance = { axis: name, ...position, dims, manifestSha256: manifest_sha256, min, max };
        if (view === 'mip') {
          label = name + ' Slab MIP ' + index + '–' + (index + span - 1);
          provenance.mode = view;
        } else if (view === 'overview') {
          label = name + ' 4× Overview slice ' + index;
          dimensions += ' · Source dimensions ' + sourceDims.join(' × ');
          Object.assign(provenance, { mode: view, factor: slice.factor, sourceDims });
        }
        svg.setAttribute('aria-label', label);
        draw(svg, slice);
        output.textContent = label + ' · ' + dimensions
          + ' · Window ' + (min === null ? 'no finite voxels' : min + ' to ' + max)
          + ' · Bricks read ' + bricks_read + ' · Manifest SHA-256 ' + manifest_sha256;
        selection = provenance;
        bot.disabled = !options.onRerun;
        status.textContent = '';
      } catch (err) {
        if (!closed && revision === request) {
          clear();
          status.textContent = err?.message || String(err);
        }
      }
    }
    function resetIndex() { slider.value = '0'; slider.disabled = true; return refresh(); }
    axis.onchange = resetIndex;
    mode.onchange = () => {
      const mip = mode.value === 'mip', overview = mode.value === 'overview';
      thickness.disabled = !mip;
      indexText.textContent = mip ? 'Slab start ' : overview ? 'Overview index ' : 'Slice index ';
      bot.textContent = 'Ask Research Bot about ' + (mip ? 'slab' : overview ? 'overview' : 'slice');
      return resetIndex();
    };
    thickness.oninput = thickness.onchange = () => {
      if (!thickness.disabled && thickness.value !== requestedThickness) return refresh();
    };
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
