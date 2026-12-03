'use strict';

const test = require('node:test');
const assert = require('node:assert/strict');
const { createHash } = require('node:crypto');
const fs = require('node:fs');
const path = require('node:path');
const vm = require('node:vm');
const { parseHTML } = require('linkedom');

const project = 'lab-a';
const rangeLimit = 256 * 1024;

function setup(globals = {}) {
  const { document, window } = parseHTML('<html><body><main></main></body></html>');
  const context = vm.createContext({ window, document, TextDecoder, ...globals });
  for (const file of ['surfaces-contract.js', 'engineering-renderers.js', 'surface-csv-viewer.js', 'surface-signal-viewer.js', 'surface-nifti-viewer.js', 'native-results.js']) {
    vm.runInContext(fs.readFileSync(path.join(__dirname, '../ui', file), 'utf8'), context, { filename: file });
  }
  return { window, contract: window.AthenaSurfaceContract, host: document.querySelector('main') };
}

function datasetEntry(id, bytes, mediaType) {
  return {
    dataset_id: id,
    version: 3,
    blob: {
      project_id: project, sha256: createHash('sha256').update(bytes).digest('hex'),
      size_bytes: bytes.length, version: 1, media_type: mediaType
    }
  };
}

function fixture(contract, bytes, signal) {
  const entry = datasetEntry(signal ? signal.modality + '-recording' : 'observations', bytes,
    signal ? 'application/octet-stream' : 'text/csv');
  const viewer = signal ? 'biomedical_signal' : 'large_csv';
  const ref = contract.createArtifactRef(entry, project, viewer, signal);
  const reads = [];
  const options = {
    artifactRef: ref, view: 'results', getProjectId: () => project, store: contract.createSurfaceStore(),
    invoke(command, { projectId, sha256, offset, length }) {
      assert.equal(command, 'native_blob_read_range');
      assert.equal(projectId, project);
      assert.equal(sha256, entry.blob.sha256);
      assert.ok(Number.isSafeInteger(offset) && offset >= 0 && offset + length <= bytes.length);
      assert.ok(Number.isSafeInteger(length) && length > 0 && length <= rangeLimit);
      reads.push({ offset, length });
      return bytes.subarray(offset, offset + length);
    }
  };
  return { entry, ref, options, reads };
}

function checkBotContext(contract, ref, call) {
  assert.equal(call.length, 2);
  const [artifact, selection] = call;
  assert.equal(artifact, ref);
  const context = contract.buildStructuredSelectionContext(artifact, selection);
  assert.equal(context.projectId, project);
  assert.equal(context.datasetId, ref.artifactId);
  assert.equal(context.artifactVersion, 3);
  assert.equal(context.artifactSha256, ref.sha256);
  assert.equal(context.blobRef, ref.blobRef);
  return context;
}

test('million-row CSV seeks by page, renders only its window and sends absolute selections to Bot', async t => {
  const { window, contract, host } = setup();
  const count = 1_000_041;
  const header = 'sample,group\n';
  const recordWidth = '0000000,A\n'.length;
  const bytes = Buffer.alloc(header.length + count * recordWidth);
  bytes.write(header);
  for (let i = 0; i < count; i++) {
    bytes.write(String(i).padStart(7, '0') + ',A\n', header.length + i * recordWidth);
  }
  const { ref, options, reads } = fixture(contract, bytes);
  const calls = [];
  options.onAskBot = (...args) => calls.push(args);
  const view = window.AthenaCsvViewer.mount(host, options);
  t.after(() => view.destroy());
  await view.ready;

  const slider = host.querySelector('[type=range]');
  assert.equal(Number(slider.max), count - 1);
  function checkWindow(start, length) {
    const rows = host.querySelectorAll('tbody tr');
    assert.equal(rows.length, length);
    assert.equal(host.querySelector('output').textContent, 'Rows ' + (start + 1) + '–' + (start + length) + ' of ' + count);
    for (const [index, row] of Array.from(rows).entries()) {
      const cells = row.querySelectorAll('td');
      assert.equal(cells[0].textContent, String(start + index + 1));
      assert.equal(cells[1].textContent, String(start + index).padStart(7, '0'));
    }
  }

  checkWindow(0, 32);
  reads.length = 0;
  const start = 999_999; // Window spans two pages.
  slider.value = String(start);
  slider.dispatchEvent(new window.Event('input'));
  await new Promise(resolve => setImmediate(resolve));
  checkWindow(start, 32);
  assert.ok(reads.length > 0);
  const firstPageOffset = header.length + (start - start % 32) * recordWidth;
  for (const { offset, length } of reads) {
    assert.ok(offset >= firstPageOffset && offset + length <= firstPageOffset + 64 * recordWidth,
      'a distant seek should read only the two indexed pages');
  }

  const checkbox = host.querySelectorAll('tbody input')[7];
  checkbox.checked = true;
  checkbox.dispatchEvent(new window.Event('change'));
  const select = host.querySelector('select');
  select.options[0].selected = true;
  select.dispatchEvent(new window.Event('change'));

  await view.scrollToRow(count - 2);
  checkWindow(count - 2, 2);
  await view.scrollToRow(start);
  checkWindow(start, 32);
  assert.equal(host.querySelectorAll('tbody input')[7].checked, true);
  host.querySelector('button').click();
  assert.equal(calls.length, 1);
  const context = checkBotContext(contract, ref, calls[0]);
  assert.deepEqual(Array.from(context.selectedRows), [start + 7]);
  assert.deepEqual(Array.from(context.selectedColumns), ['sample']);
});

for (const modality of ['EMG', 'ECG', 'EEG', 'EDA']) {
  test(modality + ' renders bounded eight-channel envelopes, retains spikes and sends the selected interval', async t => {
    const { window, contract, host } = setup();
    const frames = 20_000;
    const channels = Array.from({ length: 8 }, (_, i) => 'ch' + (i + 1));
    const samplingHz = 2000;
    const stride = channels.length * 4;
    const bytes = Buffer.alloc(frames * stride);
    // Adjacent extrema inside one bin, at distinct times and amplitudes for each channel.
    const spikeAt = channel => 8200 + 1000 * channel;
    for (let c = 0; c < channels.length; c++) {
      bytes.writeFloatLE(100 + c, spikeAt(c) * stride + 4 * c);
      bytes.writeFloatLE(-20 - c, (spikeAt(c) + 1) * stride + 4 * c);
    }
    const signal = { modality, channels, samplingHz, encoding: 'float32le-interleaved' };
    const { ref, options, reads } = fixture(contract, bytes, signal);
    const calls = [];
    options.onRerun = (...args) => calls.push(args);
    const view = window.AthenaSignalViewer.mount(host, options);
    t.after(() => view.destroy());
    await view.ready;
    assert.ok(reads.length > 1);
    assert.equal(host.querySelectorAll('svg').length, 8);
    for (const [c, svg] of Array.from(host.querySelectorAll('svg')).entries()) {
      assert.equal(svg.getAttribute('aria-label'), channels[c]);
      assert.equal(svg.previousElementSibling.textContent, channels[c] + ' · ' + (-20 - c).toPrecision(4) + ' to ' + (100 + c).toPrecision(4));
      const points = Array.from(svg.querySelector('path').getAttribute('d').matchAll(/[ML]([\d.]+) ([\d.]+)/g),
        match => [Number(match[1]), Number(match[2])]);
      assert.ok(points.length > 0 && points.length <= 2 * 512);
      const x = frame => Number((1024 * frame / (frames - 1)).toFixed(2));
      assert.deepEqual(points.filter(([, y]) => y === 2 || y === 62),
        [[x(spikeAt(c)), 2], [x(spikeAt(c) + 1), 62]]);
    }
    const box = host.querySelector('fieldset input');
    box.checked = false;
    box.dispatchEvent(new window.Event('change'));
    const [from, to] = host.querySelectorAll('input[type=number]');
    from.value = '3';
    from.dispatchEvent(new window.Event('input'));
    to.value = '5.5';
    to.dispatchEvent(new window.Event('input'));
    host.querySelector('.rerun').click();
    assert.equal(calls.length, 1);
    const context = checkBotContext(contract, ref, calls[0]);
    assert.equal(context.signal, ref.signal);
    assert.deepEqual(Array.from(context.selectedChannels), channels.slice(1));
    assert.deepEqual(Array.from(context.timeRangeSeconds), [3, 5.5]);
  });
}

test('scientific views share immutable references and reject foreign projects before and after a range read', async () => {
  const { contract } = setup();
  const { entry, ref, options, reads } = fixture(contract, Buffer.from('a,b\n1,2\n'));
  for (const view of ['inline_chat', 'results', 'expanded_workspace', 'research_inspector']) {
    const bound = contract.scientificView(ref, view, project);
    assert.equal(bound.artifactRef, ref);
    assert.equal(bound.blobRef, ref.blobRef);
  }
  assert.ok(Object.isFrozen(ref) && Object.isFrozen(ref.blobRef));
  const other = 'lab-b';
  assert.throws(() => contract.createArtifactRef(entry, other, 'large_csv'), /project/);
  assert.throws(() => contract.openScientificSource(ref, { ...options, getProjectId: () => other }), /project/);
  let active = project;
  options.getProjectId = () => active;
  let finishRead;
  const read = contract.openScientificSource(ref, { ...options, invoke(...args) {
    const bytes = options.invoke(...args);
    return new Promise(resolve => { finishRead = () => resolve(bytes); });
  } });
  const pending = read(0, 2);
  active = other;
  finishRead();
  await assert.rejects(pending, /project/);
  await assert.rejects(read(0, 2), /project/);
  assert.equal(reads.length, 1);
});

test('pyramid signal viewport plots both spike extrema at their exact frames without raw reads', async t => {
  const { window, contract, host } = setup();
  const frames = 1024, channels = ['lead'];
  const { ref, options } = fixture(contract, Buffer.alloc(4 * frames), {
    modality: 'ECG', encoding: 'float32le-interleaved', channels, samplingHz: 128, pyramid: true
  });
  const commands = [];
  options.invoke = (command, args) => {
    commands.push(command);
    assert.equal(args.projectId, project);
    assert.equal(args.sha256, ref.sha256);
    assert.deepEqual(Array.from(args.channels), channels);
    assert.equal(args.startFrame, 0);
    assert.equal(args.endFrame, frames);
    assert.equal(args.maxBins, 512);
    return { source: 'pyramid', start_frame: 0, end_frame: frames, bins: 2, channels: [
      { name: 'lead', buckets: [{ min: -7, max: 19, min_at: 211, max_at: 210 }, null] }
    ] };
  };
  const view = window.AthenaSignalViewer.mount(host, options);
  t.after(() => view.destroy());
  await view.ready;
  assert.deepEqual(commands, ['native_blob_signal_viewport']);
  assert.match(host.querySelector('[role=status]').textContent, /Pyramid/);
  const x = frame => (1024 * frame / (frames - 1)).toFixed(2);
  assert.equal(host.querySelector('svg path').getAttribute('d'), 'M' + x(210) + ' 2.00L' + x(211) + ' 62.00');
});

test('NIfTI slices track the axis and index, guard stale and foreign reads, and send slice provenance', async t => {
  const { window, contract, host } = setup();
  const { entry, options } = fixture(contract, Buffer.alloc(400));
  entry.blob.media_type = 'application/x-nifti';
  const ref = contract.createArtifactRef(entry, project, 'nifti_2d');
  const dims = [2, 3, 4], digest = 'a2'.repeat(32);
  const shapes = { axial: [2, 3], coronal: [2, 4], sagittal: [3, 4] };
  const calls = [], reruns = [];
  let active = project, delay = false, finish;
  Object.assign(options, {
    artifactRef: ref, getProjectId: () => active, onRerun: (...args) => reruns.push(args),
    invoke(command, { projectId, sha256, axis, index }) {
      assert.equal(command, 'native_blob_nifti_slice');
      assert.equal(projectId, project);
      assert.equal(sha256, ref.sha256);
      calls.push([axis, index]);
      const [width, height] = shapes[axis];
      const values = Array.from({ length: width * height }, (_, i) => index + i);
      const result = { axis, index, dims, width, height, min: index, max: values.at(-1),
        bricks_read: 1, manifest_sha256: digest, values };
      return delay ? new Promise(resolve => { finish = () => resolve(result); }) : result;
    }
  });
  const view = window.AthenaNiftiViewer.mount(host, options);
  t.after(() => view.destroy());
  await view.ready;
  const select = host.querySelector('select'), slider = host.querySelector('input[type=range]');
  const readout = host.querySelector('output'), bot = host.querySelector('button');
  function checkSlice(axis, index, limit) {
    assert.equal(host.querySelector('svg').getAttribute('aria-label'), axis + ' slice ' + index);
    assert.ok(host.querySelector('path[fill="rgb(255,255,255)"]'));
    assert.ok(host.querySelector('path[fill="rgb(0,0,0)"]'));
    assert.equal(Number(slider.max), limit);
    assert.match(readout.textContent, /Dimensions 2 × 3 × 4/);
    assert.match(readout.textContent, /Bricks read 1/);
    assert.ok(readout.textContent.includes(digest));
  }
  const tick = () => new Promise(resolve => setImmediate(resolve));
  async function choose(axis) {
    select.querySelector('option[value="' + axis + '"]').selected = true;
    select.dispatchEvent(new window.Event('change'));
    await tick();
  }
  checkSlice('axial', 0, 3);
  await choose('coronal');
  checkSlice('coronal', 0, 2);
  delay = true;
  slider.value = '2';
  slider.dispatchEvent(new window.Event('input'));
  delay = false;
  await choose('sagittal');
  finish();
  await tick();
  checkSlice('sagittal', 0, 1);
  slider.value = '1';
  slider.dispatchEvent(new window.Event('input'));
  await tick();
  checkSlice('sagittal', 1, 1);
  assert.deepEqual(calls, [['axial', 0], ['coronal', 0], ['coronal', 2], ['sagittal', 0], ['sagittal', 1]]);
  bot.click();
  assert.equal(reruns.length, 1);
  assert.equal(reruns[0][0], ref);
  assert.deepEqual({ ...reruns[0][1] }, { axis: 'sagittal', index: 1, dims, manifestSha256: digest, min: 1, max: 12 });
  delay = true;
  await choose('axial');
  active = 'lab-b';
  finish();
  await tick();
  assert.match(host.querySelector('[role=status]').textContent, /project/);
  assert.equal(host.querySelector('svg path'), null);
  assert.equal(readout.textContent, '');
  await choose('coronal');
  bot.click();
  assert.equal(calls.length, 6);
  assert.equal(reruns.length, 1);
});

const nextTurn = () => new Promise(resolve => setImmediate(resolve));

async function mountNiftiModes(t, { getProjectId = () => project, respond = plane => plane, sourceDims = [5, 9, 17] } = {}) {
  const { window, contract, host } = setup();
  const { entry, options } = fixture(contract, Buffer.alloc(400));
  entry.blob.media_type = 'application/x-nifti';
  const ref = contract.createArtifactRef(entry, project, 'nifti_2d');
  const overviewDims = sourceDims.map(d => Math.ceil(d / 4)), digest = 'b4'.repeat(32);
  const calls = [], reruns = [];
  const view = window.AthenaNiftiViewer.mount(host, {
    ...options, artifactRef: ref, getProjectId, onRerun: (...args) => reruns.push(args),
    invoke(command, args) {
      calls.push({ command, ...args });
      if (command === 'native_blob_nifti_mpr') {
        const { origin, uAxis, vAxis, width, height, step } = args;
        const values = Array.from({ length: width * height }, (_, i) => i);
        return respond({ mode: 'oblique', origin: Array.from(origin, Math.fround), u_axis: Array.from(uAxis, Math.fround),
          v_axis: Array.from(vAxis, Math.fround), step, width, height, dims: sourceDims,
          min: 0, max: values.at(-1), bricks_read: 2, manifest_sha256: digest, values });
      }
      const { axis, index, start, thickness } = args;
      const overview = command === 'native_blob_nifti_overview';
      const dims = overview ? overviewDims : sourceDims;
      const [x, y, z] = dims;
      const [width, height] = { axial: [x, y], coronal: [x, z], sagittal: [y, z] }[axis];
      const min = (index ?? start) - 10;
      const values = Array.from({ length: width * height }, (_, i) => min + i);
      const position = command === 'native_blob_nifti_mip' ? { start, thickness } : { index };
      const plane = { axis, ...position, dims, width, height, min, max: values.at(-1),
        bricks_read: 2, manifest_sha256: digest, values };
      if (overview) Object.assign(plane, { factor: 4, source_dims: sourceDims });
      return respond(plane);
    }
  });
  t.after(() => view.destroy());
  await view.ready;
  function choose(optionSelector) {
    const option = host.querySelector(optionSelector);
    option.selected = true;
    option.parentElement.dispatchEvent(new window.Event('change'));
    return nextTurn();
  }
  function input(control, value) {
    control.value = String(value);
    control.dispatchEvent(new window.Event('input'));
    return nextTurn();
  }
  return { host, ref, calls, reruns, sourceDims, overviewDims, digest, choose, input };
}

test('NIfTI Slab MIP uses the chosen thickness, bounds the slab start and sends slab provenance', async t => {
  const { host, ref, calls, reruns, sourceDims, digest, choose, input } = await mountNiftiModes(t);
  const slider = host.querySelector('input[type=range]');
  const thickness = host.querySelector('[aria-label="Slab thickness"]');
  await choose('option[value=coronal]');
  await choose('[aria-label="NIfTI view mode"] option[value=mip]');
  assert.equal(calls.at(-1).command, 'native_blob_nifti_mip');
  assert.equal(thickness.disabled, false);
  assert.equal(Number(slider.max), sourceDims[1] - Number(thickness.value));

  await input(thickness, 3);
  const request = { command: 'native_blob_nifti_mip', projectId: project, sha256: ref.sha256,
    axis: 'coronal', thickness: 3 };
  assert.deepEqual(calls.at(-1), { ...request, start: 0 });
  assert.equal(Number(slider.max), sourceDims[1] - 3);
  await input(slider, 6);
  assert.deepEqual(calls.at(-1), { ...request, start: 6 });
  assert.equal(host.querySelector('output').textContent,
    'coronal Slab MIP 6–8 · Dimensions 5 × 9 × 17 · Window -4 to 80 · Bricks read 2 · Manifest SHA-256 ' + digest);
  assert.equal(host.querySelector('[role=status]').textContent, '');
  assert.ok(host.querySelector('svg path'));

  host.querySelector('button').click();
  assert.equal(reruns.length, 1);
  assert.equal(reruns[0][0], ref);
  assert.deepEqual({ ...reruns[0][1] }, { mode: 'mip', axis: 'coronal', start: 6, thickness: 3,
    dims: sourceDims, manifestSha256: digest, min: -4, max: 80 });
});

test('NIfTI 4× Overview rejects stale and foreign reads and sends overview provenance', async t => {
  let active = project, finishOverview;
  const { host, ref, calls, reruns, sourceDims, overviewDims, digest, choose, input } = await mountNiftiModes(t, {
    getProjectId: () => active,
    respond(plane) {
      if (plane.factor === 4 && plane.index === 1) {
        return new Promise(resolve => { finishOverview = () => resolve(plane); });
      }
      return plane;
    }
  });
  const slider = host.querySelector('input[type=range]'), bot = host.querySelector('button');
  const readout = host.querySelector('output'), status = host.querySelector('[role=status]');
  const request = { command: 'native_blob_nifti_overview', projectId: project, sha256: ref.sha256 };
  await choose('[aria-label="NIfTI view mode"] option[value=overview]');
  assert.deepEqual(calls.at(-1), { ...request, axis: 'axial', index: 0 });
  assert.equal(Number(slider.max), overviewDims[2] - 1);

  await input(slider, 1);
  assert.deepEqual(calls.at(-1), { ...request, axis: 'axial', index: 1 });
  await choose('option[value=coronal]');
  await input(slider, 2);
  assert.deepEqual(calls.at(-1), { ...request, axis: 'coronal', index: 2 });
  finishOverview();
  await nextTurn();
  assert.equal(Number(slider.max), overviewDims[1] - 1);
  assert.equal(host.querySelector('svg').getAttribute('aria-label'), 'coronal 4× Overview slice 2');
  assert.equal(readout.textContent, 'coronal 4× Overview slice 2 · Dimensions 2 × 3 × 5'
    + ' · Source dimensions 5 × 9 × 17 · Window -8 to 1 · Bricks read 2 · Manifest SHA-256 ' + digest);
  bot.click();
  assert.equal(reruns.length, 1);
  assert.equal(reruns[0][0], ref);
  assert.deepEqual({ ...reruns[0][1] }, { mode: 'overview', factor: 4, axis: 'coronal', index: 2,
    dims: overviewDims, sourceDims, manifestSha256: digest, min: -8, max: 1 });

  active = 'lab-b';
  bot.click();
  assert.equal(reruns.length, 1);
  assert.match(status.textContent, /project/);
  active = project;
  await input(slider, 1);
  assert.deepEqual(calls.at(-1), { ...request, axis: 'coronal', index: 1 });
  const readsBeforeSwitch = calls.length;
  active = 'lab-b';
  finishOverview();
  await nextTurn();
  assert.match(status.textContent, /project/);
  assert.equal(readout.textContent, '');
  assert.equal(host.querySelector('svg path'), null);
  assert.equal(bot.disabled, true);
  await input(slider, 0);
  bot.click();
  assert.equal(calls.length, readsBeforeSwitch);
  assert.equal(reruns.length, 1);
});

test('NIfTI Oblique MPR rotates a centered plane, rejects stale and foreign reads and sends oblique provenance', async t => {
  let active = project, delay = false, finish;
  const { host, ref, calls, reruns, sourceDims, digest, choose, input } = await mountNiftiModes(t, {
    sourceDims: [4, 5, 6], getProjectId: () => active,
    respond(plane) {
      if (delay && plane.mode === 'oblique') return new Promise(resolve => { finish = () => resolve(plane); });
      return plane;
    }
  });
  const angles = ['yaw', 'pitch', 'roll'].map(name => host.querySelector('[aria-label="Oblique ' + name + '"]'));
  const [yaw, pitch, roll] = angles, svg = host.querySelector('svg'), bot = host.querySelector('button');
  const readout = host.querySelector('output'), status = host.querySelector('[role=status]');
  const oblique = '[aria-label="NIfTI view mode"] option[value=oblique]';
  assert.equal(host.querySelector(oblique).textContent, 'Oblique MPR');
  for (const angle of angles) {
    assert.equal(angle.value, '0');
    assert.equal(angle.min, '-180');
    assert.equal(angle.max, '180');
    assert.equal(angle.disabled, true);
  }
  await choose(oblique);
  assert.ok(angles.every(angle => !angle.disabled));
  assert.equal(host.querySelector('input[type=range]').disabled, true);
  assert.deepEqual(Array.from(calls.at(-1).origin), [1.5, 2, 2.5]);

  await input(yaw, 45);
  await input(pitch, 30);
  delay = true;
  await input(roll, 90);
  assert.ok(Math.abs(calls.at(-1).vAxis[2] - Math.sqrt(3) / 2) < 1e-6);
  delay = false;
  await input(roll, 0);
  finish(); // The older, rolled plane must not replace this one.
  await nextTurn();

  const { uAxis, vAxis, origin, ...request } = calls.at(-1);
  assert.deepEqual(request, { command: 'native_blob_nifti_mpr', projectId: project, sha256: ref.sha256,
    width: 4, height: 5, step: 1 });
  assert.deepEqual(Array.from(origin), [1.5, 2, 2.5]);
  assert.ok(Math.abs(Math.hypot(...uAxis) - 1) < 1e-6 && Math.abs(Math.hypot(...vAxis) - 1) < 1e-6);
  assert.ok(Math.abs(uAxis.reduce((dot, u, i) => dot + u * vAxis[i], 0)) < 1e-6);
  const expectedU = [Math.sqrt(6) / 4, Math.sqrt(6) / 4, -0.5], expectedV = [-Math.SQRT1_2, Math.SQRT1_2, 0];
  assert.ok(expectedU.every((value, i) => Math.abs(uAxis[i] - value) < 1e-6));
  assert.ok(expectedV.every((value, i) => Math.abs(vAxis[i] - value) < 1e-6));

  const label = 'Oblique MPR · Yaw 45° · Pitch 30° · Roll 0°';
  assert.equal(svg.getAttribute('aria-label'), label);
  assert.ok(svg.querySelector('path[fill="rgb(255,255,255)"]'));
  assert.equal(readout.textContent, label + ' · Dimensions 4 × 5 × 6 · Window 0 to 19 · Bricks read 2 · Manifest SHA-256 ' + digest);
  bot.click();
  assert.equal(reruns.length, 1);
  assert.equal(reruns[0][0], ref);
  assert.deepEqual({ ...reruns[0][1] }, { mode: 'oblique', yaw: 45, pitch: 30, roll: 0,
    origin: [1.5, 2, 2.5], uAxis: expectedU.map(Math.fround), vAxis: expectedV.map(Math.fround),
    step: 1, dims: sourceDims, manifestSha256: digest, min: 0, max: 19 });

  const validReads = calls.length;
  await input(yaw, 181);
  assert.equal(calls.length, validReads);
  assert.match(status.textContent, /180°/);
  delay = true;
  await input(yaw, 44);
  const readsBeforeSwitch = calls.length;
  active = 'lab-b';
  finish();
  await nextTurn();
  assert.match(status.textContent, /project/);
  assert.equal(readout.textContent, '');
  assert.equal(svg.querySelector('path'), null);
  assert.equal(bot.disabled, true);
  await input(pitch, 29);
  bot.click();
  assert.equal(calls.length, readsBeforeSwitch);
  assert.equal(reruns.length, 1);
});

test('NIfTI draws anisotropic slices in physical units and falls back to unit voxel spacing', async t => {
  const spacings = [[1, 4], undefined, [2, 0], [2, Infinity], [4]];
  const { host, input } = await mountNiftiModes(t, {
    sourceDims: [256, 64, spacings.length],
    respond(plane) {
      const spacing = spacings[plane.index];
      return spacing === undefined ? plane : { ...plane, spacing };
    }
  });
  const svg = host.querySelector('svg'), slider = host.querySelector('input[type=range]');
  for (const index of spacings.keys()) {
    if (index) await input(slider, index);
    assert.equal(svg.getAttribute('viewBox'), index === 0 ? '0 0 256 256' : '0 0 256 64');
    assert.notEqual(svg.getAttribute('preserveAspectRatio'), 'none');
    const pixels = svg.querySelector('g[transform]');
    assert.ok(pixels?.querySelector('path'));
    const scale = /^scale\(([\d.]+) ([\d.]+)\)$/.exec(pixels.getAttribute('transform'));
    assert.ok(scale);
    // The 192 × 48 sampled pixels must fill the physical extent of the slice.
    assert.deepEqual([192 * Number(scale[1]), 48 * Number(scale[2])], [256, index === 0 ? 256 : 64]);
  }
});

test('native Results lists, imports and opens scientific datasets, forwards selections and rejects stale project reads', async t => {
  const operationId = '00000000-0000-4000-8000-000000000001';
  const { window, contract, host } = setup({ crypto: { randomUUID: () => operationId } });
  const csvBytes = Buffer.from('trial,value\nA,7\n');
  const csv = datasetEntry('trials', csvBytes, 'text/csv');
  const scan = { ...datasetEntry('scan', Buffer.alloc(400), 'application/x-nifti'), format: { kind: 'nifti' } };
  const recording = datasetEntry('recording', Buffer.alloc(32), 'application/octet-stream');
  const format = { kind: 'signal', modality: 'EEG', samplingHz: 4, channels: ['F3', 'F4'] };
  const entries = [csv, scan], calls = [], sent = [];
  const pendingSlice = Promise.withResolvers();
  let projectId = project, pendingList;
  const panel = window.AthenaNativeResults.mount(host, {
    getContext: () => ({ projectId, sessionId: 'session' }), surfaceStore: contract.createSurfaceStore(),
    failure: error => error.message, sendToBot: (...args) => sent.push(args),
    invoke: () => ({ editions: [] }),
    invokeBlob(command, args) {
      calls.push({ command, ...structuredClone(args) });
      switch (command) {
        case 'native_blob_list': return args.projectId === project ? pendingList?.promise ?? [...entries] : [];
        case 'native_blob_import_stream': return recording.blob;
        case 'native_blob_register_dataset': {
          const entry = { ...recording, dataset_id: args.datasetId, format: args.format };
          entries.push(entry);
          return entry;
        }
        case 'native_blob_read_range': return csvBytes.subarray(args.offset, args.offset + args.length);
        case 'native_blob_signal_viewport': return { source: 'pyramid', start_frame: 0, end_frame: 4, bins: 1,
          channels: format.channels.map(name => ({ name, buckets: [{ min: 0, max: 0, min_at: 0, max_at: 0 }] })) };
        case 'native_blob_nifti_slice': {
          const plane = { axis: 'axial', index: args.index, dims: [2, 1, 2], width: 2, height: 1,
            min: 0, max: 1, values: [0, 1], bricks_read: 1, manifest_sha256: 'ab'.repeat(32) };
          return args.index === 0 ? plane : pendingSlice.promise.then(() => plane);
        }
        default: throw new Error('Unexpected blob command: ' + command);
      }
    }
  });
  t.after(() => panel.hide());
  const action = key => host.querySelector('[data-edition-action="' + key + '"]');
  const datasetButton = entry => action('dataset:' + entry.dataset_id + ' · v' + entry.version);
  const detail = () => host.querySelector('.ac-native-surface-detail');
  function askBot(entry, viewer, selector = 'button') {
    const button = detail().querySelector(selector), before = sent.length;
    assert.equal(button.disabled, false);
    button.click();
    assert.equal(sent.length, before + 1);
    const [ref, selection] = sent.at(-1);
    assert.deepEqual([ref.viewer, ref.projectId, ref.artifactId, ref.version, ref.sha256],
      [viewer, project, entry.dataset_id, entry.version, entry.blob.sha256]);
    return structuredClone(contract.buildStructuredSelectionContext(ref, selection));
  }

  panel.show(projectId, true);
  await nextTurn();
  assert.deepEqual(calls, [{ command: 'native_blob_list', projectId }]);
  datasetButton(csv).click();
  await nextTurn();
  const row = detail().querySelector('tbody input');
  row.checked = true;
  row.dispatchEvent(new window.Event('change'));
  assert.deepEqual(askBot(csv, 'large_csv').selectedRows, [0]);

  action('import-dataset').click();
  await nextTurn();
  assert.deepEqual(calls.at(-1), { command: 'native_blob_import_stream', projectId, operationId });
  const fields = host.querySelector('.ac-native-dataset-fields');
  const [name, rate, channels] = fields.querySelectorAll('input');
  name.value = recording.dataset_id;
  fields.querySelector('option[value=EEG]').selected = true;
  fields.querySelector('select').dispatchEvent(new window.Event('change'));
  rate.value = '4';
  channels.value = 'F3, F4';
  action('confirm-dataset').click();
  await nextTurn();
  assert.deepEqual(calls.filter(call => call.command === 'native_blob_register_dataset'),
    [{ command: 'native_blob_register_dataset', projectId, datasetId: recording.dataset_id, sha256: recording.blob.sha256, format }]);
  assert.ok(datasetButton(recording));
  assert.equal(detail().querySelectorAll('.signal-traces svg').length, 2);
  const from = detail().querySelector('input[type=number]');
  from.value = '0.25';
  from.dispatchEvent(new window.Event('input'));
  const signal = askBot(recording, 'biomedical_signal', '.rerun');
  assert.deepEqual(signal.selectedChannels, format.channels);
  assert.deepEqual(signal.timeRangeSeconds, [0.25, 1]);

  datasetButton(scan).click();
  await nextTurn();
  const plane = askBot(scan, 'nifti_2d').niftiPlane;
  assert.deepEqual([plane.axis, plane.index, plane.manifestSha256], ['axial', 0, 'ab'.repeat(32)]);
  const slider = detail().querySelector('input[type=range]');
  slider.value = '1';
  slider.dispatchEvent(new window.Event('input'));
  assert.deepEqual(calls.at(-1), { command: 'native_blob_nifti_slice', projectId, sha256: scan.blob.sha256, axis: 'axial', index: 1 });
  pendingList = Promise.withResolvers();
  action('refresh-datasets').click();
  assert.deepEqual(calls.at(-1), { command: 'native_blob_list', projectId });
  const beforeSwitch = calls.length;

  // The desktop binding can change before Results has repainted for the new project.
  projectId = 'lab-b';
  pendingSlice.resolve();
  await nextTurn();
  assert.match(detail().querySelector('[role=status]').textContent, /project/);
  assert.equal(detail().querySelector('svg path'), null);
  slider.value = '0';
  slider.dispatchEvent(new window.Event('input'));
  detail().querySelector('button').click();
  assert.equal(calls.length, beforeSwitch);
  assert.equal(sent.length, 3);

  panel.show(projectId, true);
  await nextTurn();
  pendingList.resolve(entries);
  await nextTurn();
  assert.deepEqual(calls.slice(beforeSwitch), [{ command: 'native_blob_list', projectId }]);
  assert.match(host.textContent, /No registered datasets in this project/);
  assert.equal(host.querySelector('[data-edition-action^="dataset:"]'), null);
});
