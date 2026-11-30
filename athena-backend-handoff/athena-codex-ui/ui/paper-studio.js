/* Expand the existing revision controls only after selecting a confirmed document edition. */
(() => {
  'use strict';
  function mount(host, options = {}) {
    if (!host) return null;
    let scope = options.getSnapshot?.() || {}, selected = null, expanded = false, signature = '';
    const element = (tag,text) => { const node = document.createElement(tag); if (text != null) node.textContent = text; return node; };
    const container = element('section'), title = element('h3','Manuscript Progress');
    const status = element('p'), button = element('button'), layout = element('div');
    const sources = element('aside'), manuscript = element('section'), review = element('aside');
    const positions = [];
    container.className = 'aps-studio'; layout.className = 'aps-three-pane';
    button.dataset.apsAction = 'toggle-studio';
    button.className = 'aps-studio-toggle cursor-interaction'; button.type = 'button';
    const header = element('div'); header.className = 'aps-head';
    header.append(title,button); layout.append(sources,manuscript,review); container.append(header,status,layout);
    host.replaceChildren(container);

    function move(selector, pane) {
      const node = host.closest('#ac-view-manuscript')?.querySelector(selector);
      if (!node) return false;
      const mark = document.createComment('manuscript control');
      node.before(mark); positions.push([mark,node]); pane.append(node);
      return true;
    }
    function assemble() {
      sources.replaceChildren(element('h3','Sources'));
      for (const item of (selected.evidence || [])) {
        if (typeof item?.sourceId === 'string' && item.version != null)
          sources.append(element('p',item.sourceId + ' · v' + item.version));
      }
      if (sources.childElementCount === 1) sources.append(element('p','No sources linked to this revision.'));
      manuscript.replaceChildren(element('h3',selected.title || 'Manuscript'));
      move('.ac-document-toolbar',manuscript);
      if (!move('#ac-document',manuscript)) manuscript.append(element('pre',selected.text));
      move('#ac-editor-label',manuscript); move('#ac-document-editor',manuscript);
      review.replaceChildren(element('h3','Review'));
      if (selected.review?.status) review.append(element('p',selected.review.status.replaceAll('_',' ')));
      move('#ac-document-revisions',review); move('[data-action="export-manuscript"]',review);
    }
    function render() {
      container.hidden = !selected; layout.hidden = !expanded; button.disabled = !selected;
      button.setAttribute('aria-expanded', String(expanded));
      button.textContent = expanded ? 'Close Manuscript Editor' : 'Open Manuscript Editor';
      status.textContent = selected ? selected.title + ' · Revision ' + selected.version : '';
    }
    function setStudioExpanded(next) {
      const value = Boolean(next && selected);
      if (expanded !== value) {
        expanded = value;
        if (expanded) assemble();
        else for (const [mark,node] of positions.splice(0)) mark.replaceWith(node);
        options.onStudioToggle?.(expanded);
      }
      render();
    }
    function selectEdition(item) {
      const edition = item?.projectId && item.projectId === scope.projectId && item.sessionId && item.sessionId === scope.sessionId &&
        item.documentId && item.version ? item : null;
      const key = edition ? JSON.stringify([edition.projectId,edition.sessionId,edition.documentId,edition.version]) : '';
      if (key !== signature) { setStudioExpanded(false); signature = key; }
      selected = edition;
      render();
    }
    button.onclick = () => setStudioExpanded(!expanded);
    render();
    return Object.freeze({
      selectEdition,
      update(value) {
        const previous = scope; scope = value || {};
        if (previous.projectId !== scope.projectId || previous.sessionId !== scope.sessionId) selectEdition(null);
      },
      setStudioExpanded, isStudioExpanded: () => expanded,
      destroy() { selectEdition(null); host.replaceChildren(); }
    });
  }
  window.AthenaPaperStudio = Object.freeze({mount});
})();
