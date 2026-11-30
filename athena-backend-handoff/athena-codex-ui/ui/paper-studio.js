/* U5: Paper Discovery & PaperOrchestra 10-Stage Studio
 * Renders the 10-stage PaperOrchestra pipeline, multi-provider literature
 * capability banner (Crossref connected vs M5 target adapters), LaTeX vs PDF
 * compilation distinction, and 3-pane expanded Manuscript IDE toggle.
 */
(() => {
  'use strict';

  const esc = value => String(value ?? '').replace(/[&<>"']/g, ch => ({
    '&': '&amp;', '<': '&lt;', '>': '&gt;', '"': '&quot;', "'": '&#39;'
  }[ch]));
  const icon = name => '<i data-lucide="' + name + '" aria-hidden="true"></i>';

  const STAGES = Object.freeze([
    { id: 'materials', num: 1, label: 'Research Materials' },
    { id: 'outline', num: 2, label: 'Outline' },
    { id: 'literature', num: 3, label: 'Literature Review' },
    { id: 'plotting', num: 4, label: 'Plotting' },
    { id: 'writing', num: 5, label: 'Section Writing' },
    { id: 'refinement', num: 6, label: 'Content Refinement' },
    { id: 'citations', num: 7, label: 'Citation Verification' },
    { id: 'review', num: 8, label: 'Independent Review' },
    { id: 'latex', num: 9, label: 'LaTeX Compilation' },
    { id: 'final', num: 10, label: 'Final Manuscript' }
  ]);

  const DISCOVERY_PROVIDERS = Object.freeze([
    { id: 'crossref', label: 'Crossref', legacyStatus: 'Connected', nativeStatus: 'M5 Pending' },
    { id: 'arxiv', label: 'arXiv', legacyStatus: 'DOI PDF only', nativeStatus: 'M5 Pending' },
    { id: 'europe-pmc', label: 'Europe PMC', legacyStatus: 'DOI full-text', nativeStatus: 'M5 Pending' },
    { id: 'semantic-scholar', label: 'Semantic Scholar', legacyStatus: 'M5 Pending', nativeStatus: 'M5 Pending' },
    { id: 'openalex', label: 'OpenAlex', legacyStatus: 'M5 Pending', nativeStatus: 'M5 Pending' },
    { id: 'pubmed', label: 'PubMed', legacyStatus: 'M5 Pending', nativeStatus: 'M5 Pending' },
    { id: 'unpaywall', label: 'Unpaywall', legacyStatus: 'M5 Pending', nativeStatus: 'M5 Pending' }
  ]);

  function mount(host, options = {}) {
    if (!host) return null;
    const controller = new AbortController();
    const { signal } = controller;
    let studioExpanded = false;
    let snapshot = options.getSnapshot?.() || {};
    let destroyed = false;

    function resolveStageStates() {
      const tasks = Array.isArray(snapshot?.tasks) ? snapshot.tasks : [];
      const artifacts = Array.isArray(snapshot?.artifacts) ? snapshot.artifacts : [];
      const textBlob = tasks.map(t => String(t.title || '') + ' ' + String(t.status || '')).join(' ').toLowerCase();
      const hasOutline = /outline/.test(textBlob);
      const hasLit = /literature|crossref|citation/.test(textBlob);
      const hasPlot = /plot|chart|figure|csv|rc/.test(textBlob) || artifacts.length > 0;
      const hasDraft = /write|manuscript|draft|section/.test(textBlob);
      const hasReview = /review|verif/.test(textBlob);
      const hasPdf = artifacts.some(a => /\.pdf$/i.test(String(a.file?.name || '')));
      const hasTex = artifacts.some(a => /\.tex$/i.test(String(a.file?.name || '')));

      return {
        materials: artifacts.length > 0 || tasks.length > 0 ? 'done' : 'ready',
        outline: hasOutline ? 'done' : 'ready',
        literature: hasLit ? 'done' : 'ready',
        plotting: hasPlot ? 'done' : 'ready',
        writing: hasDraft ? 'done' : 'ready',
        refinement: hasDraft && hasReview ? 'done' : 'ready',
        citations: hasLit && hasReview ? 'done' : 'ready',
        review: hasReview ? 'done' : 'ready',
        latex: hasPdf ? 'done' : hasTex ? 'tex-only' : 'ready',
        final: hasPdf && hasReview ? 'done' : 'ready',
        hasPdf,
        hasTex
      };
    }

    function render() {
      if (destroyed) return;
      const caps = window.AthenaEngineAdapter?.resolveCapabilities
        ? window.AthenaEngineAdapter.resolveCapabilities(snapshot)
        : { engineKind: snapshot?.mode === 'runtime' ? 'legacy-pi' : 'disconnected' };
      const isNative = caps.engineKind === 'native-m1';
      const states = resolveStageStates();

      host.innerHTML = '<div class="aps-studio">'
        + '<div class="aps-head">'
        + '<div><h3>PaperOrchestra Pipeline</h3><p>10-stage evidence-backed manuscript workflow · ' + (states.hasPdf ? 'PDF compiled' : states.hasTex ? 'LaTeX source generated (PDF not compiled)' : 'No compiled PDF yet') + '</p></div>'
        + '<button type="button" class="aps-studio-toggle cursor-interaction" data-aps-action="toggle-studio" aria-pressed="' + studioExpanded + '">' + icon(studioExpanded ? 'minimize-2' : 'columns-3') + '<span>' + (studioExpanded ? 'Split Chat View' : '3-Pane IDE') + '</span></button>'
        + '</div>'
        + '<ol class="aps-stages" aria-label="PaperOrchestra 10 stages">'
        + STAGES.map(s => '<li class="aps-stage" data-state="' + esc(states[s.id]) + '"><span class="aps-num">' + s.num + '</span><span>' + esc(s.label) + '</span></li>').join('')
        + '</ol>'
        + '<details class="aps-discovery">'
        + '<summary class="cursor-interaction">' + icon('book-search') + '<span>Paper Discovery Adapters (Crossref active · M5 multi-source status)</span></summary>'
        + '<div class="aps-provider-grid">'
        + DISCOVERY_PROVIDERS.map(p => {
          const st = isNative ? p.nativeStatus : p.legacyStatus;
          const ok = st === 'Connected';
          return '<div class="aps-provider" data-ok="' + ok + '"><strong>' + esc(p.label) + '</strong><span>' + esc(st) + '</span></div>';
        }).join('')
        + '</div>'
        + '<p class="aps-note">Only retrieved bibliographic records with verified DOIs or provider IDs enter citations. Suggested search terms are kept separate from real results.</p>'
        + '</details>'
        + '</div>';
      options.icons?.();
    }

    function setStudioExpanded(next) {
      studioExpanded = Boolean(next);
      options.onStudioToggle?.(studioExpanded);
      render();
    }

    host.addEventListener('click', event => {
      if (destroyed) return;
      if (event.target.closest('[data-aps-action="toggle-studio"]')) {
        setStudioExpanded(!studioExpanded);
      }
    }, { signal });

    render();

    return Object.freeze({
      update(nextSnapshot) { snapshot = nextSnapshot || {}; render(); },
      setStudioExpanded,
      isStudioExpanded: () => studioExpanded,
      destroy() { destroyed = true; setStudioExpanded(false); controller.abort(); host.replaceChildren(); }
    });
  }

  window.AthenaPaperStudio = Object.freeze({ mount, STAGES, DISCOVERY_PROVIDERS });
})();
