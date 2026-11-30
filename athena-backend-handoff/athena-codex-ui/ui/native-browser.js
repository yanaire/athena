/* The native Browser view reads pinned project references and asks the OS to navigate. */
(() => {
  'use strict';
  const editionArgs = edition => ({ name: edition.name, version: edition.version, sha256: edition.sha256 });
  const element = (tag, text, className) => {
    const node = document.createElement(tag);
    if (text) node.textContent = text;
    if (className) node.className = className;
    return node;
  };

  function mount(host, { invoke, failure, icons, currentProject, onClose, onSave }) {
    let scope = null, dispatching = false;
    const surfaces = window.AthenaSurfaces.mount(host, { researchBrowser: true, icons, onClose });
    const slot = () => host.querySelector('[data-acs-references]');
    const setStatus = text => { host.querySelector('[data-acs-browser-status]').textContent = text; };
    const current = requested => requested && requested === scope && requested.projectId === currentProject();
    surfaces.setRuntimeMode(true);
    surfaces.setWebAddressOpener(address => dispatch({ kind: 'typed', address }));

    async function dispatch(target) {
      const requested = scope;
      if (!current(requested) || dispatching) return;
      dispatching = true;
      setStatus('Waiting for confirmation…');
      try {
        const confirmed = await invoke('browser_open', { projectId: requested.projectId, target });
        if (current(requested)) setStatus(confirmed === true ? 'Opened in system browser.' : 'Opening cancelled.');
      } catch (error) {
        if (current(requested)) setStatus(failure(error));
      } finally { dispatching = false; }
    }

    async function load(edition, requested) {
      const controls = element('section');
      const title = element('h3', edition.name + ' · v' + edition.version);
      const list = element('ul', '', 'ac-native-edition-list');
      const status = element('p', 'Loading saved references…', 'art-mini-meta');
      status.setAttribute('role', 'status');
      const save = element('button', 'Save metadata edition…', 'acs-text-button cursor-interaction');
      save.type = 'button';
      save.addEventListener('click', async event => {
        if (!event.isTrusted || !current(requested)) return;
        save.disabled = true;
        try {
          const saved = await onSave(requested.projectId, edition);
          if (current(requested)) setStatus(saved ? 'Metadata edition saved.' : 'Save cancelled.');
        }
        catch (error) { if (current(requested)) setStatus(failure(error)); }
        finally { save.disabled = false; }
      });
      controls.append(title, save, status, list);
      slot().append(controls);
      try {
        const references = await invoke('browser_references', { projectId: requested.projectId, ...editionArgs(edition) });
        if (!current(requested)) return;
        if (!Array.isArray(references) || references.length > 20 || !references.every((record, index) =>
          record?.index === index && typeof record.title === 'string' && (record.year === null || Number.isSafeInteger(record.year)) &&
          Array.isArray(record.authors) && record.authors.every(name => typeof name === 'string') &&
          (record.doi === null || typeof record.doi === 'string') && (record.address === null || typeof record.address === 'string'))) {
          throw new Error('The desktop engine returned invalid saved references.');
        }
        status.textContent = references.length ? '' : 'No references saved in this edition.';
        for (const record of references) {
          const row = element('li');
          row.append(element('strong', record.title || 'Untitled record'));
          if (record.authors.length) row.append(element('p', record.authors.join(', '), 'art-mini-meta'));
          const metadata = [record.year, record.doi ? 'DOI ' + record.doi : null].filter(value => value != null).join(' · ');
          if (metadata) row.append(element('p', metadata, 'art-mini-meta'));
          if (record.address) {
            row.append(element('p', record.address, 'art-mini-meta'));
            const open = element('button', 'Open reference…', 'acs-text-button cursor-interaction');
            open.type = 'button';
            open.setAttribute('aria-label', 'Open reference ' + record.title);
            open.addEventListener('click', event => {
              if (event.isTrusted && current(requested)) void dispatch({ kind: 'saved', ...editionArgs(edition), index: record.index });
            });
            row.append(open);
          } else row.append(element('p', 'No supported public reference address.', 'art-mini-meta'));
          list.append(row);
        }
      } catch (error) { if (current(requested)) status.textContent = failure(error); }
    }

    return Object.freeze({
      show(projectId, edition) {
        scope = { projectId };
        surfaces.open('browser');
        if (edition) void load(edition, scope);
      },
      hide() { scope = null; },
      clear() {
        scope = null;
        surfaces.clearAddress();
        slot()?.replaceChildren();
        if (host.querySelector('[data-acs-browser-status]')) setStatus('');
      },
    });
  }
  window.AthenaNativeBrowser = Object.freeze({ mount });
})();
