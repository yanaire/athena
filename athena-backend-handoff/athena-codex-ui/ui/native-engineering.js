/* Native Engineering SDK UI bridge:
 * Connects fixed engineering operations (`engineering_run`) and the full PR #45
 * Engineering SDK IPCs (`engineering_catalog`, `engineering_configure`,
 * `engineering_status`, `engineering_submit`, `engineering_chat`) to the desktop shell. */
(() => {
  'use strict';

  const stateLabels = new Map([
    ['Installed', 'Installed'], ['NotInstalled', 'Not installed'], ['Unsupported', 'Unsupported'],
    ['Verified', 'Verified'], ['PermissionRequired', 'Permission required'], ['Running', 'Running'],
    ['Completed', 'Completed'], ['Failed', 'Failed'], ['Cancelled', 'Cancelled']
  ]);

  function badge(node, state) {
    const pill = node('span', stateLabels.get(state), 'art-status-pill');
    pill.dataset.state = state;
    return pill;
  }

  function executionRow(node, run) {
    const item = node('li');
    const invocation = run.request?.invocation;
    item.append(node('strong', [invocation?.plugin?.id, invocation?.toolId].filter(Boolean).join(' / ') || run.executionId));
    if (stateLabels.has(run.state)) item.append(' ', badge(node, run.state));
    item.append(node('p', [run.executionId, run.status, run.errorCode].filter(Boolean).join(' · '), 'art-mini-meta'));
    const receipt = run.executionReceipt;
    if (receipt) {
      const details = node('details');
      details.append(node('summary', 'Execution receipt · ' + receipt.platform + ' · ' + receipt.duration_ms + ' ms'));
      const evidence = node('pre', JSON.stringify(receipt, null, 2));
      evidence.style.whiteSpace = 'pre-wrap';
      evidence.style.overflowWrap = 'anywhere';
      details.append(evidence);
      item.append(details);
    } else {
      item.append(node('p', 'No execution receipt recorded.', 'art-mini-meta'));
    }
    return item;
  }

  function idempotencyKey(pluginId, toolId) {
    const suffix = typeof crypto?.randomUUID === 'function'
      ? crypto.randomUUID()
      : Date.now().toString(36) + '-' + Math.random().toString(36).slice(2, 10);
    return 'ui-' + pluginId + '-' + toolId + '-' + suffix;
  }

  /**
   * Lists persisted Engineering SDK executions for the active project/session.
   * Returns an empty array if the host does not advertise/implement engineering_status.
   */
  async function listStatus({ invoke, projectId, sessionId }) {
    if (!invoke || !projectId || !sessionId) return [];
    try {
      const rows = await invoke('engineering_status', { projectId, sessionId });
      return Array.isArray(rows) ? rows : [];
    } catch (_) {
      return [];
    }
  }

  /**
   * Submits a structured, provenance-pinned Engineering SDK tool invocation
   * through the Rust Permission Broker (`native_engineering_submit`).
   * Never overwrites existing publications; generates a fresh idempotencyKey.
   */
  async function submitTool({ invoke, projectId, sessionId, pluginId, toolId, parameters, inputs = [], timeoutMs = null }) {
    const catalog = await invoke('engineering_catalog', { projectId, sessionId, query: pluginId });
    const entry = Array.isArray(catalog) ? catalog.find(p => p?.manifest?.plugin?.id === pluginId) : null;
    if (!entry?.manifest?.plugin) {
      throw new Error('Engineering plugin "' + pluginId + '" is not registered on this host.');
    }
    if (entry.state === 'unsupported') {
      throw new Error(entry.diagnostic || ('Plugin "' + pluginId + '" is unsupported on this platform.'));
    }
    const invocation = {
      idempotencyKey: idempotencyKey(pluginId, toolId),
      plugin: entry.manifest.plugin,
      toolId,
      parameters: parameters && typeof parameters === 'object' ? parameters : {},
      inputs: Array.isArray(inputs) ? inputs : [],
      timeoutMs: Number.isSafeInteger(timeoutMs) ? timeoutMs : null
    };
    return invoke('engineering_submit', { projectId, sessionId, invocation });
  }

  function open({ invoke, getContext, openEditor, node, failure, onCommitted, onOpenSurface }) {
    const scope = getContext();
    if (!scope.capabilities?.engineeringRuns || !scope.projectId || !scope.sessionId) return;

    const picker = node('select');
    picker.append(
      new Option('FreeCAD · block with through-hole', 'freecad_block'),
      new Option('ngspice · RC low-pass filter', 'rc_low_pass'),
      new Option('Engineering SDK · Registered plugins & tools', 'sdk_catalog')
    );
    picker.setAttribute('aria-label', 'Engineering operation');

    const fields = node('div');
    const sdkBox = node('div');
    const status = node('p');
    status.setAttribute('role', 'status');

    const definitions = {
      freecad_block: [['length', 'Length (mm)', 40], ['width', 'Width (mm)', 25], ['height', 'Height (mm)', 10], ['diameter', 'Through-hole diameter (mm)', 6]],
      rc_low_pass: [['resistanceOhms', 'Resistance (Ω)', 1000], ['capacitanceFarads', 'Capacitance (F)', 0.000001], ['frequencyHz', 'Frequency (Hz)', 159.154943]]
    };

    let executions = [];
    const platformBox = node('section');
    const historyBox = node('section');
    let selectedPluginId = '';
    let selectedToolId = '';
    let inputSelector = null;
    let inputEditions = [];

    async function loadCatalog() {
      selectedPluginId = selectedToolId = '';
      inputSelector = null;
      fields.replaceChildren();
      const loading = node('p', 'Loading tools and checking the host…', 'art-mini-meta');
      sdkBox.replaceChildren(loading);
      platformBox.replaceChildren();
      historyBox.replaceChildren();
      const context = { projectId: scope.projectId, sessionId: scope.sessionId };
      const [catalog, report] = await Promise.allSettled([
        invoke('engineering_catalog', { ...context, query: null }),
        invoke('engineering_status', { ...context, platformDetails: true })
      ]);
      if (!sdkBox.contains(loading)) return;
      const details = report.value;
      const unsupported = new Map();
      if (Array.isArray(details?.tools)) {
        const matrix = details.supportMatrix;
        platformBox.append(node('h3', ['Host tools', matrix?.host, matrix?.architecture].filter(Boolean).join(' · ')));
        const list = node('ul', null, 'ac-native-edition-list');
        for (const tool of details.tools) {
          const item = node('li');
          item.append(node('strong', tool.name));
          for (const state of tool.states) {
            if (stateLabels.has(state)) item.append(' ', badge(node, state));
          }
          if (tool.states.includes('Unsupported') && tool.pluginId) unsupported.set(tool.pluginId, tool.diagnostic);
          item.append(node('p', tool.diagnostic, 'art-mini-meta'));
          list.append(item);
        }
        platformBox.append(list);
      } else {
        platformBox.append(node('p', report.status === 'rejected'
          ? 'Host tool status unavailable. ' + failure(report.reason)
          : 'This host did not report platform tool status.', 'art-empty-note'));
      }
      executions = Array.isArray(details) ? details : (Array.isArray(details?.executions) ? details.executions : []);
      renderHistory();
      if (catalog.status === 'rejected') {
        sdkBox.replaceChildren(node('p', failure(catalog.reason), 'art-empty-note'));
      } else {
        renderSdkCatalog(catalog.value, unsupported);
      }
    }

    function renderHistory() {
      historyBox.replaceChildren();
      if (!executions.length) return;
      const list = node('ul', null, 'ac-native-edition-list');
      for (const run of executions) list.append(executionRow(node, run));
      historyBox.append(node('h3', 'Session executions'), list);
    }

    function renderSdkCatalog(plugins, unsupported) {
      sdkBox.replaceChildren();
      if (!Array.isArray(plugins) || !plugins.length) {
        sdkBox.append(node('p', 'No Engineering SDK plugins reported by this host.', 'art-empty-note'));
        return;
      }
      const list = node('ul', null, 'ac-native-edition-list');
      for (const info of plugins) {
        const manifest = info.manifest;
        const item = node('li');
        const blocked = info.state === 'unsupported' || unsupported.has(manifest.plugin.id);
        const head = node('strong', manifest.name + ' · v' + manifest.plugin.version);
        if (blocked) head.append(' ', badge(node, 'Unsupported'));
        else head.append(' (' + info.state + ')');
        const diagnostic = unsupported.get(manifest.plugin.id) || info.diagnostic;
        const desc = node('p', [manifest.category, manifest.runtime, diagnostic].filter(Boolean).join(' · '), 'art-mini-meta');
        const row = node('div', null, 'ac-native-edition-actions');
        const enabled = Boolean(info.policy?.enabled);
        const toggle = node('button', enabled ? 'Disable plugin' : 'Enable plugin', 'ac-text-button cursor-interaction');
        toggle.type = 'button';
        toggle.disabled = blocked;
        toggle.addEventListener('click', async () => {
          status.textContent = (enabled ? 'Disabling ' : 'Enabling ') + manifest.name + '…';
          try {
            await invoke('engineering_configure', {
              projectId: scope.projectId,
              sessionId: scope.sessionId,
              plugin: manifest.plugin,
              revision: info.policy?.revision ?? 0,
              enabled: !enabled
            });
            status.textContent = manifest.name + (enabled ? ' disabled.' : ' enabled for this project.');
            if (sdkBox.contains(toggle)) await loadCatalog();
          } catch (err) {
            status.textContent = failure(err);
          }
        });
        row.append(toggle);
        for (const tool of manifest.tools || []) {
          const pick = node('button', tool.id, 'ac-text-button cursor-interaction');
          pick.type = 'button';
          pick.disabled = blocked;
          pick.addEventListener('click', () => {
            selectedPluginId = manifest.plugin.id;
            selectedToolId = tool.id;
            status.textContent = 'Selected ' + selectedPluginId + '/' + selectedToolId + ' — adjust JSON parameters below and submit.';
            renderParamEditor(tool);
          });
          row.append(pick);
        }
        item.append(head, desc, row);
        list.append(item);
      }
      sdkBox.append(list);
    }

    const paramTextarea = node('textarea');
    paramTextarea.rows = 4;
    paramTextarea.style.width = '100%';
    paramTextarea.setAttribute('aria-label', 'Engineering tool JSON parameters');
    paramTextarea.value = '{}';

    function renderParamEditor(tool) {
      fields.replaceChildren();
      inputSelector = null;
      inputEditions = [];
      const label = node('label', 'Tool parameters (JSON) · ' + (tool?.description || selectedToolId));
      label.append(paramTextarea);
      fields.append(label);
      if (!tool.inputMediaType) return;

      const select = node('select');
      select.setAttribute('aria-label', 'Published input edition');
      inputSelector = select;
      const inputLabel = node('label', 'Published input (' + tool.inputMediaType + ')');
      inputLabel.append(select);
      const previous = node('button', 'Previous inputs', 'ac-text-button cursor-interaction');
      const next = node('button', 'Next inputs', 'ac-text-button cursor-interaction');
      previous.type = next.type = 'button';
      fields.append(inputLabel, previous, next);
      let after = null, nextAfter = null;
      const history = [];

      async function loadPage(cursor) {
        inputEditions = [];
        select.replaceChildren(new Option('Loading published inputs…', ''));
        select.disabled = previous.disabled = next.disabled = true;
        try {
          const page = await invoke('publication_list', { projectId: scope.projectId, after: cursor });
          if (inputSelector !== select) return;
          const entries = Array.isArray(page?.editions) ? page.editions : [];
          inputEditions = entries.filter(edition => edition.media_type === tool.inputMediaType
            && window.AthenaNativeResults.validEdition(edition, scope.projectId));
          select.replaceChildren(new Option(inputEditions.length ? 'Select a published edition' : 'No matching editions on this page', ''));
          for (const [index, edition] of inputEditions.entries()) {
            select.append(new Option(edition.name + ' · v' + edition.version + ' · ' + edition.sha256.slice(0, 12), String(index)));
          }
          after = cursor;
          nextAfter = page?.nextAfter ?? null;
          select.disabled = inputEditions.length === 0;
          previous.disabled = history.length === 0;
          next.disabled = nextAfter === null;
        } catch (error) {
          if (inputSelector === select) {
            select.replaceChildren(new Option('Could not load published inputs', ''));
            status.textContent = failure(error);
          }
        }
      }

      previous.addEventListener('click', () => void loadPage(history.pop()));
      next.addEventListener('click', () => {
        history.push(after);
        void loadPage(nextAfter);
      });
      void loadPage(null);
    }

    function render() {
      selectedPluginId = selectedToolId = '';
      inputSelector = null;
      inputEditions = [];
      fields.replaceChildren();
      sdkBox.replaceChildren();
      platformBox.replaceChildren();
      historyBox.replaceChildren();
      if (picker.value === 'sdk_catalog') {
        void loadCatalog();
        return;
      }
      for (const [key, caption, initial] of definitions[picker.value]) {
        const label = node('label', caption);
        const input = node('input');
        input.type = 'number';
        input.step = 'any';
        input.required = true;
        input.name = key;
        input.value = String(initial);
        label.append(input);
        fields.append(label);
      }
    }

    picker.addEventListener('change', render);
    render();

    openEditor('Engineering workspace', [picker, platformBox, sdkBox, fields, status, historyBox], 'Review and run', async () => {
      if (picker.value === 'sdk_catalog') {
        if (!selectedPluginId || !selectedToolId) {
          status.textContent = 'Select a registered plugin tool above before running.';
          return false;
        }
        let parameters;
        try { parameters = JSON.parse(paramTextarea.value || '{}'); }
        catch (_) { status.textContent = 'Parameters must be valid JSON.'; return false; }
        const inputs = [];
        if (inputSelector) {
          const edition = inputSelector.value ? inputEditions[Number(inputSelector.value)] : null;
          if (!edition) {
            status.textContent = 'Select a published input edition before running.';
            return false;
          }
          inputs.push({ name: edition.name, version: edition.version, sha256: edition.sha256 });
        }
        try {
          const result = await submitTool({
            invoke,
            projectId: scope.projectId,
            sessionId: scope.sessionId,
            pluginId: selectedPluginId,
            toolId: selectedToolId,
            parameters,
            inputs
          });
          status.textContent = result.status === 'completed'
            ? 'Completed · ' + (result.files || []).map(f => f.name + ' · v' + f.version).join(', ')
            : 'Execution ' + result.status + (result.errorCode ? ' (' + result.errorCode + ')' : '');
          if (picker.value === 'sdk_catalog') {
            executions = [result, ...executions.filter(run => run.executionId !== result.executionId)];
            renderHistory();
          }
          onCommitted?.();
          if (result.status === 'completed' && result.surfaces?.length && onOpenSurface) {
            onOpenSurface(result.surfaces[0], result);
          }
          return result.status === 'completed';
        } catch (error) {
          status.textContent = failure(error);
          return false;
        }
      }

      const operation = { kind: picker.value };
      for (const input of fields.querySelectorAll('input')) {
        if (!input.reportValidity()) return false;
        operation[input.name] = input.valueAsNumber;
      }
      try {
        const published = await invoke('engineering_run', { projectId: scope.projectId, sessionId: scope.sessionId, operation });
        if (!Array.isArray(published?.files) || !published.files.length || !published.files.every(pin => window.AthenaNativeResults.validEdition(pin, scope.projectId))) throw new Error('Invalid engineering publication');
        status.textContent = published.files.map(file => file.name + ' · v' + file.version).join(', ');
        onCommitted?.();
        return true;
      } catch (error) {
        status.textContent = failure(error);
        return false;
      }
    }, false, true);
  }

  window.AthenaNativeEngineering = Object.freeze({ open, submitTool, listStatus });
})();
