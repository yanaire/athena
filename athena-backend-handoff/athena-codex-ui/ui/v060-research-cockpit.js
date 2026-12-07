/* Native study cockpit. Checkpoints account for resources; the journal owns the timeline. */
(() => {
  'use strict';
  const kinds = new Set(['research.planned', 'tool.discovered', 'approval.requested', 'tool.started',
    'tool.completed', 'evidence.opened', 'experiment.started', 'artifact.published', 'verification.completed',
    'research.paused', 'research.cancelled', 'research.completed']);
  const surfaces = {
    paper_reader: ['PaperReader', 'book-open'], notebook: ['Notebook', 'notebook-pen'],
    signal_viewer: ['SignalViewer', 'activity'], browser: ['Browser', 'globe'],
    cad_viewer: ['CadViewer', 'box'], plugin_surface: ['PluginSurface', 'blocks'],
  };
  const verified = {published: 'Published', integrity_verified: 'IntegrityVerified',
    independently_verified: 'IndependentlyVerified', rejected: 'Rejected'};
  const categories = {circuit_simulation: 'Circuit simulation', signal_analysis: 'Signal analysis',
    python_notebook: 'Python notebook', literature_search: 'Literature search', cad_modeling: 'CAD modeling',
    registered_mcp: 'Registered MCP', installed_plugin: 'Installed plugin', remote_compute: 'Remote compute',
    browser: 'Browser', csv_analysis: 'CSV analysis'};
  const availability = {available: 'Available', unavailable: 'Unavailable', requires_project_grant: 'Grant required'};
  const phase = {discovery: 'chief_planning', review: 'literature_analysis', design: 'experiment_design',
    baseline: 'code_execution', proposed: 'code_execution', verify: 'independent_verification', report: 'manuscript_writing'};
  const roles = {chief_planning: 'Paper Explorer', literature_analysis: 'Chief · Literature Critic', experiment_design: 'Engineering Bot · Designer',
    code_execution: 'Data Analyst · Runner', independent_verification: 'Research Verifier', manuscript_writing: 'Chief · Manuscript Author'};
  const botTeam = [
    {id: 'paper-explorer', name: 'Paper Explorer', stages: ['discovery']},
    {id: 'chief', name: 'Chief', stages: ['review', 'report']},
    {id: 'engineering-bot', name: 'Engineering Bot', stages: ['design']},
    {id: 'data-analyst', name: 'Data Analyst', stages: ['baseline', 'proposed']},
    {id: 'research-verifier', name: 'Research Verifier', stages: ['verify']},
  ];
  const workerLabels = {
    'paper-explorer': 'Paper Explorer',
    'chief': 'Chief',
    'engineering-bot': 'Engineering Bot',
    'data-analyst': 'Data Analyst',
    'research-verifier': 'Research Verifier',
    'native-study-runner': 'Athena Orchestrator',
  };
  function shortArtifactName(name) {
    if (typeof name !== 'string') return '';
    return name
      .replace(/^study-[a-f0-9]{16,64}-(?:live-\d+-)?/i, '')
      .replace(/^literature-page-[a-f0-9]{16,64}\.json$/i, 'literature-search-page.json');
  }
  function formatEventSummary(event) {
    const p = event.payload || {};
    switch (event.kind) {
      case 'tool.discovered':
        return (p.toolCount != null ? `${p.toolCount} research tools ready` : 'Research tools discovered');
      case 'research.planned':
        return p.summary ? `${p.bot || workerLabels[event.workerId] || 'Agent'}: ${p.summary}` : 'Research stage planned';
      case 'artifact.published':
        return event.artifact?.name ? `Published ${shortArtifactName(event.artifact.name)} (v${event.artifact.version})` : 'Artifact published';
      case 'evidence.opened':
        return event.artifact?.name ? `Opened ${shortArtifactName(event.artifact.name)}` : 'Evidence opened';
      case 'approval.requested':
        return 'Requested operator approval';
      case 'tool.started':
        return p.toolName ? `Running ${p.toolName}` : 'Tool execution started';
      case 'tool.completed':
        return p.toolName ? `Completed ${p.toolName}` : 'Tool execution completed';
      case 'experiment.started':
        return 'Local experiment started';
      case 'verification.completed':
        return 'Independent verification completed';
      case 'research.paused':
        return 'Research paused';
      case 'research.cancelled':
        return 'Research cancelled';
      case 'research.completed':
        return 'Research & manuscript completed';
      default:
        return event.kind.replace(/\./g, ' ');
    }
  }
  function renderBotTeam(study) {
    const box = section('Active research team', 'users');
    const strip = node('div', null, 'ac-bot-team-strip');
    const activeStages = new Set(Array.isArray(study?.active) ? study.active : []);
    const doneStages = new Set((study?.tasks || []).map(t => t.stage));
    let activeBotId = null;
    for (const bot of botTeam) {
      const isWorking = study?.status === 'running' && bot.stages.some(st => activeStages.has(st));
      const isDone = !isWorking && bot.stages.every(st => doneStages.has(st)) && (study?.tasks?.length > 0);
      if (isWorking && !activeBotId) activeBotId = bot.id;
      const chip = node('div', null, 'ac-bot-chip');
      chip.dataset.botId = bot.id;
      chip.dataset.state = isWorking ? 'working' : (isDone ? 'done' : 'idle');
      const dot = node('span', null, 'ac-bot-dot');
      const label = node('span', bot.name, 'ac-bot-name');
      const state = node('span', isWorking ? 'Active' : (isDone ? 'Done' : 'Standby'), 'ac-bot-state');
      chip.append(dot, label, state);
      strip.append(chip);
    }
    box.append(strip);
    try {
      window.dispatchEvent(new CustomEvent('athena:study-bot-stage', {
        detail: { activeBotId, status: study?.status || 'idle', activeStages: [...activeStages] }
      }));
    } catch (_) {}
    return box;
  }
  const named = value => typeof value === 'string' && value.trim().length > 0;
  const count = value => Number.isSafeInteger(value) && value >= 0;
  const node = (tag, text, cls) => {
    const el = document.createElement(tag);
    if (text != null) el.textContent = text;
    if (cls) el.className = cls;
    return el;
  };
  function button(text, action, cls) {
    const el = node('button', text, cls);
    el.type = 'button';
    el.onclick = action;
    return el;
  }
  function icon(name) {
    const el = node('i');
    el.dataset.lucide = name;
    el.setAttribute('aria-hidden', 'true');
    return el;
  }
  const note = text => node('p', text, 'ac-cockpit-note');
  const ipc = (command, args) => window.__TAURI__.core.invoke(command, args);
  const failure = e => e?.message || (typeof e === 'string' ? e : 'The desktop service is unavailable.');
  const unavailable = e => /(?:no fixture|unknown command|command .*not found|not implemented)/i.test(failure(e));
  const panels = new Map();
  let active, listening;
  const appScope = () => window.AthenaApp?.getState?.();
  function current(s) {
    if (!s || s !== active) return false;
    const app = appScope();
    return !app || (s.args.projectId === app.projectId && s.args.sessionId === app.sessionId);
  }
  function redraw(s) {
    if (current(s)) for (const panel of panels.values()) if (panel.scope === s) panel.paint();
  }
  function validArtifact(a) {
    return named(a?.name) && count(a.version) && a.version > 0 && /^[a-f\d]{64}$/i.test(a.sha256)
      && named(a.mediaType) && Object.hasOwn(surfaces, a.surface) && Object.hasOwn(verified, a.verificationState);
  }
  function validEvent(e, args) {
    return e?.schemaVersion === 1 && kinds.has(e.kind) && e.projectId === args.projectId && e.sessionId === args.sessionId
      && named(e.executionId) && named(e.workerId) && count(e.timestampUnixMs) && (!e.artifact || validArtifact(e.artifact));
  }
  function addEnvelope(s, row) {
    if (row?.kind !== 'research.event' || row.session_id !== s.args.sessionId || !count(row.seq) || row.seq === 0
        || (row.project_id != null && row.project_id !== s.args.projectId) || row.run_id !== row.payload?.executionId || !validEvent(row.payload, s.args) || s.rows.has(row.seq)) return false;
    s.rows.set(row.seq, row.payload);
    return true;
  }
  function newestTarget(s) {
    const tabs = appScope()?.surfaceWorkspace?.tabs || [];
    for (const {event} of events(s).reverse()) {
      const t = event.followAiTarget, a = event.artifact;
      if (!t || t.projectId !== event.projectId || t.sessionId !== event.sessionId) continue;
      if (!a && [t.artifactName, t.artifactVersion, t.artifactSha256].some(v => v != null)) continue;
      if (a && (t.target !== a.surface || t.artifactName !== a.name || t.artifactVersion !== a.version
          || t.artifactSha256?.toLowerCase() !== a.sha256.toLowerCase())) continue;
      if (t.followAiAction === 'open_edition' && a && a.mediaType !== 'application/x-athena-bundle') return {event};
      const plugin = t.followAiAction === 'focus_plugin' && t.target === 'plugin_surface' && named(t.pluginId);
      const browser = t.followAiAction === 'focus_tab' && t.target === 'browser' && named(t.browserTabId);
      if ((!plugin && !browser) || !window.AthenaApp?.openSurfaceTab) continue;
      // Consult live host tabs only. Restored plugin placeholders have no bound result.
      const tab = tabs.find(({tabId, ref, status}) => {
        if (status !== 'ready') return false;
        const bound = plugin ? ref?.boundResultRef?.publicationRef || ref?.boundResultRef : ref;
        if (bound?.projectId !== event.projectId || bound.sessionId !== event.sessionId) return false;
        if (a && (bound.name !== a.name || Number(bound.version) !== a.version || bound.sha256 !== a.sha256.toLowerCase())) return false;
        return plugin ? ref.kind === 'external_app_instance' && ref.instanceId === t.pluginId
          : tabId === t.browserTabId && ref.kind === 'publication_ref' && /^text\/html(?:;|$)/i.test(ref.mediaType);
      });
      if (tab) return {event, tab};
    }
    return null;
  }
  // Typed structs and journal payload maps serialize the same fields in different orders.
  const eventKey = e => JSON.stringify(e, (_, v) => v && typeof v === 'object' && !Array.isArray(v)
    ? Object.fromEntries(Object.keys(v).sort().map(k => [k, v[k]])) : v);
  function events(s) {
    return [...s.history, ...[...s.rows].sort(([a], [b]) => a - b).map(([seq, event]) => ({seq, event}))];
  }
  function subscribe() {
    if (!window.__TAURI__?.event?.listen) throw Error('Live updates unavailable.');
    if (!listening) {
      listening = Promise.resolve(window.__TAURI__.event.listen('athena-native-event', ({payload}) => {
        const s = active;
        if (payload?.event?.kind === 'research.event' && payload.projectId === s?.args.projectId
            && current(s) && addEnvelope(s, payload.event) && !s.loading) {
          redraw(s);
          track(s);
        }
      }, {target: {kind: 'WebviewWindow', label: 'native'}})).catch(error => { listening = null; throw error; });
    }
    return listening;
  }

  // The typed history command omits outer sequence numbers. Recover those pins from a bounded journal replay.
  async function journal(s) {
    let after = 0, through;
    do {
      const page = await ipc('native_replay', {...s.args, after, ...(through === undefined ? {} : {through})});
      if (!current(s)) return;
      if (!count(page?.highWater) || !Array.isArray(page.events) || page.highWater < after
          || (through !== undefined && page.highWater !== through)) throw Error('Invalid journal cursor.');
      through = page.highWater;
      if (after < through && !page.events.length) throw Error('Incomplete research journal.');
      for (const row of page.events) {
        if (row.seq !== after + 1 || row.seq > through) throw Error('Incomplete research journal.');
        addEnvelope(s, row);
        after = row.seq;
      }
    } while (after < through);
  }
  async function load(s) {
    s.loading = true;
    s.error = '';
    try {
      try { await subscribe(); }
      catch { s.error = 'Live updates unavailable.'; }
      if (!current(s)) return;
      let history;
      try {
        history = await ipc('native_study_events', {...s.args, afterSeq: 0});
        s.legacy = false;
      }
      catch (error) {
        if (!unavailable(error)) throw error;
        s.legacy = true;
        history = [];
      }
      if (!current(s)) return;
      if (!Array.isArray(history) || history.some(e => !validEvent(e, s.args))) throw Error('Invalid research history.');
      if (history.length || s.legacy) {
        try { await journal(s); }
        catch (e) { if (!unavailable(e)) throw e; }
      }
      if (!current(s)) return;
      // Older preview bridges can return typed history without journal pages. Preserve duplicate milestones.
      const copies = new Map();
      for (const e of s.rows.values()) {
        const key = eventKey(e);
        copies.set(key, (copies.get(key) || 0) + 1);
      }
      s.history = history.filter(e => {
        const key = eventKey(e), n = copies.get(key) || 0;
        if (n) copies.set(key, n - 1);
        return !n;
      }).map(event => ({event}));
      if (s.rows.size) s.legacy = false;
    } catch (e) { s.error = failure(e); }
    finally {
      s.loading = false;
      redraw(s);
      if (current(s) && !s.error) track(s);
    }
  }

  function pause(s) {
    s.follow = false;
    s.pendingOpen++;
    s.opening = false;
    s.followed = null;
    s.stamp = '';
    const workspace = panels.get('workspace');
    if (workspace?.scope === s && workspace.options.following?.()) workspace.options.setFollow(false);
  }
  async function open(s, a, options, automatic) {
    if (!current(s)) return;
    if (!automatic) pause(s);
    const request = ++s.pendingOpen;
    const valid = () => current(s) && s.pendingOpen === request;
    s.opening = true;
    s.stamp = 'Opening ' + a.name + '…';
    redraw(s);
    try {
      const {receipt} = await ipc('native_publication_read', {projectId: s.args.projectId, name: a.name,
        version: a.version, sha256: a.sha256.toLowerCase()});
      if (!valid()) return;
      if (receipt?.project !== s.args.projectId || receipt.name !== a.name || receipt.version !== a.version
          || receipt.sha256 !== a.sha256.toLowerCase() || receipt.media_type !== a.mediaType || !count(receipt.size)) {
        throw Error('Edition verification failed.');
      }
      // The workspace accepts a full storage receipt. It owns viewer readiness and error reporting.
      const workspace = panels.get('workspace');
      const destination = workspace?.scope === s && workspace.body.isConnected ? workspace.options : options;
      await destination.open(receipt);
      if (valid()) s.stamp = 'Exact read · ' + a.name + ' · v' + a.version;
    } catch (e) { if (valid()) s.stamp = failure(e); }
    finally { if (valid()) s.opening = false; }
    redraw(s);
  }
  function track(s) {
    if (!s.follow || s.loading || !current(s)) return;
    const row = newestTarget(s);
    if (!row || s.followed === row.event) return;
    const panel = panels.get(s.owner);
    if (panel?.scope !== s || !panel.body.isConnected) return;
    s.followed = row.event;
    if (row.tab) {
      s.pendingOpen++;
      s.opening = false;
      try {
        const id = window.AthenaApp.openSurfaceTab({tabId: row.tab.tabId}, {expand: true});
        s.stamp = id === row.tab.tabId ? row.tab.title : 'Instance unavailable';
      } catch (e) { s.stamp = failure(e); }
      redraw(s);
    } else void open(s, row.event.artifact, panel.options, true);
  }

  function routing(study, view) {
    const strip = node('section', null, 'ac-cockpit-route');
    strip.setAttribute('aria-label', 'Phase and role routing');
    const activeStages = study.active || [];
    for (const stage of activeStages.length ? activeStages : [null]) {
      const role = phase[stage], binding = study.routing?.bindings?.[role];
      const model = binding?.model_id || study.model;
      const row = node('div', null, 'ac-cockpit-binding');
      const name = node('div');
      name.append(node('small', stage ? (view.live ? 'Active phase' : 'Last dispatched phase') : 'Checkpoint'),
        node('strong', stage ? (roles[role] || stage) : 'No active phase'));
      if (stage) name.append(node('span', window.AthenaNativeStudy.stageLabel(stage)));
      row.append(name);
      const provider = binding?.provider_id || study.provider;
      // StudyView v1 omits provider. Its admission path accepts only locally served Ollama.
      const legacyOllama = !provider && !study.routing && !study.budget;
      const local = (legacyOllama || provider === 'ollama') && !/[:-]cloud$/i.test(model || '')
        && (!binding || binding.pricing === 'local_zero_cost');
      const cap = study.budget?.max_cost_usd;
      const cost = local ? 'Local · $0.00' : Number.isFinite(cap) && cap >= 0 ? 'Hosted · cap $' + cap : 'Cost unreported';
      if (model) row.append(node('code', model));
      row.append(node('span', cost, 'ac-cockpit-cost'));
      strip.append(row);
    }
    const meters = node('dl', null, 'ac-cockpit-meters');
    const meter = (label, value, limit, unit) => {
      if (!count(value)) return;
      const cell = node('div');
      cell.append(node('dt', label), node('dd', String(value) + (count(limit) ? ' / ' + limit : '') + (unit || '')));
      meters.append(cell);
    };
    meter('Tokens', study.tokens_used, study.limits?.tokens);
    meter('Experiments', study.experiments_used, study.limits?.experiments);
    meter('Remaining', study.remaining_seconds, null, ' s');
    strip.append(meters);
    return strip;
  }

  function section(title, glyph) {
    const box = node('section', null, 'ac-cockpit-section');
    const head = node('header'), h = node('h4', title);
    head.append(icon(glyph), h);
    box.append(head);
    return box;
  }
  async function discover(s) {
    if (!current(s) || s.discovering) return;
    s.discovering = true;
    s.toolError = '';
    s.tools = null;
    s.tool = null;
    s.descriptor = null;
    s.inspectRequest++;
    redraw(s);
    try {
      const tools = await ipc('native_study_discover_tools', {...s.args, goal: s.goal});
      if (!Array.isArray(tools) || !tools.every(t => named(t?.name) && Object.hasOwn(categories, t.category)
          && Object.hasOwn(availability, t.availability?.kind))) throw Error('Invalid tool catalog.');
      s.tools = tools;
    } catch (e) { s.toolError = unavailable(e) ? 'Tool discovery is unavailable on this host.' : failure(e); }
    finally { s.discovering = false; redraw(s); }
  }
  async function inspect(s, name) {
    if (!current(s)) return;
    const request = ++s.inspectRequest;
    s.tool = name;
    s.descriptor = null;
    s.inspectError = '';
    redraw(s);
    try {
      const d = await ipc('native_study_inspect_tool', {...s.args, toolName: name});
      if (request !== s.inspectRequest) return;
      if (d?.summary?.name !== name || d.definition?.name !== name || !d.definition.parameters
          || typeof d.summary.requiresApproval !== 'boolean' || !named(d.summary.costClass)
          || (d.summary.timeoutSeconds != null && !count(d.summary.timeoutSeconds))
          || !Array.isArray(d.projectPermissions) || !d.projectPermissions.every(named)) throw Error('Invalid tool descriptor.');
      s.descriptor = d;
    } catch (e) { if (request === s.inspectRequest) s.inspectError = failure(e); }
    redraw(s);
  }
  function renderTools(s) {
    const box = section('Deferred tool discovery', 'wrench');
    const refresh = button(s.tools ? 'Refresh' : 'Discover', () => discover(s));
    refresh.dataset.cockpitKey = 'discover';
    refresh.disabled = !s.online || !s.goal || s.discovering;
    box.firstChild.append(refresh);
    if (s.toolError) box.append(note(s.toolError));
    if (!s.online) box.append(note('Discovery requires the native desktop.'));
    else if (!s.goal) box.append(note('Start a study to discover tools for its goal.'));
    else if (s.discovering) box.append(note('Discovering tools…'));
    else if (!s.toolError && !s.tools?.length) box.append(note(s.tools ? 'No matching tools.' : 'Discover tools for this goal.'));
    for (const [category, title] of Object.entries(categories)) {
      const tools = s.tools?.filter(t => t.category === category);
      if (!tools?.length) continue;
      const group = node('div', null, 'ac-tool-group');
      group.append(node('h5', title));
      for (const t of tools) {
        const pill = button(t.name, () => inspect(s, t.name), 'ac-tool-pill');
        const status = availability[t.availability.kind];
        pill.dataset.toolName = t.name;
        pill.dataset.cockpitKey = 'tool-' + t.name;
        pill.dataset.availability = t.availability.kind;
        pill.setAttribute('aria-pressed', String(s.tool === t.name));
        pill.append(node('small', status));
        pill.title = [t.shortDescription, t.availability.reason || t.availability.capability].filter(Boolean).join(' · ');
        group.append(pill);
      }
      box.append(group);
    }
    if (s.tool) {
      const details = node('div', null, 'ac-tool-descriptor');
      details.append(node('strong', s.tool));
      const d = s.descriptor;
      if (d) {
        details.append(note(d.summary.shortDescription), note('Permissions · ' + (d.projectPermissions.join(', ') || 'None')),
          note('Approval · ' + (d.summary.requiresApproval ? 'Required' : 'Not required')),
          note('Timeout · ' + (count(d.summary.timeoutSeconds) ? d.summary.timeoutSeconds + ' s' : 'Not specified')),
          note('Cost · ' + d.summary.costClass), node('h5', 'JSON Schema'), node('pre', JSON.stringify(d.definition.parameters, null, 2)));
      } else details.append(note(s.inspectError || 'Loading schema…'));
      box.append(details);
    }
    return box;
  }

  const editionKey = a => JSON.stringify([a.name, a.version, a.sha256.toLowerCase()]);
  function inferredSurface(name, mime) {
    const file = name.toLowerCase(), media = mime.toLowerCase().split(';')[0].trim();
    if (/plugin|mcp-app/i.test(mime) || file.startsWith('ui://') || /(^|[^a-z0-9])plugin([^a-z0-9]|$)/.test(file)) return 'plugin_surface';
    if (file.endsWith('.ipynb') || /ipynb|jupyter/.test(media)) return 'notebook';
    if (/\.(?:step|stp|fcstd|stl)$/.test(file) || /model\/(?:step|stl)/.test(media)) return 'cad_viewer';
    if (/\.(?:pdf|jats|nxml)$/.test(file) || media === 'application/pdf' || media.includes('jats')) return 'paper_reader';
    if (/\.(?:csv|svg|emg)$|(?:^|[-_.])(?:signal|emg|rms)(?:[-_.]|$)/.test(file) || /csv|svg|emg|signal/.test(media)) return 'signal_viewer';
    if (/(^|[^a-z0-9])(?:literature|jats|pubmed|crossref)([^a-z0-9]|$)/.test(file) || media.includes('literature')) return 'paper_reader';
    return 'browser';
  }
  function tiles(s, study) {
    const items = new Map();
    function receipt(r, hint) {
      if (r?.project !== s.args.projectId || !named(r.name) || !named(r.media_type)) return;
      const a = {name: r.name, version: r.version, sha256: r.sha256, mediaType: r.media_type,
        surface: hint || inferredSurface(r.name, r.media_type), verificationState: 'published'};
      if (validArtifact(a)) items.set(editionKey(a), a);
    }
    for (const task of study?.tasks || []) {
      for (const r of task.artifacts || []) receipt(r);
      for (const paper of task.output?.records || []) receipt(paper.edition, 'paper_reader');
    }
    for (const {event} of events(s)) {
      const a = event.artifact;
      if (!a) continue;
      const key = editionKey(a);
      if (event.kind === 'artifact.published' || event.kind === 'evidence.opened'
          || (event.kind === 'verification.completed' && items.has(key))) items.set(key, a);
    }
    return [...items.values()].reverse();
  }
  function timeline(s) {
    const box = section('Execution timeline', 'list-tree');
    if (s.error) {
      box.append(note(s.error));
      const retry = button('Retry', () => { if (!s.loading) void load(s); });
      retry.dataset.cockpitKey = 'retry-history';
      box.firstChild.append(retry);
    }
    const entries = events(s);
    if (!entries.length && !s.error) box.append(note(s.loading ? 'Loading recorded events…' : 'No research events recorded.'));
    const list = node('ol', null, 'ac-event-list');
    for (const {seq, event} of entries) {
      const item = node('li'), details = node('details'), summary = node('summary');
      item.dataset.eventKind = event.kind;
      if (seq != null) item.dataset.eventSeq = String(seq);
      details.dataset.cockpitKey = 'event-' + (seq ?? list.childElementCount + '-history');
      const time = new Date(event.timestampUnixMs);
      const stamp = node('time', time.toLocaleTimeString([], {hour: '2-digit', minute: '2-digit', second: '2-digit'}));
      if (Number.isFinite(time.valueOf())) stamp.dateTime = time.toISOString();
      const botBadge = node('span', workerLabels[event.workerId] || event.workerId, 'ac-event-bot');
      const label = node('span', formatEventSummary(event), 'ac-event-label');
      summary.append(botBadge, label, stamp);
      details.append(summary);
      const target = event.followAiTarget;
      if (target) details.append(note([surfaces[target.target]?.[0], target.followAiAction,
        target.browserTabId || target.pluginId || target.artifactName].filter(Boolean).join(' · ')));
      const raw = node('details', null, 'ac-event-raw');
      raw.append(node('summary', 'Technical details'), node('pre', JSON.stringify(event.payload, null, 2)));
      details.append(raw);
      item.append(details);
      list.append(item);
    }
    box.append(list);
    return box;
  }
  function mount(options) {
    const place = options.always ? 'workspace' : 'flow';
    const body = node('div', null, 'ac-cockpit');
    const panel = {body, options, scope: null, study: null, paint};
    panels.set(place, panel);
    function update(ctx) {
      const sessionId = ctx?.session, projectId = ctx?.projectId;
      panel.study = ctx?.view?.study;
      if ((!panel.study && !options.always) || !named(projectId) || !named(sessionId)) {
        panel.scope = null;
        if (active && !current(active)) active = null;
        body.replaceChildren();
        return;
      }
      if (!active || active.args.projectId !== projectId || active.args.sessionId !== sessionId || active.goal !== panel.study?.goal) {
        active = {args: {projectId, sessionId}, goal: panel.study?.goal, rows: new Map(), history: [],
          online: !!window.__TAURI__?.core?.invoke, pendingOpen: 0, inspectRequest: 0, follow: false};
        if (active.online) {
          void load(active);
          if (active.goal) void discover(active);
        }
      }
      panel.scope = active;
      paint();
    }
    function paint() {
      const s = panel.scope;
      if (!s || !current(s)) return;
      const focusKey = body.contains(document.activeElement) ? document.activeElement.closest('[data-cockpit-key]')?.dataset.cockpitKey : null;
      const expanded = new Set([...body.querySelectorAll('details[open]')].map(d => d.dataset.cockpitKey));
      const stack = section('Surface dock', 'panels-top-left');
      const legacy = s.legacy && options.following;
      const following = legacy ? options.following() : s.follow;
      const follow = button('Follow AI', () => {
        if (following) pause(s);
        else if (legacy) options.setFollow(true);
        else {
          s.follow = true;
          s.owner = place;
          track(s);
        }
        redraw(s);
      }, 'ac-follow-switch');
      follow.dataset.studyAction = 'follow';
      follow.dataset.cockpitKey = 'follow';
      follow.setAttribute('aria-pressed', String(following));
      follow.disabled = !s.online || (s.legacy && !legacy);
      stack.firstChild.append(follow);
      const stamp = note(legacy ? options.followNote?.() : [following ? 'Tracking live editions' : 'Paused · manual selection',
        s.stamp].filter(Boolean).join(' · '));
      stamp.setAttribute('aria-live', 'polite');
      stack.append(stamp);
      const editions = tiles(s, panel.study);
      if (!editions.length) stack.append(note('No editions published or opened.'));
      for (const a of editions) {
        const [surface, glyph] = surfaces[a.surface], tile = node('article', null, 'ac-surface-tile');
        const info = node('div'), meta = node('div', null, 'ac-edition-meta');
        const verb = a.mediaType === 'application/x-athena-bundle' ? 'Save' : 'Open';
        const action = button(verb, () => open(s, a, options, false), 'ac-tile-open');
        action.dataset.cockpitKey = 'edition-' + editionKey(a);
        action.setAttribute('aria-label', verb + ' ' + a.name + ' v' + a.version);
        action.disabled = !s.online;
        tile.dataset.editionName = a.name;
        tile.dataset.surface = a.surface;
        meta.append(node('code', 'v' + a.version), node('code', a.sha256.slice(0, 8)), node('span', verified[a.verificationState]));
        meta.lastChild.dataset.verification = a.verificationState;
        const displayName = shortArtifactName(a.name);
        const titleEl = node('strong', displayName);
        titleEl.title = a.name;
        info.append(node('small', surface), titleEl, meta);
        tile.append(icon(glyph), info, action);
        stack.append(tile);
      }
      body.replaceChildren(renderBotTeam(panel.study), stack, renderTools(s), timeline(s));
      window.lucide?.createIcons({root: body, attrs: {'aria-hidden': 'true'}});
      for (const el of body.querySelectorAll('[data-cockpit-key]')) {
        if (el.tagName === 'DETAILS') el.open = expanded.has(el.dataset.cockpitKey);
        if (el.dataset.cockpitKey === focusKey) (el.matches('details') ? el.firstChild : el).focus({preventScroll: true});
      }
    }
    return {body, update};
  }
  // User selections take precedence, including when an exact-read request is still in flight.
  function manual(event) {
    const s = active;
    if ((!s?.follow && !s?.opening && !panels.get('workspace')?.options.following?.()) || !current(s)) return;
    if (event.target.closest?.('[data-athena-component="tab-item"], [data-athena-action="open-resource"], [data-athena-component="pane-body"], [data-study-stage] button, [data-edition-action], [data-asw-action], [data-asw-tab], [data-asw-close], [data-asw-pane], [data-athena-slot="activity-bar"]')) {
      pause(s);
      redraw(s);
    }
  }
  document.addEventListener('pointerdown', manual, true);
  document.addEventListener('click', manual, true);
  document.addEventListener('keydown', event => {
    if (['ArrowLeft', 'ArrowRight', 'Home', 'End', 'Enter', ' '].includes(event.key)) manual(event);
  }, true);
  window.AthenaResearchCockpit = {mount, routing};

  const preview = document.querySelector('#athena-codex:not([data-native-desktop]) #ac-workbench-slot');
  if (preview) {
    const offline = node('details', null, 'ac-cockpit-offline');
    offline.append(node('summary', 'Live research'), note('Offline preview · no study connected'),
      renderTools({online: false}), timeline({rows: new Map(), history: []}));
    preview.before(offline);
  }
})();
