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

  function mount(host, { projectId, signal, invoke, openImportedProject }) {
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
    function action(name, caption, run) {
      const button = element('button', caption);
      button.type = 'button';
      button.dataset.bundleAction = name;
      actions.set(name, button);
      controls.append(button);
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
      view.replaceChildren(element('p', p.targetProjectId + ' · ' + p.artifactCount + ' artifacts · ' +
        p.notebookCount + ' notebooks · ' + p.receiptCount + ' receipts · ' + p.totalBytes + ' embedded bytes'));
      if (importing) view.append(element('p', 'Bundle SHA-256 ' + p.bundleSha256));
      const choices = [];
      for (const [path, { artifact: a, kind }] of rows) {
        const row = element('fieldset');
        row.append(element('legend', a.artifactId + ' · v' + a.version),
          element('code', a.sha256), element('span', ' · ' + a.sizeBytes + ' bytes'));
        view.append(row);
        if (kind.type !== 'dataset') continue;
        if (importing) {
          row.append(element('p', kind.license + ' · ' + (kind.policy.mode === embed ? 'Embedded' :
            'Digest only · ' + kind.policy.acquisition)));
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
    action('export-preview', 'Preview export', async () => {
      reviewedExport = null;
      const options = { datasets: readChoices.map(read => read()) };
      const p = await call('export_preview', { options });
      readChoices = showPreview(exportView, p, false);
      reviewedExport = { datasets: readChoices.map(read => read()) };
    });
    controls.append(exportView);
    action('export', 'Export project.athena', async () => {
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
      status.textContent = 'Imported ' + imported;
    });
    action('reopen', 'Open imported project in Workspace', () => openImportedProject(imported));

    const metrics = field(controls, 'Observed reproduction metrics (JSON)', element('textarea'));
    metrics.value = '{}';
    const auditView = element('section');
    action('audit', 'Verify reproduction', async () => {
      auditView.replaceChildren();
      const observed = JSON.parse(metrics.value);
      if (!observed || typeof observed !== 'object' || Array.isArray(observed) ||
          !Object.values(observed).every(Number.isFinite)) throw new Error('Enter a JSON object of numeric metrics.');
      const { audit } = await call('verify_reproduction', { metrics: observed, tolerance: null });
      auditView.append(element('p', audit.passed ? 'Reproduction passed' : 'Reproduction failed'));
      for (const [group, checks] of [['Metric', audit.metrics], ['Artifact', audit.artifacts]]) {
        for (const [name, check] of Object.entries(checks)) {
          auditView.append(element('p', group + ' ' + name + ' · ' + (check.passed ? 'Passed' : 'Failed') +
            ' · expected ' + check.expected + ' · observed ' + (check.actual ?? 'missing')));
        }
      }
    });
    controls.append(auditView);
    refresh();
    signal.addEventListener('abort', () => panel.remove(), { once: true });
  }

  window.AthenaNativeResearchBundle = Object.freeze({ mount });
})();
