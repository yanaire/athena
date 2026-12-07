/* Published editions returned by the desktop host. A tool receipt does not supply an edition. */
(() => {
  'use strict';
  const validCursor = cursor => typeof cursor?.name === 'string' && cursor.name.length > 0 &&
    Number.isSafeInteger(cursor.version) && cursor.version > 0;
  const validEdition = (entry, projectId) => validCursor(entry) && entry.project === projectId &&
    typeof entry.media_type === 'string' && typeof entry.sha256 === 'string' && /^[a-f0-9]{64}$/.test(entry.sha256) &&
    Number.isSafeInteger(entry.size) && entry.size >= 0;
  const discoveryEdition = entry => entry.media_type === 'application/json' &&
    /^discovery-(?:arxiv|crossref|europe-pmc|openalex|pubmed|semantic-scholar|unpaywall)\.json$/.test(entry.name);
  const citationStatuses = new Map([['metadata_match', 'Metadata match'], ['partial_metadata_match', 'Partial metadata match'],
    ['metadata_difference', 'Metadata differences'], ['not_found_at_crossref', 'DOI not found at Crossref']]);
  const citationStatus = key => citationStatuses.get(key);
  function mount(host, { invoke, invokeBlob, sendToBot, failure, onBrowse, onMeasurements, onCommitted, onEntriesLoaded, onOpenSurfaceTab, onAskBot, onRerun, onEngineeringSubmit, surfaceStore, onDatasetRegistered, getContext = () => ({}) }) {
    const container = document.createElement('div');
    container.className = 'art-inspector-scroll ac-native-publications';
    let active = false, state = null;
    let pdfView, datasets, activeSurfaceHandle = null;
    function clearSurface() {
      if (!activeSurfaceHandle) return;
      try { activeSurfaceHandle.destroy(); } catch (_) { /* ignore */ }
      activeSurfaceHandle = null;
    }
    function clearPdf() {
      if (!pdfView) return;
      pdfView.dispose?.();
      pdfView = null;
    }
    function binaryPreview(edition) {
      const pdf = edition.media_type === 'application/pdf';
      const key = JSON.stringify(editionArgs(edition));
      if (pdfView?.key === key) return pdfView.node;
      clearPdf();
      const view = { key, node: element('div', pdf ? 'Loading verified PDF…' : 'Loading verified figure…') };
      pdfView = view;
      (async () => {
        const payload = await invoke(pdf ? 'publication_pdf' : 'publication_figure', editionArgs(edition));
        if (view !== pdfView) return;
        // WebView transports may deliver binary IPC as an ArrayBuffer or a byte list.
        const bytes = payload instanceof ArrayBuffer || ArrayBuffer.isView(payload) || Array.isArray(payload)
          ? new Uint8Array(payload) : null;
        if (!bytes || bytes.length !== edition.size || bytes.length > 8 * 1024 * 1024) throw new Error('Invalid PDF edition');
        const hash = new Uint8Array(await crypto.subtle.digest('SHA-256',bytes));
        const digest = Array.from(hash, byte => byte.toString(16).padStart(2,'0')).join('');
        if (view !== pdfView) return;
        if (digest !== edition.sha256) throw new Error('Invalid PDF content digest');
        if (!pdf) {
          // Image context disables SVG scripting and document navigation. Render
          // the pinned bytes as an image resource, never as inline SVG markup.
          const reader = new FileReader();
          view.dispose = () => { if (reader.readyState === FileReader.LOADING) reader.abort(); };
          reader.onload = () => {
            if (view !== pdfView) return;
            const img = element('img');
            img.alt = edition.name + ' · edition ' + edition.version;
            img.style.maxWidth = '100%';
            img.src = reader.result;
            img.onerror = () => { view.node.textContent = 'Figure preview unavailable. Save this edition to open the original file.'; };
            view.node.replaceChildren(img);
          };
          reader.onerror = () => { if (view === pdfView) view.node.textContent = 'Figure preview unavailable.'; };
          reader.readAsDataURL(new Blob([bytes], { type: edition.media_type }));
          return;
        }
        const renderer = await import(new URL('./native-assets/pdf-viewer.mjs', document.baseURI).href);
        if (view === pdfView) view.dispose = renderer.mountPdf(view.node, bytes);
      })().catch(() => {
        if (view === pdfView) view.node.textContent = (pdf ? 'PDF' : 'Figure') + ' preview unavailable. Save this edition to open the original file.';
      });
      return view.node;
    }
    const element = (tag, label, className) => {
      const node = document.createElement(tag);
      if (label != null) node.textContent = label;
      if (className) node.className = className;
      return node;
    };
    const control = (name, key, action, disabled = false) => {
      const button = element('button', name, 'ac-text-button cursor-interaction');
      button.type = 'button';
      button.dataset.editionAction = key;
      button.disabled = disabled;
      button.addEventListener('click', action);
      return button;
    };
    const editionKey = edition => edition.name + '@' + edition.version;
    const editionArgs = edition => ({ projectId: edition.project, name: edition.name, version: edition.version, sha256: edition.sha256 });
    const shortEditionName = name => String(name || '')
      .replace(/^study-[a-f0-9]{16,64}-(?:live-\d+-)?/i, '')
      .replace(/^literature-page-[a-f0-9]{16,64}\.json$/i, 'literature-search-page.json');
    const editionTitle = edition => shortEditionName(edition.name) + ' · v' + edition.version;

    function mountDatasets(scope) {
      const { projectId, sessionId } = scope, C = window.AthenaSurfaceContract;
      const node = element('section'), heading = element('header', null, 'art-inspector-head');
      const rows = element('ul', null, 'ac-native-edition-list'), editor = element('div'), detail = element('div');
      const listStatus = element('p', '', 'art-mini-meta'), status = element('p', '', 'art-mini-meta');
      listStatus.setAttribute('role', 'status');
      status.setAttribute('role', 'status');
      let closed = false, listRequest = 0, handle, selected;
      const current = () => {
        const context = getContext();
        return !closed && active && state === scope && context.projectId === projectId && (context.sessionId || null) === sessionId;
      };
      const detectedFormat = blob => ({ 'text/csv': 'csv', 'application/x-nifti': 'nifti' })[blob.media_type];
      const viewers = { csv: 'large_csv', signal: 'biomedical_signal', nifti: 'nifti_2d' };
      const artifact = (entry, format) => C.createArtifactRef(entry, projectId, viewers[format.kind],
        format.kind === 'signal' ? { ...format, encoding: 'float32le-interleaved' } : null);

      function openDataset(ref) {
        if (!current()) return;
        handle?.destroy();
        selected = ref;
        const getProjectId = () => current() && selected === ref ? projectId : null;
        const forward = sessionId && sendToBot ? (pin, selection) => {
          if (getProjectId() && pin === ref) sendToBot(ref, selection);
        } : null;
        const host = element('div', null, 'ac-native-surface-detail');
        detail.replaceChildren(element('h3', ref.name + ' · v' + ref.version), host);
        const options = { artifactRef: ref, view: 'results', getProjectId, invoke: invokeBlob,
          store: surfaceStore, usePyramid: true, onAskBot: forward, onRerun: forward };
        if (ref.viewer === 'large_csv') handle = window.AthenaCsvViewer.mount(host, options);
        else if (ref.viewer === 'biomedical_signal') handle = window.AthenaSignalViewer.mount(host, options);
        else if (ref.viewer === 'nifti_2d') handle = window.AthenaNiftiViewer.mount(host, options);
      }

      // A raw recording has no channel order or clock in its bytes. Collect them
      // once for the edition. Older untyped entries can also be opened explicitly.
      function configure(blob, existing, fileName, addUnit = false) {
        const fields = element('fieldset', null, 'ac-native-dataset-fields');
        fields.append(element('legend', addUnit ? 'Add unit to a new edition' : existing ? 'Open ' + existing.dataset_id : 'Register dataset'));
        function field(label, input) {
          const wrapper = element('label', label);
          wrapper.append(input);
          fields.append(wrapper);
          return wrapper;
        }
        const name = element('input');
        name.maxLength = 128;
        name.value = existing?.dataset_id || '';
        if (!existing) field('Dataset ID (letters, digits, - or _)', name);
        const format = element('select');
        const formats = [['', 'Choose format'], ['csv', 'CSV'], ['nifti', 'NIfTI (.nii or .nii.gz)'],
          ...['EMG', 'ECG', 'EEG', 'EDA'].map(m => [m, m + ' · interleaved Float32 LE'])];
        for (const [value, label] of formats) {
          const option = element('option', label);
          option.value = value;
          format.append(option);
          if (value === (existing?.format?.modality || detectedFormat(blob) || '')) option.selected = true;
        }
        field('File format', format);
        const rate = element('input'), channels = element('input'), unit = element('input');
        unit.maxLength = 32;
        unit.placeholder = 'µV';
        if (addUnit) {
          rate.value = existing.format.samplingHz;
          channels.value = existing.format.channels.join(', ');
          format.disabled = rate.disabled = channels.disabled = true;
        }
        rate.type = 'number'; rate.min = '0'; rate.step = 'any';
        const rateLabel = field('Sampling rate (Hz)', rate);
        const channelsLabel = field('Channel names in file order (comma separated)', channels);
        const unitLabel = field('Signal unit', unit);
        function showSignalFields() {
          unitLabel.hidden = rateLabel.hidden = channelsLabel.hidden = !['EMG', 'ECG', 'EEG', 'EDA'].includes(format.value);
        }
        format.onchange = showSignalFields;
        showSignalFields();
        const confirm = control(addUnit ? 'Register new edition' : existing ? 'Open dataset' : 'Register and open', 'confirm-dataset', async () => {
          if (!current() || !editor.contains(fields) || fields.disabled) return;
          fields.disabled = true;
          status.textContent = '';
          try {
            const datasetId = name.value.trim();
            if (!/^[A-Za-z0-9_-]{1,128}$/.test(datasetId)) throw new Error('Enter a dataset ID using letters, digits, - or _.');
            if (!format.value) throw new Error('Choose the dataset format.');
            const descriptor = rateLabel.hidden ? { kind: format.value } : { kind: 'signal', modality: format.value,
              samplingHz: Number(rate.value), channels: channels.value.split(',').map(c => c.trim()),
              ...(unit.value.trim() && {unit:unit.value.trim()}), ...(fileName && {fileName}) };
            if (addUnit && !descriptor.unit) throw new Error('Enter the unit recorded in the file.');
            let ref = artifact(existing || { dataset_id: datasetId, version: 1, blob }, descriptor);
            if (!existing || addUnit) {
              const entry = await invokeBlob('native_blob_register_dataset', { projectId, datasetId, sha256: blob.sha256, format: descriptor });
              if (!current() || !editor.contains(fields)) return;
              ref = artifact(entry, entry.format);
              if (ref.artifactId !== datasetId || ref.sha256 !== blob.sha256) throw new Error('Invalid registered dataset.');
              onDatasetRegistered?.(entry);
              void refresh();
            }
            editor.replaceChildren();
            openDataset(ref);
          } catch (error) {
            if (current() && editor.contains(fields)) status.textContent = failure(error);
          } finally {
            fields.disabled = false;
          }
        });
        fields.append(confirm, control('Cancel', 'cancel-dataset', () => { editor.replaceChildren(); status.textContent = ''; }));
        editor.replaceChildren(fields);
        (addUnit ? unit : existing ? format : name).focus();
      }

      async function refresh() {
        if (!current()) return;
        const request = ++listRequest;
        listStatus.textContent = 'Loading datasets…';
        try {
          const entries = await invokeBlob('native_blob_list', { projectId });
          if (!current() || request !== listRequest) return;
          const items = entries.map(entry => {
            const blob = C.createBlobRef(entry.blob, projectId);
            if (!/^[A-Za-z0-9_-]{1,128}$/.test(entry.dataset_id) || typeof entry.dataset_id !== 'string'
                || !Number.isSafeInteger(entry.version) || entry.version < 1) throw new Error('Invalid dataset edition.');
            const kind = detectedFormat(blob);
            const format = entry.format || (kind && { kind });
            const ref = format ? artifact(entry, format) : null;
            const item = element('li'), title = entry.dataset_id + ' · v' + entry.version;
            item.append(control(title, 'dataset:' + title, () => {
              if (!current()) return;
              editor.replaceChildren();
              status.textContent = '';
              if (ref) openDataset(ref); else configure(blob, entry);
            }), element('span', ' · ' + (format?.modality || format?.kind || blob.media_type) + ' · ' + blob.size_bytes + ' bytes', 'art-mini-meta'));
            if (format?.kind === 'signal' && !format.unit) {
              item.append(control('Add signal unit…', 'signal-unit:' + title, () => {
                if (current()) configure(blob, entry, format.fileName, true);
              }));
            }
            return item;
          });
          rows.replaceChildren(...items);
          listStatus.textContent = items.length ? '' : 'No registered datasets in this project.';
        } catch (error) {
          if (current() && request === listRequest) { rows.replaceChildren(); listStatus.textContent = failure(error); }
        }
      }

      const pick = control('Import dataset…', 'import-dataset', async () => {
        if (!current() || pick.disabled) return;
        pick.disabled = true;
        status.textContent = 'Importing dataset…';
        editor.replaceChildren();
        try {
          const blob = await invokeBlob('native_blob_import_stream', { projectId, operationId: crypto.randomUUID() });
          if (!current()) return;
          status.textContent = '';
          if (blob != null) configure(C.createBlobRef(blob, projectId), null, blob.fileName);
        } catch (error) {
          if (current()) status.textContent = failure(error);
        } finally {
          pick.disabled = false;
        }
      });
      heading.append(element('h2', 'Scientific Datasets'));
      const actions = element('div', null, 'ac-native-edition-actions');
      actions.append(pick, control('Reload datasets', 'refresh-datasets', refresh));
      node.append(heading, actions, editor, status, listStatus, rows, detail);
      void refresh();
      return { node, destroy() { closed = true; handle?.destroy(); node.remove(); } };
    }

    function researchSummary(preview) {
      const { receipt, text, truncated } = preview;
      if (receipt.media_type !== 'application/json' || truncated || typeof text !== 'string') return null;
      let value;
      try { value = JSON.parse(text); } catch (_) { return null; }
      if (!value || typeof value !== 'object') return null;
      const scopedEdition = pin => validEdition(pin, receipt.project);
      const box = element('section', null, 'ac-native-edition-outcome');
      const line = (label, result) => box.append(element('p', label + ' · ' + result));
      if (receipt.name === 'citation-verification.json') {
        const check = value.comparison;
        const status = citationStatus(check?.status);
        if (value.schema_version !== 1 || value.authority !== 'Crossref' || typeof value.doi !== 'string' ||
          !scopedEdition(value.source) || !discoveryEdition(value.source) || !status || check.claim_support_assessed !== false) return null;
        box.append(element('h3', 'Citation metadata verification'));
        line('DOI', value.doi);
        line('Saved discovery edition', editionTitle(value.source));
        line('Crossref', status);
        for (const [key, label] of [['title', 'Title'], ['year', 'Year'], ['ordered_author_names', 'Ordered author names']]) {
          const matched = check.fields?.[key];
          if (typeof matched === 'boolean' || matched === null) line(label, matched === null ? 'Unavailable' : matched ? 'Matches' : 'Differs');
        }
        line('Scope', 'Bibliographic metadata only');
        return box;
      }
      if (receipt.name === 'experiment-plan.json') {
        const plan = value.input;
        if (typeof plan?.goal !== 'string' || typeof plan.units !== 'string' ||
          !Number.isFinite(plan.expected_mean) || !Number.isFinite(plan.tolerance)) return null;
        box.append(element('h3', 'Registered experiment'), element('p', plan.goal));
        line('Expected mean', plan.expected_mean + ' ' + plan.units);
        line('Tolerance', plan.tolerance + ' ' + plan.units);
        if (typeof plan.synthetic === 'boolean') line('Synthetic samples', plan.synthetic ? 'Yes' : 'No');
        return box;
      }
      if (/^scheduled-statistics-[a-z0-9-]+\.json$/i.test(receipt.name)) {
        const stats = value.statistics;
        if (value.schema_version !== 1 || value.classification !== 'deterministic_analysis' || value.method !== 'descriptive_stats' ||
          value.independent_verification !== false || !scopedEdition(value.plan) || value.plan.name !== 'experiment-plan.json' ||
          typeof value.units !== 'string' || !Number.isSafeInteger(stats?.count) || stats.count < 1 ||
          ![stats.min, stats.max, stats.mean].every(Number.isFinite)) return null;
        box.append(element('h3', 'Scheduled descriptive statistics'));
        line('Plan', editionTitle(value.plan));
        line('Count', stats.count);
        line('Minimum', stats.min + ' ' + value.units);
        line('Maximum', stats.max + ' ' + value.units);
        line('Mean', stats.mean + ' ' + value.units);
        line('Scope', 'Deterministic analysis of fixed plan inputs');
        return box;
      }
      if (receipt.name === 'verification.json') {
        const producer = value.reviewer;
        if (!receipt.run || !receipt.session || producer?.run !== receipt.run || producer?.session !== receipt.session ||
          !scopedEdition(value.input) || value.input.name !== 'experiment-plan.json' ||
          typeof value.reproduced !== 'boolean' || typeof value.hypothesis_supported !== 'boolean' ||
          !Number.isFinite(value.worker?.result?.mean) || !Number.isFinite(producer?.result?.mean)) return null;
        box.append(element('h3', 'Verification'));
        line('Registered plan', editionTitle(value.input));
        line('Reproduced', value.reproduced ? 'Yes' : 'No');
        line('Hypothesis supported', value.hypothesis_supported ? 'Yes' : 'No');
        line('Worker mean', value.worker.result.mean);
        line('Reviewer mean', producer.result.mean);
        return box;
      }
      const paperName = /^paper-[a-f0-9-]{36}-receipt\.json$/;
      const outcomes = new Map([['human_review_required', 'Human review required'], ['rejected', 'Rejected'], ['incomplete', 'Incomplete']]);
      if (!paperName.test(receipt.name) || receipt.name !== value.id + '-receipt.json' || !outcomes.has(value.status) ||
        !scopedEdition(value.frozen_inputs) || !scopedEdition(value.evidence) || !Array.isArray(value.stages) || value.stages.length > 8) return null;
      box.append(element('h3', 'Manuscript Progress'));
      line('Status', outcomes.get(value.status));
      if (typeof value.reason === 'string' && /^[a-z0-9_]+$/.test(value.reason)) line('Reason', value.reason.replaceAll('_', ' '));
      if (value.draft_claims_verified === false) box.append(element('p', 'Draft claims are unverified.'));
      line('Frozen inputs', editionTitle(value.frozen_inputs));
      line('Evidence', editionTitle(value.evidence));
      const stages = new Map([['outline', 'Outline'], ['plot', 'Figure'], ['literature', 'Literature'], ['draft', 'Draft'], ['refine', 'Refinement'], ['review', 'Review'], ['revision', 'Revision after review'], ['review_revision', 'Review of revision']]);
      for (const stage of value.stages) {
        if (!stages.has(stage?.stage)) continue;
        if (scopedEdition(stage.artifact) && stage.run && stage.artifact.run === stage.run && stage.artifact.session === stage.session)
          line(stages.get(stage.stage), editionTitle(stage.artifact));
        else if (typeof stage.error === 'string' && /^[a-z0-9_]+$/.test(stage.error))
          line(stages.get(stage.stage), stage.error.replaceAll('_', ' '));
      }
      return box;
    }

    function researchBoard(board) {
      const section = element('section', null, 'ac-native-edition-preview');
      section.append(element('h3', 'Research Plan'), element('p', editionTitle(board.plan), 'art-mini-meta'),
        element('p', board.goal), element('p', 'Expected mean · ' + board.expected_mean + ' ' + board.units),
        element('p', 'Tolerance · ' + board.tolerance + ' ' + board.units));
      if (state.measurementEnabled) section.append(control('Measurement schedules', 'board-measurements', () => onMeasurements(board.plan)));
      const statuses = new Map([['running', 'Running'], ['run.completed', 'Completed'], ['run.failed', 'Failed'],
        ['run.cancelled', 'Cancelled'], ['run.interrupted', 'Interrupted']]);
      const roles = new Map([['worker', 'Worker'], ['reviewer', 'Reviewer'], ['mission', 'Mission'], ['overall', 'Overall']]);
      const tasks = element('ul', null, 'ac-native-edition-list');
      for (const task of board.tasks) {
        const item = element('li');
        const attempt = task.attempt;
        const bound = attempt?.project === board.plan.project && attempt.session === task.session && attempt.task_id === task.task;
        if (bound) {
          item.append(element('strong', roles.get(attempt.role) || 'Recorded attempt'),
            element('p', statuses.get(attempt.state) || 'State unavailable', 'art-mini-meta'));
          if (typeof attempt.bot_id === 'string' && Number.isSafeInteger(attempt.bot_revision))
            item.append(element('p', attempt.bot_id + ' · rev ' + attempt.bot_revision, 'art-mini-meta'));
        } else item.append(element('p', attempt == null ? 'No attempt recorded.' : 'Attempt receipt unavailable.', 'art-mini-meta'));
        if (board.tasks.some(other => other.task === task.depends_on)) item.append(element('p', 'Has a registered prerequisite.', 'art-mini-meta'));
        tasks.append(item);
      }
      section.append(element('h3', 'Recorded attempts'), tasks);
      if (board.books.length) {
        const labels = new Map([['observation', 'Observation'], ['verified', 'Verified'], ['convention', 'Convention']]);
        const books = element('ul', null, 'ac-native-edition-list');
        for (const entry of board.books) {
          if (!labels.has(entry?.level)) continue;
          const row = element('li');
          row.append(element('strong', labels.get(entry.level)));
          if (typeof entry.note === 'string' && entry.note.trim()) row.append(element('p', entry.note));
          const evidence = entry.evidence;
          if (entry.level === 'observation' && Number.isFinite(evidence?.worker?.result?.mean))
            row.append(element('p', 'Observed mean · ' + evidence.worker.result.mean + ' ' + board.units));
          if (entry.level === 'verified') {
            if (typeof evidence?.reproduced === 'boolean') row.append(element('p', 'Reproduced · ' + (evidence.reproduced ? 'Yes' : 'No')));
            if (typeof evidence?.hypothesis_supported === 'boolean')
              row.append(element('p', 'Hypothesis supported · ' + (evidence.hypothesis_supported ? 'Yes' : 'No')));
          }
          books.append(row);
        }
        if (books.childElementCount) section.append(element('h3', 'Research Knowledge'), books);
      }
      return section;
    }

    function matchingExecution(edition) {
      if (!state?.executions?.length || !edition) return null;
      return state.executions.find(exec =>
        (exec.surfaces || []).some(s => s?.artifact?.name === edition.name && s.artifact.version === edition.version && s.artifact.sha256 === edition.sha256)
        || (exec.files || []).some(f => f?.name === edition.name && f.version === edition.version && f.sha256 === edition.sha256)
      ) || null;
    }

    function surfaceDescriptor(edition, exec) {
      return (exec?.surfaces || []).find(s => s?.artifact?.name === edition.name && s.artifact.version === edition.version && s.artifact.sha256 === edition.sha256) || null;
    }

    function toPubRef(edition, exec) {
      const desc = surfaceDescriptor(edition, exec);
      return window.AthenaSurfaceContract?.createPublicationRefFromReceipt?.(edition, {
        surfaceKind: desc?.kind || null
      }) || null;
    }

    function render() {
      if (!active || !state) return;
      clearSurface();
      const focused = document.activeElement?.dataset.editionAction;
      const header = element('header', null, 'art-inspector-head');
      header.append(element('h2', 'Published artifacts'));
      if (state.projectId && state.enabled) header.append(control('Refresh', 'refresh', () => void list(null, []), state.loading));
      const body = datasets ? [datasets.node, header] : [header];
      if (!state.enabled) body.push(element('p', 'Published artifacts are unavailable on this host.', 'art-empty-note'));
      else if (!state.projectId) body.push(element('p', 'Select a project to view its published artifacts.', 'art-empty-note'));
      else if (!state.entries.length && !state.error) body.push(element('p', state.loading ? 'Loading published artifacts…' : 'No published artifacts in this project.', 'art-empty-note'));
      if (state.entries.length) {
        const list = element('ul', null, 'ac-native-edition-list');
        for (const edition of state.entries) {
          const key = editionKey(edition);
          const exec = matchingExecution(edition);
          const desc = surfaceDescriptor(edition, exec);
          const item = element('li');
          const meta = [edition.media_type, edition.size + ' bytes', desc?.kind ? 'Surface: ' + desc.kind : (edition.run ? 'Published run' : 'Project publication')].join(' · ');
          const actions = element('div', null, 'ac-native-edition-actions');
          const reader = control('Read', 'read:' + key, () => void read(edition), state.reading === key || state.loading);
          reader.setAttribute('aria-label', 'Read ' + editionTitle(edition));
          const saver = control('Save…', 'save:' + key, () => void save(edition), state.saving || state.loading);
          saver.setAttribute('aria-label', 'Save ' + editionTitle(edition));
          actions.append(reader, saver);
          if (onOpenSurfaceTab) {
            const tabBtn = control('Open Tab', 'open-tab:' + key, () => {
              const ref = toPubRef(edition, exec);
              if (ref) onOpenSurfaceTab(ref, { receipt: edition, execution: exec, resultKind: desc?.kind || null });
            }, state.loading);
            tabBtn.setAttribute('aria-label', 'Open ' + editionTitle(edition) + ' in Surface Workspace tab');
            actions.append(tabBtn);
          }
          if (state.boardEnabled && edition.name === 'experiment-plan.json' && edition.media_type === 'application/json') {
            const board = control('Research Plan', 'board:' + key, () => void read(edition, true), state.reading === key || state.loading);
            board.setAttribute('aria-label', 'Research Plan for ' + editionTitle(edition));
            actions.append(board);
          }
          if (state.measurementEnabled && edition.name === 'experiment-plan.json' && edition.media_type === 'application/json') {
            const schedules = control('Measurement schedules', 'measurements:' + key, () => onMeasurements(edition), state.loading);
            schedules.setAttribute('aria-label', 'Measurement schedules for ' + editionTitle(edition));
            actions.append(schedules);
          }
          if (state.browserEnabled && discoveryEdition(edition)) {
            const browser = control('Browse references', 'browse:' + key, () => onBrowse(edition), state.loading);
            browser.setAttribute('aria-label', 'Browse references from ' + editionTitle(edition));
            actions.append(browser);
          }
          item.append(element('strong', editionTitle(edition)), element('p', meta, 'art-mini-meta'), actions);
          list.append(item);
        }
        body.push(list);
      }
      if (state.previous.length || state.next) {
        const controls = element('div', null, 'ac-native-edition-actions');
        if (state.previous.length) controls.append(control('Previous page', 'previous', () => void list(state.previous.at(-1), state.previous.slice(0, -1)), state.loading));
        if (state.next) controls.append(control('Next page', 'next', () => void list(state.next, [...state.previous, state.after]), state.loading));
        body.push(controls);
      }
      if (state.preview) {
        const { receipt, text, truncated } = state.preview;
        const exec = matchingExecution(receipt);
        const desc = surfaceDescriptor(receipt, exec);
        const pubRef = toPubRef(receipt, exec);
        const preview = element('section', null, 'ac-native-edition-preview');
        preview.append(element('h3', editionTitle(receipt)));
        const scope = state, selection = scope.preview;
        if (scope.actionSelection !== selection) {
          scope.actionSelection = selection;
          const isCurrent = () => {
            const context = getContext();
            return active && scope === state && selection === state.preview && context.sessionId === scope.sessionId &&
              (!context.projectId || context.projectId === scope.projectId);
          };
          scope.actions = window.AthenaNativeResearchActions?.create({preview:selection,projectId:scope.projectId, sessionId:scope.sessionId,
            getContext,isCurrent,invoke,failure,validEdition,onCommitted,open:edition => { if (isCurrent()) void read(edition); }});
        }
        const summary = researchSummary(state.preview);
        if (summary) preview.append(summary);
        if (scope.actions) preview.append(scope.actions);
        let parsedJson = null;
        if (receipt.media_type === 'application/json' && !truncated && typeof text === 'string') {
          try { parsedJson = JSON.parse(text); } catch (_) { parsedJson = null; }
        }
        const eng = window.AthenaEngineeringRenderers;
        const inferred = eng && pubRef ? eng.inferSurfaceKind(pubRef, parsedJson, text) : null;
        if (eng && pubRef && !summary && inferred && inferred !== 'json' && receipt.media_type !== 'application/pdf') {
          const surfaceHost = element('div', null, 'ac-native-surface-detail');
          activeSurfaceHandle = eng.mountEngineeringSurface(surfaceHost, {
            pubRef,
            data: parsedJson,
            text,
            execution: exec,
            store: surfaceStore,
            viewId: 'native-inspector:' + editionKey(receipt),
            onAskBot: (ref, sel) => onAskBot?.(ref, sel),
            onRerun: (ref, sel) => onRerun?.(ref, sel),
            onEngineeringSubmit: payload => onEngineeringSubmit?.(payload),
            onOpenWorkspaceTab: onOpenSurfaceTab ? (ref, d, k) => onOpenSurfaceTab(ref, { receipt, data: parsedJson, text, execution: exec, resultKind: k || desc?.kind }) : null,
            onSaveOriginal: () => void save(receipt),
            loadBinaryFigure: (ref, stage) => {
              const figNode = binaryPreview(receipt);
              stage.replaceChildren(figNode);
            }
          });
          preview.append(surfaceHost);
        }
        preview.append(element('p', 'Verified SHA-256', 'art-mini-meta'), element('code', receipt.sha256));
        if (typeof text === 'string') preview.append(element('pre', text));
        else if (receipt.media_type === 'application/pdf' && getContext().capabilities?.pdfPreview ||
          ['image/png', 'image/svg+xml'].includes(receipt.media_type) && getContext().capabilities?.figurePreview) preview.append(binaryPreview(receipt));
        else preview.append(element('p', 'Edition verified. Save a copy to open this format.', 'art-empty-note'));
        if (truncated) preview.append(element('p', 'Preview limited to 64 KiB.', 'art-mini-meta'));
        preview.append(control('Save open edition…', 'save-preview', () => void save(receipt), state.saving));
        if (onOpenSurfaceTab && pubRef) {
          preview.append(control('Open in Surface Tab', 'open-tab-preview', () => onOpenSurfaceTab(pubRef, { receipt, data: parsedJson, text, execution: exec, resultKind: desc?.kind || inferred })));
        }
        if (state.browserEnabled && discoveryEdition(receipt)) preview.append(control('Browse open edition references', 'browse-preview', () => onBrowse(receipt)));
        body.push(preview);
      }
      if (state.board) body.push(researchBoard(state.board));
      if (state.reading) {
        const pending = element('p', state.loadingBoard ? 'Loading research board…' : 'Reading published edition…', 'art-mini-meta');
        pending.setAttribute('role', 'status');
        body.push(pending);
      }
      if (state.error || state.message) {
        const status = element('p', state.error || state.message, 'art-empty-note');
        status.setAttribute('role', state.error ? 'alert' : 'status');
        body.push(status);
      }
      container.replaceChildren(...body);
      if (focused) [...container.querySelectorAll('button:not([disabled])')].find(button => button.dataset.editionAction === focused)?.focus({ preventScroll: true });
    }

    async function list(after, previous) {
      const scope = state;
      if (!scope.projectId || !scope.enabled || scope.loading) return;
      scope.loading = true;
      scope.error = '';
      scope.message = '';
      render();
      try {
        const response = await invoke('publication_list', { projectId: scope.projectId, after });
        if (!Array.isArray(response?.editions) || response.editions.length > 32 ||
          !response.editions.every(entry => validEdition(entry, scope.projectId)) ||
          (response.nextAfter != null && !validCursor(response.nextAfter))) throw new Error('The desktop engine returned an invalid publication page.');
        scope.entries = response.editions;
        scope.next = response.nextAfter ?? null;
        scope.after = after;
        scope.previous = previous;
        if (scope.sessionId && getContext().capabilities?.engineeringRuns && window.AthenaNativeEngineering?.listStatus) {
          scope.executions = await window.AthenaNativeEngineering.listStatus({ invoke, projectId: scope.projectId, sessionId: scope.sessionId });
        }
        onEntriesLoaded?.();
      } catch (error) {
        scope.error = failure(error);
      } finally {
        scope.loading = false;
        if (scope === state) render();
      }
    }

    async function read(edition, board = false) {
      const scope = state;
      const request = ++scope.readRequest;
      scope.reading = editionKey(edition);
      scope.loadingBoard = board;
      clearPdf();
      clearSurface();
      scope.preview = null;
      scope.board = null;
      scope.message = '';
      scope.error = '';
      render();
      try {
        const args = editionArgs(edition);
        const result = board ? await invoke('research_board', { projectId: args.projectId, version: args.version, sha256: args.sha256 })
          : await invoke('publication_read', args);
        const receipt = board ? result?.plan : result?.receipt;
        if (!validEdition(receipt, scope.projectId) || editionKey(receipt) !== editionKey(edition) || receipt.media_type !== edition.media_type ||
          receipt.sha256 !== edition.sha256 || receipt.size !== edition.size) throw new Error('The desktop engine returned an invalid edition receipt.');
        if (board) {
          if (typeof result.goal !== 'string' || typeof result.units !== 'string' || !Number.isFinite(result.expected_mean) || !Number.isFinite(result.tolerance) ||
            !Array.isArray(result.tasks) || result.tasks.some(task => typeof task?.task !== 'string' || typeof task?.session !== 'string') ||
            !Array.isArray(result.books)) throw new Error('The desktop engine returned an invalid research board.');
        } else if (result.text !== null && typeof result.text !== 'string') throw new Error('The desktop engine returned an invalid edition preview.');
        if (scope.readRequest === request) scope[board ? 'board' : 'preview'] = result;
      } catch (error) {
        if (scope.readRequest === request) scope.error = failure(error);
      } finally {
        if (scope.readRequest === request) { scope.reading = null; if (scope === state) render(); }
      }
    }

    async function save(edition) {
      const scope = state;
      scope.saving = true;
      scope.error = '';
      scope.message = '';
      render();
      try {
        const saved = await invoke('publication_save', editionArgs(edition));
        if (saved === true) scope.message = editionTitle(edition) + ' saved.';
        else if (saved !== false) throw new Error('The desktop engine did not confirm the save.');
      } catch (error) {
        scope.error = failure(error);
      } finally {
        scope.saving = false;
        if (scope === state) render();
      }
    }

    return Object.freeze({
      show(projectId, enabled, boardEnabled, browserEnabled, measurementEnabled) {
        const sessionId = getContext().sessionId || null;
        const changed = !state || state.sessionId !== sessionId || state.projectId !== projectId || state.enabled !== enabled || state.boardEnabled !== boardEnabled || state.browserEnabled !== browserEnabled || state.measurementEnabled !== measurementEnabled;
        const wasActive = active;
        active = true;
        if (host.firstElementChild !== container) {
          host.replaceChildren(container);
          delete host.dataset.signature;
        }
        if (changed) {
          clearPdf();
          clearSurface();
          state = { projectId, sessionId, enabled, boardEnabled, browserEnabled, measurementEnabled, entries: [], executions: [], next: null, after: null, previous: [], readRequest: 0, error: '', message: '' };
        }
        if (changed || !wasActive) {
          datasets?.destroy();
          datasets = projectId && invokeBlob ? mountDatasets(state) : null;
        }
        if (changed && enabled && projectId) { void list(null, []); return; }
        if (changed || !wasActive || !container.firstElementChild) render();
      },
      openEdition(edition) {
        if (active && state?.enabled && validEdition(edition, state.projectId)) {
          void list(null, []);
          void read(edition);
        }
      },
      getEntries: () => state?.entries || [],
      getExecutions: () => state?.executions || [],
      hide() {
        active = false;
        datasets?.destroy();
        datasets = null;
        clearPdf();
        clearSurface();
        state?.actions?.querySelector('dialog[open]')?.close();
      }
    });
  }
  window.AthenaNativeResults = Object.freeze({ mount, validEdition, citationStatus });
})();
