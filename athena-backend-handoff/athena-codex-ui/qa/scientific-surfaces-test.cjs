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

function setup() {
  const { document, window } = parseHTML('<html><body><main></main></body></html>');
  const context = vm.createContext({ window, document, TextDecoder });
  for (const file of ['surfaces-contract.js', 'engineering-renderers.js', 'surface-csv-viewer.js', 'surface-signal-viewer.js']) {
    vm.runInContext(fs.readFileSync(path.join(__dirname, '../ui', file), 'utf8'), context, { filename: file });
  }
  return { window, contract: window.AthenaSurfaceContract, host: document.querySelector('main') };
}

function fixture(contract, bytes, signal) {
  const entry = {
    dataset_id: signal ? signal.modality + '-recording' : 'observations',
    version: 3,
    blob: {
      project_id: project, sha256: createHash('sha256').update(bytes).digest('hex'),
      size_bytes: bytes.length, version: 1, media_type: signal ? 'application/octet-stream' : 'text/csv'
    }
  };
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
