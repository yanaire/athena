(() => {
  'use strict';
  const C = window.AthenaSurfaceContract;
  const planes = { axial: [0, 1, 2], coronal: [0, 2, 1], sagittal: [1, 2, 0] };
  const commands = {
    slice: 'native_blob_nifti_slice', mip: 'native_blob_nifti_mip', overview: 'native_blob_nifti_overview',
    oblique: 'native_blob_nifti_mpr'
  };
  const ns = 'http://www.w3.org/2000/svg';

  // Sample a bounded preview while preserving the plane's aspect ratio. Each
  // grayscale level uses a single SVG path, even for multi-megapixel slices.
  function draw(svg, { width, height, spacing, min, max, values }) {
    const scale = Math.min(1, 192 / Math.max(width, height));
    const cols = Math.max(1, Math.round(width * scale)), rows = Math.max(1, Math.round(height * scale));
    const [sx, sy] = Array.isArray(spacing) && spacing.length === 2 && spacing.every(s => Number.isFinite(s) && s > 0)
      ? spacing : [1, 1];
    const physW = width * sx, physH = height * sy;
    svg.setAttribute('viewBox', '0 0 ' + physW + ' ' + physH);
    const pixels = document.createElementNS(ns, 'g');
    pixels.setAttribute('transform', 'scale(' + physW / cols + ' ' + physH / rows + ')');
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
      pixels.append(path);
    }
    svg.append(pixels);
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

  function obliquePlane(dims, degrees) {
    if (!degrees.every(angle => Number.isFinite(angle) && Math.abs(angle) <= 180)) {
      throw new Error('Oblique angles must be between -180° and 180°.');
    }
    // First two columns of Rz(yaw) Ry(pitch) Rx(roll), in RAS voxel coordinates.
    const [yaw, pitch, roll] = degrees.map(angle => angle * Math.PI / 180);
    const cy = Math.cos(yaw), sy = Math.sin(yaw), cp = Math.cos(pitch), sp = Math.sin(pitch);
    const cr = Math.cos(roll), sr = Math.sin(roll);
    return {
      origin: dims ? dims.map(d => (d - 1) / 2) : [0, 0, 0],
      uAxis: [cy * cp, sy * cp, -sp],
      vAxis: [cy * sp * sr - sy * cr, sy * sp * sr + cy * cr, cp * sr],
      width: Math.min(dims?.[0] ?? 256, 1024), height: Math.min(dims?.[1] ?? 256, 1024), step: 1
    };
  }

  function matchesVector(actual, expected) {
    // Tauri returns f32 components as JSON numbers.
    return Array.isArray(actual) && actual.length === 3
      && actual.every((v, i) => Number.isFinite(v) && Math.fround(v) === Math.fround(expected[i]));
  }

  function matchesPosition(plane, mode, position) {
    if (mode === 'oblique') {
      return plane.mode === mode && plane.width === position.width && plane.height === position.height
        && matchesVector(plane.origin, position.origin) && matchesVector(plane.u_axis, position.uAxis)
        && matchesVector(plane.v_axis, position.vAxis) && plane.step === position.step;
    }
    const { axis, index, start, thickness } = position;
    const [u, v, fixed] = planes[axis];
    const { dims } = plane;
    if (plane.axis !== axis || plane.width !== dims[u] || plane.height !== dims[v]) return false;
    if (mode === 'mip') return plane.start === start && plane.thickness === thickness && start <= dims[fixed] - thickness;
    return plane.index === index && index < dims[fixed] && (mode !== 'overview'
      || plane.factor === 4 && validDims(plane.source_dims) && dims.every((d, i) => d === Math.ceil(plane.source_dims[i] / 4)));
  }

  function validatePlane(plane, mode, position) {
    const { dims, width, height, min, max, bricks_read, manifest_sha256, values } = plane || {};
    if (!validDims(dims) || !matchesPosition(plane, mode, position) || width * height > 4194304
        || !Array.isArray(values) || values.length !== width * height
        || !Number.isSafeInteger(bricks_read) || bricks_read < 0
        || typeof manifest_sha256 !== 'string' || !/^[a-f0-9]{64}$/.test(manifest_sha256)
        || !(min === null && max === null || Number.isFinite(min) && Number.isFinite(max) && min <= max)
        || !values.every(value => value === null || Number.isFinite(value) && min !== null && value >= min && value <= max)) {
      throw new Error('Invalid NIfTI ' + mode + '.');
    }
  }

  function mount(host, options) {
    const ref = options.artifactRef;
    const check = () => C.scientificView(ref, options.view, options.getProjectId());
    check();
    const invoke = options.invoke || window.__TAURI__?.core.invoke;
    const axis = select(Object.keys(planes).map(name => [name, name[0].toUpperCase() + name.slice(1)]));
    const mode = select([['slice', 'Single Slice'], ['mip', 'Slab MIP'], ['overview', '4× Overview'], ['oblique', 'Oblique MPR']]);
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
    const angleLabels = document.createDocumentFragment();
    const angles = ['Yaw', 'Pitch', 'Roll'].map(name => {
      const label = document.createElement('label'), input = document.createElement('input');
      input.type = 'number'; input.min = '-180'; input.max = '180'; input.step = 'any';
      input.value = '0'; input.disabled = true;
      input.setAttribute('aria-label', 'Oblique ' + name.toLowerCase());
      label.append(name + ' (°) ', input);
      angleLabels.append(label);
      return input;
    });
    const output = document.createElement('output'), status = document.createElement('p');
    status.setAttribute('role', 'status');
    const svg = document.createElementNS(ns, 'svg');
    svg.setAttribute('width', '100%'); svg.setAttribute('height', '256');
    svg.setAttribute('role', 'img'); svg.setAttribute('shape-rendering', 'crispEdges');
    const bot = document.createElement('button');
    bot.type = 'button'; bot.textContent = 'Ask Research Bot about slice';
    host.replaceChildren(axisLabel, indexLabel, modeLabel, thicknessLabel, angleLabels, output, svg, bot, status);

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
    function indexedPosition(view, name, fixed) {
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
      return view === 'mip' ? { axis: name, start: index, thickness: span } : { axis: name, index };
    }
    async function refresh() {
      if (closed) return;
      const request = ++revision;
      const name = axis.value, view = mode.value, fixed = planes[name][2];
      clear();
      status.textContent = 'Reading ' + (view === 'mip' ? 'slab MIP' : view) + '…';
      try {
        check();
        const degrees = view === 'oblique' ? angles.map(input => input.value === '' ? NaN : Number(input.value)) : null;
        const position = degrees ? obliquePlane(sourceDims, degrees) : indexedPosition(view, name, fixed);
        const slice = await invoke(commands[view], { projectId: ref.projectId, sha256: ref.sha256, ...position });
        if (closed || revision !== request) return;
        check();
        validatePlane(slice, view, position);
        const { dims, min, max, bricks_read, manifest_sha256 } = slice;
        sourceDims = view === 'overview' ? slice.source_dims : dims;
        let label, provenance, dimensions = 'Dimensions ' + dims.join(' × ');
        if (degrees) {
          const [yaw, pitch, roll] = degrees;
          label = 'Oblique MPR · Yaw ' + yaw + '° · Pitch ' + pitch + '° · Roll ' + roll + '°';
          provenance = { mode: view, yaw, pitch, roll, origin: slice.origin, uAxis: slice.u_axis, vAxis: slice.v_axis, step: slice.step };
        } else {
          const { index, start, thickness = 1 } = position;
          limitIndex(dims[fixed] - thickness);
          provenance = position;
          label = name + ' slice ' + index;
          if (view === 'mip') {
            label = name + ' Slab MIP ' + start + '–' + (start + thickness - 1);
            provenance.mode = view;
          } else if (view === 'overview') {
            label = name + ' 4× Overview slice ' + index;
            dimensions += ' · Source dimensions ' + sourceDims.join(' × ');
            Object.assign(provenance, { mode: view, factor: slice.factor, sourceDims });
          }
        }
        svg.setAttribute('aria-label', label);
        draw(svg, slice);
        output.textContent = label + ' · ' + dimensions
          + ' · Window ' + (min === null ? 'no finite voxels' : min + ' to ' + max)
          + ' · Bricks read ' + bricks_read + ' · Manifest SHA-256 ' + manifest_sha256;
        selection = { ...provenance, dims, manifestSha256: manifest_sha256, min, max };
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
      const mip = mode.value === 'mip', overview = mode.value === 'overview', oblique = mode.value === 'oblique';
      thickness.disabled = !mip;
      axis.disabled = oblique;
      for (const angle of angles) angle.disabled = !oblique;
      indexText.textContent = mip ? 'Slab start ' : overview ? 'Overview index ' : 'Slice index ';
      bot.textContent = 'Ask Research Bot about ' + (oblique ? 'oblique plane' : mip ? 'slab' : overview ? 'overview' : 'slice');
      return resetIndex();
    };
    thickness.oninput = thickness.onchange = () => {
      if (!thickness.disabled && thickness.value !== requestedThickness) return refresh();
    };
    slider.oninput = refresh;
    for (const angle of angles) angle.oninput = refresh;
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
