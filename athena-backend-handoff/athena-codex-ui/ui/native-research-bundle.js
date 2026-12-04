/* Project Explorer controls for the desktop research bundle commands. */
(() => {
  'use strict';
  const embed = 'redistributable_embed';
  const reference = 'non_redistributable_digest_ref';
  const digest = value => typeof value === 'string' && /^[0-9a-f]{64}$/.test(value);

  function element(tag, text) {
    const node = document.createElement(tag);
    if (text != null) node.textContent = text;
    return node;
  }

  function field(parent, caption, node) {
    const label = element('label', caption);
    label.append(node);
    parent.append(label);
    return node;
  }

  function option(select, value, caption, selected) {
    const item = element('option', caption);
    item.value = value;
    item.selected = selected;
    select.append(item);
    return item;
  }

  function readMetrics(text) {
    const metrics = JSON.parse(text);
    if (!metrics || typeof metrics !== 'object' || Array.isArray(metrics) ||
        !Object.values(metrics).every(Number.isFinite)) throw new Error('Enter a JSON object of numeric metrics.');
    return metrics;
  }

  function mount(host, { projectId, projectName, signal, invoke, openImportedProject }) {
    const panel = element('details');
    panel.append(element('summary', 'Research bundle'));
    const controls = element('fieldset');
    const status = element('output');
    status.setAttribute('role', 'status');
    panel.append(controls, status);
    host.append(panel);
    let busy = false, reviewedExport, approvedPreview, imported;
    let readChoices = [];
    const actions = new Map();

    function refresh() {
      controls.disabled = busy;
      for (const [name, button] of actions) {
        button.disabled = busy || (name === 'export' && !reviewedExport) ||
          (name === 'approve' && !approvedPreview) || (name === 'reopen' && !imported);
      }
    }
    function action(name, caption, run, parent = controls) {
      const button = element('button', caption);
      button.type = 'button';
      button.dataset.bundleAction = name;
      actions.set(name, button);
      parent.append(button);
      button.onclick = async () => {
        if (signal.aborted || busy || button.disabled) return;
        busy = true;
        refresh();
        status.textContent = '';
        try {
          await run();
        } catch (error) {
          if (!signal.aborted) status.textContent = error?.message || 'Research bundle request failed.';
        } finally {
          busy = false;
          if (!signal.aborted) refresh();
        }
      };
      return button;
    }

    async function call(name, args = {}) {
      const result = await invoke('native_bundle_' + name, { projectId, ...args });
      if (signal.aborted || (result != null && result.projectId !== projectId)) {
        throw new Error('The bundle belongs to a different project.');
      }
      return result;
    }

    function showPreview(view, p, importing) {
      if (!p || (importing ? !digest(p.bundleSha256) : p.targetProjectId !== projectId) ||
          !p.targetProjectId || typeof p.conflict !== 'boolean' || p.secretScan !== 'clear') {
        throw new Error('Invalid bundle preview.');
      }
      const rows = Object.entries(p.entries);
      if (rows.some(([, e]) => e.artifact.projectId !== p.targetProjectId || !digest(e.artifact.sha256))) {
        throw new Error('Invalid project or digest in bundle preview.');
      }
      view.replaceChildren(element('p', (importing ? 'Incoming project' : projectName || 'Current project') + ' · ' + p.artifactCount + ' artifacts · ' +
        p.notebookCount + ' notebooks · ' + p.receiptCount + ' receipts · ' + p.totalBytes + ' embedded bytes'));
      if (importing) view.append(element('p', 'Bundle SHA-256 ' + p.bundleSha256));
      for (const [name, value] of Object.entries(p.expectedMetrics)) {
        view.append(element('p', 'Expected metric ' + name + ' · ' + value));
      }
      const choices = [];
      for (const [path, { artifact: a, kind }] of rows) {
        const row = element('fieldset');
        row.append(element('legend', a.artifactId + ' · v' + a.version),
          element('code', a.sha256), element('span', ' · ' + a.sizeBytes + ' bytes'));
        view.append(row);
        if (kind.type !== 'dataset') continue;
        if (importing) {
          const access = p.datasetAccess[path];
          if (access !== 'archive_only' && access !== 'external_reference') throw new Error('Unknown dataset availability.');
          row.append(element('p', kind.license + ' · ' + (access === 'archive_only' ?
            'Embedded in archive. Restore into the dataset registry after import.' :
            'Digest only. Acquire separately · ' + kind.policy.acquisition)));
        } else {
          choices.push(editDataset(row, a, kind, p.inheritedPolicies[path], p.redistributionLicenses));
        }
      }
      return choices;
    }

    function editDataset(row, a, kind, inherited, licenses) {
      const license = field(row, 'Dataset license', element('input'));
      license.value = kind.license;
      license.readOnly = !!inherited;
      const mode = field(row, 'Dataset inclusion', element('select'));
      option(mode, reference, 'Digest only', kind.policy.mode === reference);
      const embedded = option(mode, embed, 'Embed dataset bytes', kind.policy.mode === embed);
      const acquisition = field(row, 'Public acquisition instructions', element('input'));
      acquisition.value = kind.policy.acquisition || 'Request access from the dataset custodian.';
      function sync() {
        embedded.disabled = inherited ? inherited.mode === reference : !licenses.includes(license.value.trim());
        if (embedded.disabled && mode.value === embed) mode.value = reference;
        acquisition.disabled = mode.value === embed;
      }
      function edited() {
        reviewedExport = null;
        sync();
        refresh();
      }
      license.oninput = acquisition.oninput = mode.onchange = edited;
      sync();
      return () => ({ datasetId: a.artifactId, version: a.version, sha256: a.sha256, license: license.value.trim(),
        policy: mode.value === embed ? { mode: embed } : { mode: reference, acquisition: acquisition.value.trim() } });
    }

    const exportView = element('section');
    const expected = field(controls, 'Expected metrics (JSON)', element('textarea'));
    expected.value = '{}';
    expected.oninput = () => {
      reviewedExport = null;
      refresh();
    };
    action('export-preview', 'Preview export', async () => {
      reviewedExport = null;
      const options = { datasets: readChoices.map(read => read()) };
      const metrics = readMetrics(expected.value);
      if (Object.keys(metrics).length) options.expectedMetrics = metrics;
      const p = await call('export_preview', { options });
      readChoices = showPreview(exportView, p, false);
      reviewedExport = { ...options, datasets: readChoices.map(read => read()) };
    });
    controls.append(exportView);
    action('export', 'Export bundle', async () => {
      const options = reviewedExport;
      reviewedExport = null;
      const result = await call('export', { options });
      status.textContent = 'Exported to ' + result.path;
    });

    const importView = element('section');
    action('import-preview', 'Choose bundle to preview', async () => {
      approvedPreview = imported = null;
      importView.replaceChildren();
      const p = await call('import_preview');
      if (p == null) return;
      showPreview(importView, p, true);
      if (p.conflict) {
        status.textContent = 'A project with this ID already exists. Import is blocked.';
      } else {
        approvedPreview = { targetProjectId: p.targetProjectId, approval: { bundleSha256: p.bundleSha256 } };
      }
    });
    controls.append(importView);
    action('approve', 'Approve this digest and import', async () => {
      const args = approvedPreview;
      approvedPreview = null;
      const result = await call('import_atomic', args);
      if (result?.importedProjectId !== args.targetProjectId) throw new Error('Unexpected imported project.');
      imported = result.importedProjectId;
      const datasets = Object.values(result.datasetAccess);
      const archived = datasets.filter(access => access === 'archive_only').length;
      const referenced = datasets.filter(access => access === 'external_reference').length;
      status.textContent = 'Imported ' + imported + (archived ? ' · ' + archived + ' archive-only dataset editions' : '') +
        (referenced ? ' · ' + referenced + ' dataset references to acquire separately' : '');
    });
    action('reopen', 'Open imported project in Workspace', () => openImportedProject(imported));

    const metrics = field(controls, 'Observed metrics (JSON)', element('textarea'));
    metrics.value = '{}';
    const auditView = element('section');
    const editionsView = element('section');
    const datasetView = element('section');
    const editionInputs = new Map();
    const auditButton = action('audit', 'Inspect imported inputs and outputs', async () => {
      const observed = readMetrics(metrics.value);
      const editions = Object.create(null);
      for (const [path, input] of editionInputs) {
        if (input.value === '') continue;
        const version = Number(input.value);
        if (!Number.isSafeInteger(version) || version < 1) throw new Error('Enter a positive whole edition number.');
        editions[path] = version;
      }
      const { audit, expectedArtifacts, datasets } = await call('verify_reproduction', { metrics: observed, editions, tolerance: null });
      auditButton.textContent = 'Compare outputs';
      for (const name of actions.keys()) {
        if (name.startsWith('restore:')) actions.delete(name);
      }
      datasetView.replaceChildren();
      for (const [path, { artifact, access }] of Object.entries(datasets)) {
        const row = element('fieldset');
        row.append(element('legend', artifact.artifactId + ' · v' + artifact.version));
        const availability = element('p', {
          archive_only: 'Available in the bundle archive.',
          registered: 'Available in the dataset registry.',
          registry_conflict: 'This dataset edition conflicts with the registry.',
          external_reference: 'Digest only. Acquire this dataset separately.'
        }[access]);
        row.append(availability);
        if (access === 'archive_only') {
          action('restore:' + path, 'Restore into dataset registry', async () => {
            const { dataset } = await call('restore_dataset', { entry: path });
            if (dataset.dataset_id !== artifact.artifactId || dataset.version !== artifact.version ||
                dataset.blob.project_id !== projectId || dataset.blob.sha256 !== artifact.sha256) {
              throw new Error('Unexpected restored dataset edition.');
            }
            availability.textContent = 'Available in the dataset registry.';
            actions.get('restore:' + path).remove();
            actions.delete('restore:' + path);
            status.textContent = 'Dataset restored';
          }, row);
        }
        datasetView.append(row);
      }
      if (editionInputs.size === 0 && Object.keys(expectedArtifacts).length) {
        editionsView.append(element('p', 'Publish each rerun output under its original name, then enter its new edition number.'));
        for (const [path, artifact] of Object.entries(expectedArtifacts)) {
          const input = element('input');
          input.type = 'number';
          input.min = artifact.version + 1;
          input.step = 1;
          field(editionsView, artifact.artifactId + ' (imported v' + artifact.version + ')', input);
          editionInputs.set(path, input);
        }
      }
      auditView.replaceChildren(element('p', audit.passed ? 'Supplied observations match' : 'Missing or different observations'));
      for (const [name, check] of Object.entries(audit.metrics)) {
        auditView.append(element('p', 'Metric ' + name + ' · ' + (check.passed ? 'Passed' : 'Failed') +
          ' · expected ' + check.expected + ' · observed ' + (check.actual ?? 'missing')));
      }
      for (const [path, check] of Object.entries(audit.artifacts)) {
        const artifact = expectedArtifacts[path];
        const edition = editions[path];
        const result = edition == null ? ' · New edition required' : ' vs v' + edition + ' · ' +
          (check.passed ? 'Passed' : 'Failed') + ' · expected ' + check.expected + ' · observed ' + check.actual;
        auditView.append(element('p', artifact.artifactId + ' v' + artifact.version + result));
      }
    });
    controls.append(datasetView, editionsView, auditView);
    refresh();
    signal.addEventListener('abort', () => panel.remove(), { once: true });
  }

  window.AthenaNativeResearchBundle = Object.freeze({ mount });
})();
