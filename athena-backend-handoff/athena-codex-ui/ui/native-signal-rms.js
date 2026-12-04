/* Draft coordinates and render the host's compact RMS receipt. */
(() => {
  'use strict';
  const rangeValid = range => Array.isArray(range) && range.length === 2 &&
    range.every(Number.isFinite) && range[0] >= 0 && range[0] < range[1];
  const requestsRms = prompt => /\bRMS\b|root[ -]mean[ -]square|실효값|제곱평균제곱근/i.test(prompt);
  const sameRange = (a, b) => a[0] === b[0] && a[1] === b[1];

  function comparisonFromPrompt(prompt, selected, channels, selectedChannels) {
    // shortcut: ambiguous prose needs the two numeric fields until the operator has confirmed a range.
    const number = String.raw`(-?\d+(?:\.\d+)?|-?\.\d+)`;
    const interval = new RegExp(String.raw`\[\s*${number}\s*,\s*${number}\s*\)|(?<![\w.])${number}\s*(?:초|s)?\s*(?:부터|~|∼|–|—|\s+to\s+|-)\s*${number}\s*(?:초|s\b|seconds?\b)`, 'gi');
    const orderedChannels = [...channels].sort((a, b) => b.length - a.length);
    const candidates = [...prompt.matchAll(interval)].map(match => {
      const prefix = prompt.slice(0, match.index).trimEnd().replace(/(?:의|[:,])$/, '').trimEnd();
      const channel = orderedChannels.find(name => {
        const start = prefix.length - name.length;
        return start >= 0 && (start === 0 || /\s/.test(prefix[start - 1])) && prefix.slice(start) === name;
      }) || prefix.match(/(?:^|\s)(CH[\w.-]+)$/i)?.[1];
      return {range:[Number(match[1] ?? match[3]), Number(match[2] ?? match[4])], ...(channel && {channel})};
    });
    if (candidates.length > 2 || candidates.some(item => !rangeValid(item.range))) return null;
    const usable = candidates.filter(item => !sameRange(item.range, selected) ||
      item.channel && (selectedChannels.length !== 1 || item.channel !== selectedChannels[0]));
    return usable.length === 1 ? usable[0] : null;
  }

  function validResult(result, snapshot, tool) {
    const {source, rows, receipt} = result || {};
    return window.AthenaNativeResults?.validEdition(receipt, snapshot.projectId) &&
      receipt.session === snapshot.sessionId && receipt.run === tool.runId &&
      source?.projectId === snapshot.projectId && /^[A-Za-z0-9_-]{1,128}$/.test(source.artifactId) &&
      Number.isSafeInteger(source.artifactVersion) && source.artifactVersion > 0 &&
      /^[a-f0-9]{64}$/.test(source.sha256) && Array.isArray(rows) && rows.length >= 2 && rows.length <= 128 &&
      rows.every(row => row && ['comparison','selection'].includes(row.interval) &&
        typeof row.channel === 'string' && rangeValid(row.range) && Number.isSafeInteger(row.samples) &&
        row.samples > 0 && Number.isFinite(row.rms) && row.rms >= 0 && typeof row.unit === 'string' && row.unit);
  }

  function card(host, result, openSource) {
    const {source, rows} = result;
    const el = (tag, value) => {
      const node = document.createElement(tag);
      if (value != null) node.textContent = value;
      return node;
    };
    const interval = row => '[' + row.range.join(', ') + ') s';
    host.classList.add('ac-signal-rms-card');
    const table = el('table');
    table.append(el('caption','Signal RMS comparison'));
    const head = table.createTHead().insertRow();
    for (const label of ['Interval', 'Channel', 'Time', 'Samples', 'Unit', 'RMS']) {
      const cell = el('th', label);
      cell.scope = 'col';
      head.append(cell);
    }
    const body = table.createTBody();
    const formatRms = value => Number(value.toPrecision(12)).toString();
    for (const row of rows) {
      const tr = body.insertRow();
      const label = el('th', row.interval === 'selection' ? 'Selected' : 'Comparison');
      label.scope = 'row';
      tr.append(label);
      for (const value of [row.channel, interval(row), row.samples, row.unit, formatRms(row.rms)]) tr.append(el('td', value));
    }
    const scroll = el('div');
    scroll.className = 'ac-signal-rms-table';
    scroll.append(table);
    const details = el('details');
    details.append(el('summary', 'Source edition and intervals'),
      el('p', 'Project ' + source.projectId),
      el('p', (source.fileName || source.artifactId) + ' · v' + source.artifactVersion),
      el('p', 'Artifact ' + source.artifactId),
      el('p', 'SHA-256 ' + source.sha256));
    const plot = el('div');
    const status = el('p');
    status.setAttribute('role', 'status');
    let destroy, revision = 0;
    details.ontoggle = () => {
      if (details.open) return;
      revision++;
      destroy?.();
      destroy = null;
      status.textContent = '';
      plot.replaceChildren();
    };
    if (openSource) for (const row of rows) {
      const control = el('button', 'Open ' + row.channel + ' ' + interval(row));
      control.type = 'button';
      control.className = 'art-chip-btn cursor-interaction';
      control.onclick = async () => {
        const current = ++revision;
        destroy?.();
        destroy = null;
        const target = el('section');
        plot.replaceChildren(target);
        status.textContent = 'Opening source interval…';
        const live = () => target.isConnected && details.open && current === revision;
        try {
          const viewer = await openSource(source, row, target, live);
          if (!live()) return viewer?.destroy();
          destroy = () => viewer?.destroy();
          status.textContent = '';
        } catch (error) {
          if (live()) status.textContent = error?.message || String(error);
        }
      };
      details.append(control);
    }
    details.append(status, plot);
    host.append(scroll, details);
  }

  window.AthenaNativeSignalRms = Object.freeze({rangeValid, requestsRms, comparisonFromPrompt, validResult, card});
})();
