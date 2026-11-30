(() => {
  'use strict';
  const examples = {
    code_mode: [
      'const input = await call({ ...tools["athena.artifacts.read_file"], args: inputs[0] });',
      'return await call({ ...tools["athena.analysis.csv_statistics"], args: { csv: input.text } });'
    ].join('\n'),
    python: [
      'import csv, json', 'from pathlib import Path', '',
      'with open("input.csv", newline="") as data:',
      '    reader = csv.DictReader(data)',
      '    result = {"columns": reader.fieldnames, "rows": sum(1 for _ in reader)}',
      'Path("/outputs/result.json").write_text(json.dumps(result))'
    ].join('\n')
  };
  function open({ invoke, getContext, openEditor, node, failure, onCommitted }) {
    const scope = getContext();
    if (!scope.capabilities?.code_mode || !scope.projectId || !scope.sessionId) return;
    const mode = node('select'), input = node('select'), source = node('textarea'), status = node('p');
    mode.setAttribute('aria-label', 'Analysis language');
    mode.append(new Option('Code Mode · QuickJS', 'code_mode'), new Option('Python', 'python'));
    input.setAttribute('aria-label', 'Input CSV edition');
    source.setAttribute('aria-label', 'Analysis script');
    source.rows = 9;
    source.maxLength = 16384;
    const drafts = { ...examples };
    let current = mode.value;
    source.value = drafts[current];
    mode.addEventListener('change', () => {
      drafts[current] = source.value;
      current = mode.value;
      source.value = drafts[current];
    });
    const choices = new Map();
    const note = node('p', 'The offline runner can read one selected CSV (up to 128 KiB). Each run has a ten-second limit.');
    status.setAttribute('role', 'status');
    const more = node('button', 'More editions');
    more.type = 'button';
    let cursor = null;
    async function load() {
      more.disabled = true;
      try {
        const page = await invoke('publication_list', { projectId: scope.projectId, after: cursor });
        if (!Array.isArray(page?.editions) || page.editions.length > 32) throw new Error('Invalid publication page');
        for (const entry of page.editions) {
          if (!window.AthenaNativeResults.validEdition(entry, scope.projectId) || entry.media_type !== 'text/csv' || entry.size > 131072) continue;
          const key = entry.name + '@' + entry.version;
          if (!choices.has(key)) input.append(new Option(key, key));
          choices.set(key, entry);
        }
        cursor = page.nextAfter;
        more.hidden = !cursor;
        status.textContent = choices.size ? '' : 'Attach a CSV in this project or browse more editions.';
      } catch (error) { status.textContent = failure(error); }
      finally { more.disabled = false; }
    }
    more.addEventListener('click', () => void load());
    openEditor('Code Mode and Python analysis', [note, input, more, mode, source, status], 'Review and run', async () => {
      const entry = choices.get(input.value);
      if (!entry || !source.value.trim()) { status.textContent = 'Select a CSV and enter a script.'; return false; }
      try {
        const files = await invoke('analysis_run', {
          projectId: scope.projectId, sessionId: scope.sessionId, input: { name: entry.name, version: entry.version, sha256: entry.sha256 },
          mode: mode.value, source: source.value
        });
        if (!Array.isArray(files?.files) || files.files.length !== 3 ||
            !files.files.every(f => window.AthenaNativeResults.validEdition(f, scope.projectId))) throw new Error('Invalid analysis result');
        status.textContent = 'Published ' + files.files[1].name + ' · v' + files.files[1].version;
        onCommitted?.();
        return true;
      } catch (error) { status.textContent = failure(error); return false; }
    }, false, true);
    void load();
  }
  window.AthenaNativeAnalysis = Object.freeze({ open });
})();
