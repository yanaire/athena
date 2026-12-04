/* Project-bound adapter for AthenaNotebookSurface and the desktop notebook service. */
(() => {
  'use strict';

  function connect({ projectId, workspace, getProjectId = () => workspace.getLayout().workspace.projectId,
    signal, invoke = window.__TAURI__.core.invoke, listen = window.__TAURI__.event.listen }) {
    const active = tabSignal => !signal?.aborted && !tabSignal?.aborted && getProjectId() === projectId;
    function check(tabSignal) {
      if (!projectId || !active(tabSignal)) throw new Error('Notebook is outside the active project.');
    }
    async function call(command, args, tabSignal) {
      check(tabSignal);
      const result = await invoke('native_notebook_' + command, { ...args, projectId });
      check(tabSignal);
      return result;
    }
    function checkPin(pin, id) {
      if (pin?.projectId !== projectId || !pin.notebookId || (id != null && pin.notebookId !== id) ||
          !Number.isSafeInteger(pin.version) || pin.version < 1 || !/^[a-f0-9]{64}$/.test(pin.sha256)) {
        throw new Error('Invalid notebook reference from the desktop.');
      }
    }
    function checkEdition(edition, id) {
      const pin = edition?.notebookRef, doc = edition?.document;
      checkPin(pin, id);
      if (doc?.project_id !== projectId || doc.notebook_id !== pin.notebookId || doc.version !== pin.version) {
        throw new Error('Invalid notebook edition from the desktop.');
      }
      return edition;
    }
    async function list() {
      const pins = await call('list', {});
      for (const pin of pins) checkPin(pin);
      return pins;
    }
    const open = async (notebookId, tabSignal) =>
      checkEdition(await call('open', { notebookId }, tabSignal), notebookId);
    async function create(cells, notebookId) {
      return checkEdition(await call('create', { cells, notebookId }), notebookId);
    }
    async function importIpynb(file, notebookId, tabSignal) {
      check(tabSignal);
      if (file?.size > 32 * 1024 * 1024) throw new Error('Notebook exceeds 32 MiB.');
      const ipynb = typeof file === 'string' ? file : await file.text();
      return checkEdition(await call('import_ipynb', { notebookId, ipynb }, tabSignal), notebookId);
    }
    const exportIpynb = (notebookId, tabSignal) => call('export_ipynb', { notebookId }, tabSignal);
    function openTab(edition) {
      check();
      const { notebookRef } = checkEdition(edition);
      return workspace.openTab({ projectId, kind: 'plugin_surface', title: notebookRef.notebookId,
        resourceRef: 'notebook/' + notebookRef.notebookId, notebookRef });
    }
    async function executeCell(req, onText) {
      const { projectId: project, notebookId, cellId, cellVersion, pin, timeoutMs, signal: tabSignal } = req;
      check(tabSignal);
      if (project !== projectId || pin.projectId !== projectId || pin.notebookId !== notebookId) {
        throw new Error('Foreign notebook execution.');
      }
      const requestId = window.crypto.randomUUID();
      let listening = true;
      const unlisten = await listen('athena-notebook-stream', ({ payload: chunk }) => {
        if (listening && active(tabSignal) && chunk?.projectId === projectId && chunk.notebookId === notebookId &&
            chunk.cellId === cellId && chunk.requestId === requestId && typeof chunk.text === 'string' &&
            ['stdout', 'stderr', 'result'].includes(chunk.stream)) onText(chunk.stream, chunk.text);
      }, { target: { kind: 'WebviewWindow', label: 'native' } });
      function stop() {
        if (!listening) return;
        listening = false;
        unlisten();
      }
      try {
        signal?.addEventListener('abort', stop, { once: true });
        tabSignal?.addEventListener('abort', stop, { once: true });
        const edition = await call('execute_cell', { notebookId,
          cell: { pin, cellId, cellVersion, requestId, timeoutMs } }, tabSignal);
        return checkEdition(edition, notebookId);
      } finally {
        stop();
        signal?.removeEventListener('abort', stop);
        tabSignal?.removeEventListener('abort', stop);
      }
    }
    const kernels = tabSignal => call('kernels', {}, tabSignal);
    const start = (notebookId, grant, tabSignal) => call('kernel_start', { notebookId, grant }, tabSignal);
    const interrupt = (notebookId, tabSignal) => call('interrupt', { notebookId }, tabSignal);
    const restart = (notebookId, tabSignal) => call('restart', { notebookId }, tabSignal);
    const shutdown = (notebookId, tabSignal) => call('shutdown', { notebookId }, tabSignal);
    const variables = (notebookId, tabSignal) => call('variables', { notebookId }, tabSignal);
    const history = async (notebookId, restore, tabSignal) =>
      checkEdition(await call('history', { notebookId, restore }, tabSignal), notebookId);

    async function publishArtifact(req, outputIndex, output) {
      const { notebookId, cellId, pin, signal: tabSignal } = req;
      checkPin(pin, notebookId);
      const receipt = await call('publish_artifact', { notebookId,
        artifact: { pin, cellId, outputIndex, sha256: output.sha256 } }, tabSignal);
      if (receipt?.project !== projectId || receipt.sha256 !== output.sha256 ||
          !receipt.name || !Number.isSafeInteger(receipt.version) || receipt.version < 1) {
        throw new Error('Invalid notebook publication receipt.');
      }
      workspace.openTab({ projectId, kind: 'engineering_artifact', title: receipt.name,
        resourceRef: JSON.stringify([receipt.name, receipt.version, receipt.sha256]), receipt, output });
      return receipt;
    }
    function mountArtifact(host, { projectId: project, resource, signal: tabSignal }) {
      check(tabSignal);
      if (project !== projectId || resource.receipt?.project !== project ||
          resource.receipt.sha256 !== resource.output?.sha256) throw new Error('Invalid notebook publication.');
      host.replaceChildren(window.AthenaNotebookSurface.outputNode(resource.output));
      return { destroy: () => host.replaceChildren() };
    }

    async function mount(host, context) {
      const { resource, signal: tabSignal } = context;
      if (context.projectId !== projectId || resource.projectId !== projectId) throw new Error('Foreign notebook tab.');
      checkPin(resource.notebookRef);
      const id = resource.notebookRef.notebookId;
      const edition = await open(id, tabSignal);
      const kernel = { executeCell, publishArtifact, interrupt: req => interrupt(id, req.signal),
        restart: req => restart(id, req.signal), restore: (req, version) => history(id, { pin: req.pin, version }, req.signal),
        async saveCell(req, source) {
          if (req.projectId !== projectId || req.notebookId !== id) throw new Error('Foreign notebook edit.');
          checkPin(req.pin, id);
          const { pin, cellId, cellVersion, signal } = req;
          return checkEdition(await call('save_cell', { notebookId: id, cell: { pin, cellId, cellVersion, source } }, signal), id);
        },
        async addCell(req, kind) {
          if (req.projectId !== projectId || req.notebookId !== id) throw new Error('Foreign notebook edit.');
          checkPin(req.pin, id);
          return checkEdition(await call('add_cell', { notebookId: id, pin: req.pin, kind }, req.signal), id);
        }
      };
      const bar = document.createElement('div'), body = document.createElement('div');
      host.classList.add('ac-notebook');
      const kernelMenu = document.createElement('details'), more = document.createElement('details');
      function disclosure(details, label) {
        const title = document.createElement('summary');
        title.textContent = label;
        title.title = label;
        details.className = 'ac-notebook-menu';
        details.append(title);
        return title;
      }
      const kernelTitle = disclosure(kernelMenu, 'Select kernel');
      const toolsTitle = disclosure(more, 'Notebook tools');
      const pop = document.createElement('div'), tools = document.createElement('div');
      kernelMenu.append(pop); more.append(tools);
      const status = document.createElement('output');
      status.setAttribute('role', 'status');
      function action(label, fn, parent = tools) {
        const b = document.createElement('button');
        b.type = 'button';
        b.textContent = label;
        b.onclick = async () => {
          if (b.disabled || !active(tabSignal)) return;
          b.disabled = true;
          try { await fn(); }
          catch (err) { if (active(tabSignal)) status.textContent = err?.message || String(err); }
          finally { b.disabled = false; }
        };
        parent.append(b);
      }
      const choices = document.createElement('select');
      choices.setAttribute('aria-label', 'Local Python interpreter');
      async function discover() {
        const found = await kernels(tabSignal);
        choices.replaceChildren();
        for (const k of found.filter(k => k.trustBoundary === 'local_host_python')) {
          const opt = document.createElement('option');
          opt.value = k.kernelId;
          opt.textContent = k.executablePath;
          opt.title = k.executablePath;
          choices.append(opt);
        }
        status.textContent = choices.children.length ? '' : 'No local Python interpreter available.';
      }
      action('Find kernels', discover, pop);
      pop.append(choices);
      action('Start local Python', async () => {
        if (!choices.value) throw new Error('Find and select a local Python interpreter.');
        const env = await start(id, { kernelId: choices.value, trustBoundary: 'local_host_python',
          approveLocalHost: true, seed: 1729 }, tabSignal);
        kernelTitle.textContent = 'Python ' + env.python_version;
        kernelTitle.dataset.ready = 'true';
        kernelMenu.open = false;
        status.textContent = 'Python ' + env.python_version + ' started.';
      }, pop);
      action('Variables', async () => {
        const items = await variables(id, tabSignal);
        status.textContent = items.map(v => v.name + ' · ' + v.type_name + ' · ' + v.summary).join('\n') || 'No variables.';
      });
      action('Shut down kernel', async () => {
        await shutdown(id, tabSignal);
        kernelTitle.textContent = 'Select kernel';
        delete kernelTitle.dataset.ready;
        status.textContent = 'Kernel shut down.';
      });
      const datasetChoices = document.createElement('select');
      datasetChoices.setAttribute('aria-label', 'Registered dataset edition');
      let datasets = [];
      action('Find datasets', async () => {
        check(tabSignal);
        const entries = await invoke('native_blob_list', { projectId });
        check(tabSignal);
        datasets = entries.filter(entry => entry.blob?.project_id === projectId &&
          /^[A-Za-z0-9_-]{1,128}$/.test(entry.dataset_id) &&
          Number.isSafeInteger(entry.version) && entry.version > 0 && /^[a-f0-9]{64}$/.test(entry.blob.sha256));
        datasetChoices.replaceChildren();
        for (const [index, entry] of datasets.entries()) {
          const option = document.createElement('option');
          option.value = String(index);
          option.textContent = entry.dataset_id + ' · v' + entry.version + ' · ' + entry.blob.sha256.slice(0, 12);
          datasetChoices.append(option);
        }
        status.textContent = datasets.length ? '' : 'No registered datasets in this project.';
      });
      tools.append(datasetChoices);
      action('Attach dataset', async () => {
        const entry = datasets[datasetChoices.value];
        if (!entry) throw new Error('Find and select a registered dataset edition.');
        const { notebookRef: pin } = await open(id, tabSignal);
        const input = { pin, datasetId: entry.dataset_id, version: entry.version, sha256: entry.blob.sha256 };
        const attached = await call('attach_dataset', { notebookId: id, input }, tabSignal);
        if (attached?.projectId !== projectId || attached.notebookId !== id ||
            attached.datasetId !== input.datasetId || attached.version !== input.version ||
            attached.sha256 !== input.sha256 || !/^inputs\/dataset-[A-Za-z0-9_-]+-v[1-9]\d*\.(csv|nii|bin)$/.test(attached.relativePath)) {
          throw new Error('Invalid notebook dataset attachment.');
        }
        status.textContent = 'Read-only input available at ' + attached.relativePath;
      });
      const picker = document.createElement('input');
      picker.type = 'file';
      picker.accept = '.ipynb';
      picker.hidden = true;
      picker.onchange = async () => {
        const file = picker.files?.[0];
        picker.value = '';
        if (!file) return;
        try { openTab(await importIpynb(file, undefined, tabSignal)); }
        catch (err) { if (active(tabSignal)) status.textContent = err?.message || String(err); }
      };
      tools.append(picker);
      action('Import .ipynb', () => picker.click());
      action('Export .ipynb', async () => {
        const file = await exportIpynb(id, tabSignal);
        const url = URL.createObjectURL(new Blob([JSON.stringify(file)], { type: 'application/x-ipynb+json' }));
        const link = document.createElement('a');
        link.download = id + '.ipynb';
        link.href = url;
        try { link.click(); } finally { setTimeout(() => URL.revokeObjectURL(url), 0); }
      });
      bar.className = 'ac-kernel-tools';
      bar.append(kernelMenu, more);
      status.className = 'ac-kernel-status';
      const heading = document.createElement('h1');
      heading.className = 'ac-notebook-heading';
      heading.textContent = context.tab?.title || resource.title || 'Notebook';
      host.replaceChildren(bar, status, heading, body);
      const surface = window.AthenaNotebookSurface.mount(body, { ...context, getProjectId, resource: { ...edition, kernel } });
      const toolbar = body.querySelector('.ac-cell-toolbar');
      if (toolbar) bar.prepend(toolbar);
      const historyTools = body.querySelector('.ac-notebook-history');
      if (historyTools) tools.append(historyTools);
      toolsTitle.setAttribute('aria-label', 'Notebook tools');
      return { ...surface, destroy() { surface.destroy(); host.replaceChildren(); } };
    }
    return Object.freeze({ create, open, list, importIpynb, exportIpynb, openTab, mount,
      kernels, start, executeCell, interrupt, restart, shutdown, variables, history, publishArtifact, mountArtifact });
  }

  window.AthenaNativeNotebook = Object.freeze({ connect });
})();
