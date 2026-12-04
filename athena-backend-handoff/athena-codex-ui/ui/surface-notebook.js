/* Renderer for a project-scoped notebook tab. The host owns the local kernel and editions. */
(() => {
  'use strict';
  const positive = v => Number.isSafeInteger(v) && v > 0;
  const named = v => typeof v === 'string' && !!v.trim();
  const digest = v => typeof v === 'string' && /^[a-f0-9]{64}$/.test(v);
  function check(ok, message) { if (!ok) throw new Error(message); }
  function element(tag, text) {
    const node = document.createElement(tag);
    if (text != null) node.textContent = String(text);
    return node;
  }

  function python(source) {
    const pre = element('pre');
    pre.className = 'ac-cell-source';
    const pattern = /#[^\n]*|"(?:\\.|[^"\\\n])*"|'(?:\\.|[^'\\\n])*'|\b(?:def|return|class|import|from|as|for|in|if|else|elif|while|with|try|except|True|False|None|and|or|not|print|range|len)\b|\b\d+(?:\.\d+)?\b/g;
    let end = 0;
    for (const match of source.matchAll(pattern)) {
      pre.append(document.createTextNode(source.slice(end, match.index)));
      const word = match[0], span = element('span',word);
      span.className = 'ac-token-' + (word[0] === '#' ? 'comment' : /^["']/.test(word) ? 'string' : /^\d/.test(word) ? 'number' : 'keyword');
      pre.append(span);
      end = match.index + word.length;
    }
    pre.append(document.createTextNode(source.slice(end)));
    return pre;
  }

  function outputNode(o) {
    if (o.kind === 'image_png_base64') {
      check(digest(o.sha256) && typeof o.data === 'string' && o.data.startsWith('iVBORw0KGgo'),
        'Invalid PNG artifact.');
      const image = element('img');
      image.src = 'data:image/png;base64,' + o.data;
      image.alt = 'Matplotlib figure';
      image.dataset.sha256 = o.sha256;
      return image;
    }
    if (o.kind === 'table_json') {
      const table = element('table');
      const header = element('tr');
      for (const label of ['Index', ...o.table.columns]) header.append(element('th', label));
      const head = element('thead'), body = element('tbody');
      head.append(header);
      o.table.data.forEach((row, i) => {
        const tr = element('tr');
        tr.append(element('th', o.table.index[i]));
        for (const value of row) tr.append(element('td', value == null ? 'null' : value));
        body.append(tr);
      });
      table.append(head, body);
      return table;
    }
    if (o.kind === 'error') return element('pre', o.traceback?.join('') || o.name + ': ' + o.message);
    check(o.kind === 'text', 'Unknown cell output.');
    const pre = element('pre', o.text);
    pre.dataset.stream = o.stream;
    return pre;
  }

  function mount(host, context) {
    const resource = context.resource || context;
    const projectId = context.projectId, bridge = resource.kernel || context.kernel;
    let doc, pin, edition, selected, patch, busy = false, running = false, stopping = false, closed = false;
    const lifetime = new AbortController();
    const scoped = () => !closed && !context.signal?.aborted &&
      (!context.getProjectId || context.getProjectId() === projectId);
    const ensure = () => check(scoped(), 'Notebook is outside the active project.');
    const cell = () => edition.cells.find(c => c.cell_id === selected);
    function accept(next, initial = false) {
      ensure();
      const n = next?.document, p = next?.notebookRef;
      check(named(projectId) && n?.project_id === projectId && p?.projectId === projectId &&
        n.schema_version === 1 && named(n.notebook_id) && n.notebook_id === p.notebookId &&
        positive(n.version) && n.version === p.version && digest(p.sha256) &&
        (initial || (n.notebook_id === doc.notebook_id && n.version > doc.version)), 'Invalid notebook edition.');
      let previous = 0;
      for (const v of [...n.history, n]) {
        check(positive(v.version) && v.version > previous, 'Invalid notebook history.');
        previous = v.version;
        const ids = new Set();
        for (const c of v.cells) {
          check(named(c.cell_id) && !ids.has(c.cell_id) && positive(c.cell_version) &&
            ['markdown', 'code'].includes(c.kind) && typeof c.source === 'string', 'Invalid notebook cell.');
          ids.add(c.cell_id);
        }
        for (const ref of [...v.dataset_refs, ...v.cells.flatMap(c => c.artifact_refs)]) {
          check(ref.projectId === projectId && digest(ref.sha256), 'Foreign or invalid notebook artifact.');
        }
      }
      doc = n;
      pin = p;
      edition = doc;
      if (!cell()) selected = doc.cells[0]?.cell_id;
    }
    accept(resource, true);
    const controls = element('div'), cells = element('div'), preview = element('div');
    const status = element('p');
    status.setAttribute('role', 'status');
    const history = element('select');
    history.setAttribute('aria-label', 'Notebook version history');
    function report(e) { if (scoped()) status.textContent = e.message || String(e); }
    function button(label, action, parent = controls) {
      const b = element('button', label);
      b.type = 'button';
      b.onclick = () => Promise.resolve().then(action).catch(report);
      parent.append(b);
      return b;
    }
    const extra = element('div'), add = element('div');
    extra.className = 'ac-notebook-history';
    controls.className = 'ac-cell-toolbar';
    controls.setAttribute('role','toolbar');
    controls.setAttribute('aria-label','Cell execution');
    cells.className = 'ac-notebook-cells';
    add.className = 'ac-add-cells';
    let writing = null;
    function icon(b, name, label, keep = false) {
      const i = element('i');
      i.dataset.lucide = name;
      i.setAttribute('aria-hidden','true');
      b.replaceChildren(i);
      if (keep) b.append(document.createTextNode(label));
      b.setAttribute('aria-label',label);
      b.title = label;
      window.lucide?.createIcons({root:b,attrs:{'aria-hidden':'true'}});
      return b;
    }
    const runCell = button('Run Cell', () => run([selected]));
    const runAll = button('Run All', () => run(edition.cells.filter(c => c.kind === 'code').map(c => c.cell_id)));
    const stop = button('Interrupt', async () => {
      ensure();
      if (!running || stopping) return;
      stopping = true;
      buttons();
      await bridge.interrupt(request());
    });
    const reset = button('Restart', () => operation(async () => {
      await bridge.restart(request());
      ensure();
      status.textContent = 'Kernel restarted. Execution count reset.';
    }));
    const agent = button('Request code patch', () => operation(async () => {
      const req = request(cell());
      const proposed = await bridge.proposePatch(req);
      ensure();
      showPatch(proposed);
    }));
    icon(runCell,'play','Run Cell');
    icon(runAll,'list-video','Run All',true);
    icon(stop,'square','Interrupt');
    icon(reset,'rotate-ccw','Restart');
    extra.append(agent,history);
    const restore = bridge?.restore && button('Restore version', async () => {
      ensure();
      if (busy || edition === doc) return;
      busy = true;
      buttons();
      try {
        accept(await bridge.restore(request(), edition.version));
        clearPatch();
        render();
      } finally { busy = false; if (scoped()) buttons(); }
    });
    if (restore) extra.append(restore);
    if (bridge?.addCell) {
      for (const kind of ['code','markdown']) {
        const label = kind === 'code' ? 'Code' : 'Markdown';
        icon(button(label, () => operation(async () => {
          await saveDraft();
          accept(await bridge.addCell(request(), kind));
          selected = doc.cells.at(-1).cell_id;
          writing = {id:selected, source:''};
          render();
          cells.querySelector('textarea')?.focus();
        }), add), 'plus', label, true);
      }
    }
    host.replaceChildren(controls, status, cells, add, extra, preview);

    function request(c) {
      ensure();
      return { projectId, notebookId: doc.notebook_id, version: doc.version, sha256: pin.sha256,
        pin, cellId: c?.cell_id, cellVersion: c?.cell_version, signal: lifetime.signal };
    }
    function buttons() {
      const live = scoped() && edition === doc && !busy;
      runCell.disabled = !live || !bridge?.executeCell || cell()?.kind !== 'code';
      runAll.disabled = !live || !bridge?.executeCell || !edition.cells.some(c => c.kind === 'code');
      stop.disabled = !running || stopping || !bridge?.interrupt;
      reset.disabled = !live || !bridge?.restart;
      agent.disabled = !live || !bridge?.proposePatch || !bridge?.applyPatch || cell()?.kind !== 'code';
      history.disabled = busy || Boolean(writing);
      for (const control of add.children) control.disabled = !live;
      for (const control of cells.querySelectorAll('textarea,.ac-cell-edit')) control.disabled = !live;
      if (restore) restore.disabled = !scoped() || busy || edition === doc;
    }
    function select(id) {
      ensure();
      selected = id;
      const c = cell();
      check(c, 'Unknown notebook cell.');
      const selection = { projectId, artifactId: pin.notebookId, artifactVersion: pin.version, sha256: pin.sha256,
        sourceKind: 'engineering_artifact', provenance: { projectId, sourceKind: 'notebook_cell',
          sourceId: JSON.stringify([doc.notebook_id, edition.version, c.cell_id, c.cell_version]),
          digest: pin.sha256 } };
      const checked = window.AthenaWorkspaceShell?.validateSelection?.(selection, projectId) || selection;
      context.setSelection?.(checked);
      for (const node of cells.children) node.setAttribute('aria-current', String(node.dataset.cellId === id));
      buttons();
      return checked;
    }
    function render() {
      ensure();
      history.replaceChildren();
      for (const v of [doc, ...doc.history.slice().reverse()]) {
        const opt = element('option', 'Version ' + v.version);
        opt.value = String(v.version);
        opt.selected = v.version === edition.version;
        history.append(opt);
      }
      cells.replaceChildren();
      for (const c of edition.cells) {
        const section = element('section');
        section.dataset.cellId = c.cell_id;
        const count = c.execution_count ?? ' ';
        const title = c.kind === 'code' ? 'Code [' + count + ']' : 'Markdown';
        section.className = 'ac-science-cell';
        const gutter = element('div'), content = element('div');
        gutter.className = 'ac-cell-gutter'; content.className = 'ac-cell-content';
        const pick = button(title, () => select(c.cell_id), gutter);
        pick.textContent = c.kind === 'code' ? '[' + count + ']' : 'Md';
        pick.setAttribute('aria-label',title); pick.title = title;
        if (c.kind === 'code' && bridge?.executeCell && edition === doc) {
          const play = button('Run cell', () => { select(c.cell_id); return run([c.cell_id]); }, gutter);
          icon(play,'circle-play','Run this cell'); play.disabled = busy;
        }
        function edit() {
          if (busy || edition !== doc || !bridge?.saveCell) return;
          if (writing && writing.id !== c.cell_id) { status.textContent = 'Save or cancel the current cell edit first.'; return; }
          select(c.cell_id); writing = {id:c.cell_id, source:c.source};
          render(); cells.querySelector('textarea')?.focus();
        }
        if (writing?.id === c.cell_id) {
          const editor = element('textarea');
          editor.setAttribute('aria-label', 'Edit ' + c.kind + ' cell');
          editor.spellcheck = false; editor.rows = Math.max(3, Math.min(24,writing.source.split('\n').length));
          editor.value = writing.source;
          editor.oninput = () => { writing.source = editor.value; };
          editor.onkeydown = event => {
            if ((event.ctrlKey || event.metaKey) && event.key === 'Enter') { event.preventDefault(); save.click(); }
            if (event.key === 'Escape') { event.preventDefault(); cancel.click(); }
          };
          content.append(editor);
          const save = button('Save cell', () => operation(async () => { await saveDraft(); render(); }),content);
          const cancel = button('Cancel edit', () => { writing = null; render(); },content);
        } else {
          const source = c.kind === 'code' ? python(c.source) : element('div',c.source);
          if (c.kind === 'markdown' && window.AthenaMarkdown) source.innerHTML = window.AthenaMarkdown.render(c.source);
          source.ondblclick = edit;
          content.append(source);
          if (bridge?.saveCell && edition === doc) {
            const editButton = icon(button('Edit cell',edit,content),'pencil','Edit cell');
            editButton.className = 'ac-cell-edit';
          }
        }
        for (const [index, output] of c.outputs.entries()) {
          const result = element('div'); result.className = 'ac-cell-output';
          result.append(outputNode(output));
          result.onclick = event => {
            if (event.target.closest('button')) return;
            select(c.cell_id);
            context.setSelection?.({projectId, artifactId:pin.notebookId, artifactVersion:pin.version,
              sha256:pin.sha256, sourceKind:'engineering_artifact', provenance:{projectId, sourceKind:'notebook_output',
                sourceId:JSON.stringify([doc.notebook_id,edition.version,c.cell_id,c.cell_version,index]),digest:pin.sha256}});
          };
          if (bridge?.publishArtifact && edition === doc) {
            const name = 'Publish output ' + (index + 1);
            icon(button(name, () => operation(() => bridge.publishArtifact(request(c), index, output)), result),'upload',name);
          }
          content.append(result);
        }
        section.append(gutter, content);
        cells.append(section);
      }
      if (!cell()) selected = edition.cells[0]?.cell_id;
      if (cell()) select(selected);
      buttons();
    }
    history.onchange = () => {
      ensure();
      if (busy) return;
      edition = [doc, ...doc.history].find(v => v.version === Number(history.value)) || doc;
      clearPatch();
      render();
    };
    async function operation(action) {
      ensure();
      if (busy || edition !== doc) return;
      busy = true;
      status.textContent = '';
      buttons();
      try { await action(); }
      finally { busy = false; if (scoped()) buttons(); }
    }
    async function saveDraft() {
      if (!writing) return;
      const target = doc.cells.find(c => c.cell_id === writing.id);
      check(target, 'The edited cell is no longer available.');
      if (target.source !== writing.source) accept(await bridge.saveCell(request(target),writing.source));
      writing = null;
    }
    function run(ids) {
      return operation(async () => {
        await saveDraft();
        clearPatch();
        running = true;
        stopping = false;
        buttons();
        try {
          for (const id of ids) {
            ensure();
            const c = doc.cells.find(c => c.cell_id === id);
            check(c?.kind === 'code', 'Select a code cell.');
            const section = Array.from(cells.children).find(node => node.dataset.cellId === id);
            const stream = element('pre');
            section.querySelector('.ac-cell-content').append(stream);
            let listening = true;
            let next;
            try {
              next = await bridge.executeCell(request(c), (channel, text) => {
                if (listening && scoped() && !stopping) {
                  const chunk = element('span', text);
                  chunk.dataset.stream = channel;
                  stream.append(chunk);
                }
              });
            } finally { listening = false; }
            ensure();
            accept(next);
            render();
            if (stopping || doc.cells.find(c => c.cell_id === id)?.outputs.some(o => o.kind === 'error')) break;
          }
        } finally { running = false; stopping = false; }
      });
    }

    function clearPatch() { patch = null; preview.replaceChildren(); }
    function showPatch(proposal) {
      ensure();
      const c = cell();
      check(edition === doc && proposal?.projectId === projectId && proposal.notebookId === doc.notebook_id &&
        proposal.version === doc.version && proposal.cellId === c?.cell_id && c.kind === 'code' &&
        proposal.cellVersion === c.cell_version && typeof proposal.source === 'string', 'Stale or foreign code patch.');
      patch = { ...proposal };
      preview.replaceChildren(element('h4', 'Current code'), element('pre', c.source),
        element('h4', 'Proposed code'), element('pre', patch.source));
      button('Apply patch', () => operation(async () => {
        const target = doc.cells.find(c => c.cell_id === patch?.cellId);
        check(target && patch.version === doc.version && target.cell_version === patch.cellVersion, 'Stale code patch.');
        accept(await bridge.applyPatch({ ...request(target), source: patch.source }));
        clearPatch();
        render();
      }), preview);
      button('Discard patch', clearPatch, preview);
    }

    function destroy() {
      if (closed) return;
      closed = true;
      lifetime.abort();
      context.signal?.removeEventListener('abort', destroy);
      host.replaceChildren();
    }
    context.signal?.addEventListener('abort', destroy, { once: true });
    render();
    return { destroy, select, previewPatch: p => { check(!busy, 'Notebook is busy.'); showPatch(p); } };
  }
  window.AthenaNotebookSurface = Object.freeze({ mount, outputNode });
})();
