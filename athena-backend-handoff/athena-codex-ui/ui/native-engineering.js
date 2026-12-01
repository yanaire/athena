/* Native Engineering SDK UI bridge:
 * Connects fixed engineering operations (`engineering_run`) and the full PR #45
 * Engineering SDK IPCs (`engineering_catalog`, `engineering_configure`,
 * `engineering_status`, `engineering_submit`, `engineering_chat`) to the desktop shell. */
(() => {
  'use strict';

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

    let catalogCache = [];
    let selectedPluginId = '';
    let selectedToolId = '';

    async function loadCatalog() {
      sdkBox.replaceChildren(node('p', 'Loading registered engineering plugins…', 'art-mini-meta'));
      try {
        const plugins = await invoke('engineering_catalog', { projectId: scope.projectId, sessionId: scope.sessionId, query: null });
        catalogCache = Array.isArray(plugins) ? plugins : [];
        renderSdkCatalog();
      } catch (err) {
        sdkBox.replaceChildren(node('p', failure(err), 'art-empty-note'));
      }
    }

    function renderSdkCatalog() {
      sdkBox.replaceChildren();
      if (!catalogCache.length) {
        sdkBox.append(node('p', 'No Engineering SDK plugins reported by this host.', 'art-empty-note'));
        return;
      }
      const list = node('ul', null, 'ac-native-edition-list');
      for (const info of catalogCache) {
        const manifest = info.manifest;
        const item = node('li');
        const head = node('strong', manifest.name + ' · v' + manifest.plugin.version + ' (' + info.state + ')');
        const desc = node('p', [manifest.category, manifest.runtime, info.diagnostic].filter(Boolean).join(' · '), 'art-mini-meta');
        const row = node('div', null, 'ac-native-edition-actions');
        const enabled = Boolean(info.policy?.enabled);
        const toggle = node('button', enabled ? 'Disable plugin' : 'Enable plugin', 'ac-text-button cursor-interaction');
        toggle.type = 'button';
        toggle.disabled = info.state === 'unsupported';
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
            await loadCatalog();
          } catch (err) {
            status.textContent = failure(err);
          }
        });
        row.append(toggle);
        for (const tool of (manifest.tools || []).slice(0, 3)) {
          const pick = node('button', tool.id, 'ac-text-button cursor-interaction');
          pick.type = 'button';
          pick.disabled = info.state === 'unsupported';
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
      const label = node('label', 'Tool parameters (JSON) · ' + (tool?.description || selectedToolId));
      label.append(paramTextarea);
      fields.append(label);
    }

    function render() {
      fields.replaceChildren();
      sdkBox.replaceChildren();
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

    openEditor('Engineering workspace', [picker, sdkBox, fields, status], 'Review and run', async () => {
      if (picker.value === 'sdk_catalog') {
        if (!selectedPluginId || !selectedToolId) {
          status.textContent = 'Select a registered plugin tool above before running.';
          return false;
        }
        let parameters;
        try { parameters = JSON.parse(paramTextarea.value || '{}'); }
        catch (_) { status.textContent = 'Parameters must be valid JSON.'; return false; }
        try {
          const result = await submitTool({
            invoke,
            projectId: scope.projectId,
            sessionId: scope.sessionId,
            pluginId: selectedPluginId,
            toolId: selectedToolId,
            parameters
          });
          status.textContent = result.status === 'completed'
            ? 'Completed · ' + (result.files || []).map(f => f.name + ' · v' + f.version).join(', ')
            : 'Execution ' + result.status + (result.errorCode ? ' (' + result.errorCode + ')' : '');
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
