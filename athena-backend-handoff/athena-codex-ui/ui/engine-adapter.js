/* Engine-neutral UI adapter & Rust Native Engine M1 v1 event projector.
 * Removes Pi-only frontend assumptions by normalizing capabilities across
 * legacy Node/Pi hosts and future Native Rust Engine bridges (PR #38 / PR #40).
 *
 * Honesty & Safety Invariants (per docs/native-engine/frontend-contract.md
 * and crates/athena-runtime/src/lib.rs):
 * - Never synthesize bot handoffs from text deltas, tool calls, or user @mentions.
 * - Never fabricate artifact download handles from tool.completed without a publication receipt.
 * - Keep missing usage/price unknown (null), never coerced to zero, and never double-counted per round.
 * - Reject events with missing session_id or mismatched project_id.
 * - Transition in-flight running tools to terminal status when the enclosing run fails, cancels, or interrupts.
 * - Strip hidden reasoning tags (<think>/<reasoning>) and redact credential tokens from public display text.
 * - Handle unknown event version/kind explicitly without crashing or inventing state.
 */
(() => {
  'use strict';

  const NATIVE_V1_KINDS = Object.freeze([
    'run.started',
    'skill.loaded',
    'workflow.started',
    'workflow.task_started',
    'workflow.task_completed',
    'workflow.task_failed',
    'workflow.task_cancelled',
    'model.requested',
    'model.text_delta',
    'tool.started',
    'tool.completed',
    'tool.failed',
    'model.turn_completed',
    'run.completed',
    'run.failed',
    'run.cancelled',
    'run.interrupted'
  ]);

  function toCapSet(input) {
    const out = new Set();
    if (!input) return out;
    if (Array.isArray(input)) {
      for (const item of input) if (typeof item === 'string' && item) out.add(item);
      return out;
    }
    if (typeof input === 'object') {
      for (const [key, val] of Object.entries(input)) if (val === true) out.add(key);
    }
    return out;
  }

  /**
   * Strip private model reasoning tags and redact credential tokens from public text.
   */
  function redactCredentials(text) {
    return text.replace(/\b(sk-[A-Za-z0-9_-]+|AIza[A-Za-z0-9_-]+)/g, '[redacted-key]')
      .replace(/\bBearer\s+[A-Za-z0-9._~+/=-]+/gi, 'Bearer [redacted-token]');
  }

  function sanitizePublicText(input) {
    const draft = { message: { text: '' }, pending: '', hidden: [], tail: null };
    appendPublicText(draft, String(input ?? ''));
    return redactCredentials(draft.message.text);
  }

  /**
   * Honest Native Desktop Bridge readiness status.
   * Never claims live Rust Native Engine bridge connectivity unless attached.
   */
  function getBridgeStatus(attachedTransport = null) {
    const tauriIpcAvailable = typeof window !== 'undefined' && Boolean(window.__TAURI_INTERNALS__);
    const connected = Boolean(attachedTransport && typeof attachedTransport.subscribe === 'function');
    return Object.freeze({
      nativeBridgeConnected: connected,
      tauriIpcAvailable,
      status: connected ? 'connected' : 'backend_pending',
      reason: connected ? 'Native bridge transport attached.' : 'Native desktop transport is unavailable.'
    });
  }

  /**
   * Normalize host/engine capabilities into an engine-neutral capability object.
   * Supports legacy Node/Pi snapshots, Native M1 descriptors, and disconnected preview mode.
   */
  function resolveCapabilities(source = {}) {
    const src = source && typeof source === 'object' ? source : {};
    const mode = src.mode === 'runtime' ? 'runtime' : src.mode === 'demo' ? 'demo' : 'disconnected';
    const rawCaps = toCapSet(src.capabilities);
    const engineKind = ['native', 'native-m1'].includes(src.engineKind) || rawCaps.has('native_v1')
      ? 'native-m1'
      : mode === 'runtime'
        ? 'legacy-pi'
        : 'disconnected';

    const has = (...tokens) => tokens.some(t => rawCaps.has(t));
    const isLegacy = engineKind === 'legacy-pi';
    const isNativeM1 = engineKind === 'native-m1';

    // Approval capability alias resolution per PR #40:
    // desktop wire token is 'decide_approval'; UI capability flag is 'decideApproval'.
    const approvals = has('decide_approval', 'decideApproval');

    return Object.freeze({
      engineKind,
      engineLabel: isNativeM1 ? 'Athena Native Engine (M1)' : isLegacy ? 'Athena Host (Node/Pi)' : 'Disconnected preview',
      connected: engineKind !== 'disconnected',
      singleAgent: engineKind !== 'disconnected',
      multiBotDelegation: isLegacy ? true : has('team_mode', 'multi_bot_delegation'),
      botRegistry: has('bot_registry'),
      botDirect: has('bot_direct'),
      mentionRouting: has('mention_routing'),
      steering: has('steer_run'),
      scheduler: has('scheduler'),
      persistentBotMemory: has('bot_memory'),
      approvals,
      numericTool: isNativeM1 ? has('numeric_tool') || has('descriptiveStats') && src.modelTools === true : isLegacy,
      mcp: isLegacy ? true : has('mcp'),
      plugins: isLegacy ? true : has('plugins'),
      skills: isLegacy ? true : has('skills'),
      browserLinks: isLegacy ? true : has('system_web_links'),
      files: has('workspace_files'),
      diff: has('workspace_diff'),
      device: has('device_control'),
      computerUse: has('computer_use'),
      codeMode: has('code_mode'),
      activeModel: typeof src.activeModel === 'string' ? src.activeModel : null
    });
  }

  const hasId = value => typeof value === 'string' && value.trim().length > 0;
  const botIdPattern = /^[a-zA-Z0-9._-]{1,128}$/;
  const isPublicCode = value => typeof value === 'string' && /^[a-z0-9_]{1,80}$/.test(value);
  const isRound = value => Number.isSafeInteger(value) && value > 0;
  const terminalStates = {
    'run.completed': 'succeeded', 'run.failed': 'failed',
    'run.cancelled': 'cancelled', 'run.interrupted': 'interrupted'
  };
  const thinkingTags = ['think', 'thinking', 'analysis', 'reasoning'];

  // Hold tag prefixes and quoted attributes across deltas before publishing any text.
  function appendPublicText(draft, text) {
    const flush = () => {
      if (!draft.hidden.length) draft.message.text += draft.pending;
      draft.pending = '';
    };
    for (const ch of text) {
      if (draft.tail) {
        const tail = draft.tail;
        if (tail.quote) {
          if (ch === tail.quote) tail.quote = '';
        } else if (ch === '>') {
          if (tail.closing && draft.hidden.at(-1) === tail.tag) draft.hidden.pop();
          if (!tail.closing && !tail.selfClosing) draft.hidden.push(tail.tag);
          draft.tail = null;
        } else if (ch.trim()) {
          tail.selfClosing = ch === '/';
          if (ch === '"' || ch === "'") tail.quote = ch;
        }
        continue;
      }
      if (ch === '<') {
        flush();
        draft.pending = ch;
      } else if (!draft.pending) {
        if (!draft.hidden.length) draft.message.text += ch;
      } else {
        draft.pending += ch;
        const closing = draft.pending.startsWith('</');
        const name = draft.pending.slice(closing ? 2 : 1).toLowerCase();
        const tag = thinkingTags.find(candidate => candidate === name.slice(0, -1));
        if (tag && (ch === '>' || ch === '/' || !ch.trim())) {
          draft.pending = '';
          if (ch === '>') {
            if (closing && draft.hidden.at(-1) === tag) draft.hidden.pop();
            if (!closing) draft.hidden.push(tag);
          } else {
            draft.tail = { tag, closing, selfClosing: ch === '/', quote: '' };
          }
        } else if (!thinkingTags.some(candidate => candidate.startsWith(name))) {
          flush();
        }
      }
    }
  }

  const validPublicationPin = pin => typeof pin?.name === 'string' &&
    /^[a-zA-Z0-9_-][a-zA-Z0-9._-]{0,179}$/.test(pin.name) && isRound(pin.version) &&
    typeof pin.sha256 === 'string' && /^[a-f0-9]{64}$/.test(pin.sha256);
  const publicationInProject = (receipt, project) => project && validPublicationPin(receipt) && receipt.project === project &&
    typeof receipt.media_type === 'string' && Number.isSafeInteger(receipt.size) && receipt.size >= 0 && receipt.size <= 8 * 1024 * 1024;
  const continuationNames = new Map([
    ['register_hypothesis', /^emg-metrics\.json$/], ['propose_mission', /^experiment-plan\.json$/],
    ['review_proposal', /^mission-[a-f0-9-]{36}-manifest\.json$/], ['run_approved', /^mission-[a-f0-9-]{36}-manifest\.json$/],
    ['continue_manuscript', /^mission-[a-f0-9-]{36}-[1-4]-checkpoint\.json$/], ['review_manuscript', /^paper-[a-f0-9-]{36}-receipt\.json$/],
  ]);

  const sameEdition = (a,b) => ['project','name','version','sha256','size','media_type','session','run']
    .every(key => (a[key] ?? null) === (b[key] ?? null));

  function nextForEdition(next, receipt) {
    if (!continuationNames.get(next?.kind)?.test(receipt.name) || receipt.media_type !== 'application/json') return null;
    const target = next.receipt;
    if (!publicationInProject(target,receipt.project) || !sameEdition(target,receipt)) return null;
    if (next.analysis != null && (next.kind !== 'continue_manuscript' ||
      !publicationInProject(next.analysis,receipt.project) || next.analysis.name !== 'emg-metrics.json' ||
      next.analysis.media_type !== 'application/json')) return null;
    return {kind:next.kind, receipt:{...receipt}, ...(next.analysis ? {analysis:{...next.analysis}} : {})};
  }

  const studyOperations = {emg_analysis:'EMG analysis', literature_search:'Literature search'};
  const paperOperations = {
    paper_outline:'Manuscript outline', paper_plot:'Figure preparation', paper_literature:'Literature synthesis',
    paper_draft:'Manuscript draft', paper_refine:'Manuscript refinement', paper_review:'Manuscript review',
    paper_revision:'Manuscript revision', paper_review_revision:'Revised manuscript review'
  };
  const operationGroups = new Map([['emg_analysis',studyOperations], ['paper_writing',paperOperations]]);
  const reviewDecisions = new Map([['rejected','Draft rejected'],['human_review_required','Human review required']]);
  const workflowTerminal = new Map([
    ['workflow.task_completed', 'succeeded'], ['workflow.task_failed', 'failed'], ['workflow.task_cancelled', 'cancelled']
  ]);

  function describeWorkflowTask(task, bots) {
    const title = task.title;
    if (!title) return null;
    const statuses = {running:'Running', succeeded:'Completed', failed:'Failed', cancelled:'Cancelled', unreported:'No terminal receipt'};
    const status = statuses[task.status];
    if (!status) return null;
    const name = (id,revision) => bots.find(bot => bot.id === id && (!revision || bot.revision === revision))?.name ||
      (id === 'chief' ? 'Chief' : 'Research bot');
    const actor = name(task.botId,task.botRevision);
    const participants = task.delegated ? name(task.leadBotId) + ' → ' + actor : actor;
    return {title, status:reviewDecisions.has(task.editorialStatus) ? status + ' · ' + reviewDecisions.get(task.editorialStatus) : status, participants};
  }

  function applyWorkflowTask(run, event, projectId) {
    const p = event.payload;
    const operations = operationGroups.get(run.workflow);
    if (!operations || !projectId || !Object.hasOwn(operations,p.operation) || !isRound(p.botRevision) ||
        ![p.taskId, p.botId, p.runId, p.sessionId].every(id => hasId(id) && botIdPattern.test(id)) ||
        p.taskId === run.taskId || typeof p.delegated !== 'boolean') return 'invalid_workflow_task';
    const detached = p.delegated || run.workflow === 'paper_writing';
    if (p.delegated !== (p.botId !== run.botId) || detached !== (p.runId !== event.run_id) ||
        detached !== (p.sessionId !== event.session_id)) return 'invalid_workflow_task_scope';

    const task = run.workflowTasks.get(p.taskId);
    if (event.kind === 'workflow.task_started') {
      if (task || [...run.workflowTasks.values()].some(other => other.operation === p.operation ||
          (detached && (other.workerRunId === p.runId || other.workerSessionId === p.sessionId)))) {
        return 'duplicate_workflow_task';
      }
      const dependencies = new Set();
      if (p.inputEditions !== undefined) {
        if (run.workflow !== 'paper_writing' || !Array.isArray(p.inputEditions) || p.inputEditions.length > 32) return 'invalid_workflow_inputs';
        for (const input of p.inputEditions) {
          if (!publicationInProject(input,projectId)) return 'invalid_workflow_inputs';
          const producer = [...run.workflowTasks.values()].find(prior =>
            prior.status === 'succeeded' && prior.editions.some(edition => sameEdition(edition,input)));
          if (!producer) return 'unmatched_workflow_input';
          dependencies.add(producer.id);
        }
      }
      run.workflowTasks.set(p.taskId, {
        id:p.taskId, runId:run.runId, parentTaskId:run.taskId, leadBotId:run.botId, botId:p.botId, botRevision:p.botRevision,
        workerSessionId:p.sessionId, workerRunId:p.runId, operation:p.operation, delegated:p.delegated,
        title:operations[p.operation], seq:event.seq, status:'running', editions:[], dependencies:[...dependencies]
      });
      return null;
    }
    if (!task || task.status !== 'running' || task.botId !== p.botId || task.botRevision !== p.botRevision ||
        task.workerSessionId !== p.sessionId || task.workerRunId !== p.runId || task.delegated !== p.delegated ||
        task.operation !== p.operation) return 'unmatched_workflow_task';
    if (event.kind === 'workflow.task_completed') {
      const isPaper = run.workflow === 'paper_writing';
      const isReview = p.operation === 'paper_review' || p.operation === 'paper_review_revision';
      if (isReview && !reviewDecisions.has(p.editorialStatus)) return 'invalid_editorial_status';
      const editions = p.editions;
      if (!Array.isArray(editions) || !editions.length || editions.length > 32 ||
          !editions.every(receipt => publicationInProject(receipt,projectId) &&
            receipt.session === (isPaper ? p.sessionId : null) && receipt.run === (isPaper ? p.runId : null)) ||
          new Set(editions.map(receipt => JSON.stringify([receipt.name, receipt.version]))).size !== editions.length) {
        return 'invalid_workflow_publications';
      }
      if (isReview) task.editorialStatus = p.editorialStatus;
      task.editions = editions.map(({project,name,version,sha256,size,media_type,run,session}) =>
        ({project,name,version,sha256,size,media_type,run,session}));
    } else {
      if (!isPublicCode(p.code)) return 'invalid_workflow_task_error';
      task.errorCode = p.code;
    }
    task.status = workflowTerminal.get(event.kind);
    task.terminalSeq = event.seq;
    return null;
  }

  function teamMembers(receipt, event) {
    const children = receipt?.children;
    if (receipt?.depth !== 1 || ![1, 2].includes(receipt?.max_parallel) || !Array.isArray(children) ||
      !children.length || children.length > 4) return null;
    const members = [];
    for (const child of children) {
      if (!hasId(child?.bot_id) || child.bot_id === 'chief' || child.bot_id === event.bot_id || !botIdPattern.test(child.bot_id) ||
        !isRound(child.bot_revision) || !hasId(child.session_id) || !hasId(child.task_id) || !hasId(child.run_id) ||
        child.session_id === event.session_id || child.task_id === event.task_id || child.run_id === event.run_id ||
        members.some(member => member.botId === child.bot_id || member.sessionId === child.session_id ||
          member.taskId === child.task_id || member.runId === child.run_id)) return null;
      members.push({
        botId: child.bot_id, revision: child.bot_revision, sessionId: child.session_id,
        taskId: child.task_id, runId: child.run_id, state: 'delegated', text: null, code: null
      });
    }
    return members;
  }

  function settleTeam(members, result, seq) {
    const children = result?.children;
    if (!Array.isArray(children) || children.length > members.length) return;
    for (const member of members) {
      const matches = children.filter(child => child?.bot_id === member.botId && child.bot_revision === member.revision &&
        child.session_id === member.sessionId && child.task_id === member.taskId && child.run_id === member.runId);
      if (matches.length !== 1) continue;
      const child = matches[0];
      if (child.state === 'run.completed' && typeof child.result?.text === 'string') {
        const draft = { message: { text: '' }, pending: '', hidden: [], tail: null };
        appendPublicText(draft, child.result.text);
        if (draft.message.text.trim()) member.text = redactCredentials(draft.message.text);
      } else if (['run.failed', 'run.cancelled', 'run.interrupted', 'not_started', 'result_unavailable'].includes(child.state)) {
        if (isPublicCode(child.result?.code)) member.code = child.result.code;
      } else continue;
      member.state = child.state;
      member.statusSeq = seq;
    }
  }

  const memberStatus = {
    'run.completed': 'succeeded', 'run.failed': 'failed', 'run.cancelled': 'cancelled', 'run.interrupted': 'interrupted'
  };

  function projectTimeline({messages, tools, tasks, teamResults, artifacts, runs}) {
    const entries = [];
    const byRun = new Map(runs.map(run => [run.id, run]));
    const add = (kind, key, seq, {runId, taskId, botId, workerRunId}, details) => {
      entries.push({kind, key, seq, timestamp: null, runId, taskId, botId, workerRunId, ...details});
    };
    for (const message of messages) {
      // Native run outcome summaries belong to the corresponding terminal event.
      if (message.role === 'status') continue;
      const status = message.partial ? (byRun.get(message.runId)?.status === 'running' ? 'streaming' : 'partial') : 'complete';
      add('message', message.id, message.seq, message, {message, status});
    }
    for (const tool of tools) {
      const toolKey = tool.key;
      add('tool-invocation', 'tool-start:' + toolKey, tool.seq, tool, {toolKey, status: 'running'});
      if (tool.terminalSeq) {
        add('tool-result', 'tool-result:' + toolKey, tool.terminalSeq, tool, {toolKey, status: tool.status, errorCode: tool.errorCode});
      }
    }
    const editionKeys = new Set();
    function addArtifact(receipt, seq, owner) {
      const key = 'edition:' + JSON.stringify([owner.runId, receipt.name, receipt.version, receipt.sha256]);
      if (editionKeys.has(key)) return;
      editionKeys.add(key);
      add('artifact', key, seq, owner, {receipt, status: 'published'});
    }
    for (const task of tasks) {
      if (!task.parentTaskId) continue;
      const key = JSON.stringify([task.runId, task.id]);
      const owner = {...task, taskId: task.id};
      add(task.delegated ? 'agent-delegation' : 'agent-status', 'task-start:' + key, task.seq, owner,
        {status: task.teamToolKey ? 'delegated' : 'running', parentTaskId: task.parentTaskId});
      const statusSeq = task.terminalSeq || task.statusSeq;
      if (statusSeq) {
        add('agent-status', 'task-status:' + key, statusSeq, owner,
          {status: task.status, parentTaskId: task.parentTaskId, errorCode: task.errorCode});
      }
      for (const receipt of task.editions) addArtifact(receipt, task.terminalSeq, owner);
    }
    for (const result of teamResults) {
      const id = 'team-message:' + JSON.stringify([result.runId, result.taskId]);
      const message = {...result, id, role: 'assistant', speakerBotId: result.botId, partial: false};
      add('message', id, result.seq, {...result, workerRunId: result.childRunId}, {message, status: 'complete'});
    }
    for (const artifact of artifacts) {
      const run = byRun.get(artifact.runId);
      addArtifact(artifact.receipt, artifact.seq, {...artifact, botId: run?.botId});
    }
    for (const run of runs) {
      if (!run.terminalSeq) continue;
      const kind = run.status === 'failed' ? 'error' : 'task-completion';
      add(kind, 'run-outcome:' + run.id, run.terminalSeq, {...run, runId: run.id}, {
        status: run.status, errorCode: run.errorCode || run.interruptedReason,
        summary: run.summary
      });
    }
    return entries.sort((a, b) => a.seq - b.seq);
  }

  function createNativeV1Projector(options = {}) {
    const dbId = String(options.dbId || 'default');
    const projectId = hasId(options.projectId) ? options.projectId : null;
    let sessionId = hasId(options.sessionId) ? options.sessionId : null;
    let lastAppliedSeq = Number.isSafeInteger(options.afterSeq) && options.afterSeq >= 0 ? options.afterSeq : 0;
    let needsReplayFrom = null;
    let gapTarget = 0;
    const messages = [];
    const runs = new Map();
    const tools = new Map();
    const diagnostics = [];
    const publications = [];

    function reject(event, code, details = {}) {
      diagnostics.push({ level: 'warn', code, seq: event?.seq, ...details });
      return { applied: false, reason: code };
    }

    function apply(event) {
      if (!event || typeof event !== 'object') return reject(event, 'malformed_event');
      if (event.session_id === '') return reject(event, 'missing_session_id');
      if (projectId && event.project_id != null && event.project_id !== projectId) return reject(event, 'wrong_project');
      if (!hasId(event.session_id) || !hasId(event.run_id) || !hasId(event.task_id) ||
        !hasId(event.bot_id) || !botIdPattern.test(event.bot_id) || (event.bot_id === 'chief' && event.task_id !== event.run_id)) {
        return reject(event, 'invalid_identity');
      }
      if (sessionId && event.session_id !== sessionId) return { applied: false, reason: 'wrong_session' };
      if (!isRound(event.seq)) return reject(event, 'invalid_sequence');
      if (event.seq <= lastAppliedSeq) return { applied: false, reason: 'duplicate' };
      if (event.version !== 1) return reject(event, 'unknown_version', { version: event.version });
      if (event.seq > lastAppliedSeq + 1) {
        needsReplayFrom ??= lastAppliedSeq;
        gapTarget = Math.max(gapTarget, event.seq);
        reject(event, 'sequence_gap', { expected: lastAppliedSeq + 1, received: event.seq });
        return { applied: false, reason: 'gap', needsReplayFrom };
      }

      sessionId ||= event.session_id;
      lastAppliedSeq = event.seq;
      if (lastAppliedSeq >= gapTarget) needsReplayFrom = null;
      if (!NATIVE_V1_KINDS.includes(event.kind)) return reject(event, 'unknown_kind', { kind: event.kind });
      const payload = event.payload;
      if (!payload || typeof payload !== 'object' || Array.isArray(payload)) return reject(event, 'invalid_payload');

      const runId = event.run_id;
      const taskId = event.task_id;
      const round = payload.round;
      const run = runs.get(runId);
      if (event.kind === 'run.started') {
        const message = payload.message;
        const directTool = payload.source === 'direct' && event.bot_id === 'chief' && message == null &&
          typeof payload.tool === 'string' && /^[a-zA-Z0-9_-]{1,128}$/.test(payload.tool) ? payload.tool : null;
        const continuation = payload.continuation === true && message === undefined && payload.label === 'Resume autonomous research';
        const prompt = directTool || (continuation ? payload.label : typeof message === 'string' ? message : message?.role === 'user' ? message.content : null);
        if (run || typeof prompt !== 'string') return reject(event, 'invalid_run_start');
        runs.set(runId, {
          runId, taskId, botId: event.bot_id, status: 'running', mode: 'single', firstSeq: event.seq, directTool,
          goal: sanitizePublicText(prompt).slice(0, 180),
          workflowTasks: new Map(), rounds: new Map(), drafts: new Map(), tools: new Set(), usageByRound: new Map(),
          errorCode: null, interruptedReason: null
        });
        if (!directTool && !continuation) messages.push({
          id: 'native-user-' + runId + '-' + event.seq, role: 'user', speakerBotId: null,
          runId, taskId, botId: event.bot_id, seq: event.seq, text: prompt, partial: false
        });
        return { applied: true, seq: event.seq };
      }

      if (!run || run.status !== 'running') return reject(event, 'inactive_run');
      if (run.botId !== event.bot_id || run.taskId !== taskId) return reject(event, 'run_identity_changed');
      if (event.kind === 'skill.loaded') {
        if (payload.sessionId !== event.session_id || payload.runId !== runId || payload.taskId !== taskId ||
          (projectId && payload.projectId !== projectId) || !hasId(payload.skillId) ||
          !['loaded', 'limited'].includes(payload.status)) return reject(event, 'invalid_skill_receipt');
        return { applied: true, seq: event.seq };
      }
      if (event.kind === 'workflow.started') {
        const source = payload.source;
        if (run.workflow || !operationGroups.has(payload.stage) || !validPublicationPin(source) || (source.project != null && source.project !== projectId)) return reject(event,'invalid_workflow_start');
        run.workflow = payload.stage;
        const prompt = messages.find(item => item.role === 'user' && item.runId === runId);
        if (prompt) prompt.workflow = {stage:payload.stage, source:{name:source.name,version:source.version,sha256:source.sha256}};
        return {applied:true,seq:event.seq};
      }
      if (event.kind.startsWith('workflow.task_')) {
        const error = applyWorkflowTask(run, event, projectId);
        return error ? reject(event,error) : {applied:true,seq:event.seq};
      }
      const direct = run.directTool != null;
      if (direct && !event.kind.startsWith('run.') &&
        (!['tool.started','tool.failed'].includes(event.kind) || payload.source !== 'direct' || payload.name !== run.directTool)) {
        return reject(event, 'invalid_direct_tool');
      }
      const callId = direct ? runId : payload.id;
      if (!direct && !event.kind.startsWith('run.') && !isRound(round)) return reject(event, 'invalid_round');
      if (event.kind.startsWith('tool.') && (!hasId(callId) || !hasId(payload.name))) return reject(event, 'invalid_tool_identity');

      function finishRound(roundNumber) {
        const draft = run.drafts.get(roundNumber);
        if (draft) {
          draft.message.partial = false;
        }
        const entry = run.rounds.get(roundNumber);
        if (entry) {
          entry.completed = true;
          if (Number.isSafeInteger(payload.tool_calls) && payload.tool_calls >= 0) entry.toolCalls = payload.tool_calls;
        }
        const usage = run.usageByRound.get(roundNumber) || {};
        const counts = payload.usage;
        for (const [key, field] of [['input', 'inputTokens'], ['output', 'outputTokens']]) {
          const count = counts?.[key + '_tokens'] ?? counts?.[key];
          if (usage[field] == null && Number.isSafeInteger(count) && count >= 0) usage[field] = count;
        }
        run.usageByRound.set(roundNumber, usage);
      }

      function recordMcpAudit(name, result) {
        const audit = result?.audit;
        if (/^mcp_[0-9]+_/.test(name) && publicationInProject(audit, projectId) &&
          /^mcp-call-[a-f0-9-]{36}\.json$/.test(audit.name) && audit.media_type === 'application/json' &&
          audit.session === sessionId && audit.run === runId) {
          publications.push({receipt:{...audit}, runId, taskId, seq:event.seq});
        }
      }

      switch (event.kind) {
        case 'model.requested':
          if (!hasId(payload.provider) || !hasId(payload.model)) return reject(event, 'invalid_model');
          if (payload.context_policy === 'team-v1') run.mode = 'team';
          if (!run.rounds.has(round)) run.rounds.set(round, { round, provider: payload.provider, model: payload.model, toolCalls: 0, completed: false });
          break;
        case 'model.text_delta': {
          if (typeof payload.text !== 'string') return reject(event, 'invalid_text');
          let draft = run.drafts.get(round);
          if (!draft) {
            const message = {
              id: 'native-assistant-' + runId + '-r' + round, role: 'assistant', speakerBotId: run.botId,
              runId, taskId, botId: run.botId, round, seq: event.seq, text: '', partial: true
            };
            draft = { message, pending: '', hidden: [], tail: null };
            run.drafts.set(round, draft);
            messages.push(message);
          }
          appendPublicText(draft, payload.text);
          break;
        }
        case 'tool.started':
        case 'tool.completed':
        case 'tool.failed': {
          const key = direct ? runId : runId + ':' + round + ':' + callId;
          const current = tools.get(key);
          if (event.kind === 'tool.started') {
            if (current) return reject(event, 'duplicate_tool_start');
            const members = run.mode === 'team' && payload.name === 'delegate_team' ? teamMembers(payload.team, event) : null;
            tools.set(key, {
              key, id: callId, runId, taskId, botId: run.botId, round, seq: event.seq, name: payload.name,
              status: 'running', result: null, errorCode: null, artifactHandle: null, members
            });
            run.tools.add(key);
          } else {
            if (!current || current.status !== 'running' || current.name !== payload.name) return reject(event, 'unmatched_tool_receipt');
            if (event.kind === 'tool.completed') {
              if (payload.result == null) return reject(event, 'missing_tool_result');
              current.status = 'succeeded';
              const editions = payload.source === 'study' && payload.workflowReceipt?.editions;
              if (Array.isArray(editions) && editions.length <= 32) {
                for (const receipt of editions) {
                  if (publicationInProject(receipt, projectId) && receipt.run === runId && receipt.session === sessionId) {
                    publications.push({receipt:{...receipt}, runId, taskId, seq:event.seq});
                  }
                }
              }
              recordMcpAudit(current.name, payload.result);
              if (current.name !== 'delegate_team') current.result = payload.result;
              else if (current.members) {
                settleTeam(current.members, payload.result, event.seq);
                current.completedSeq = event.seq;
              }
            } else {
              current.status = 'failed';
              current.errorCode = isPublicCode(payload.code) ? payload.code : 'tool_failed';
            }
            current.terminalSeq = event.seq;
          }
          break;
        }
        case 'model.turn_completed':
          finishRound(round);
          break;
        case 'run.completed':
        case 'run.failed':
        case 'run.cancelled':
        case 'run.interrupted': {
          if (direct && event.kind === 'run.completed') {
            if (payload.source !== 'direct' || payload.name !== run.directTool) return reject(event,'invalid_direct_tool');
            const tool = tools.get(runId);
            if (!tool || tool.status !== 'running') return reject(event,'unmatched_tool_receipt');
            Object.assign(tool, {status:'succeeded', result:payload.result, terminalSeq:event.seq});
            recordMcpAudit(tool.name, payload.result);
          }
          run.status = terminalStates[event.kind];
          run.terminalSeq = event.seq;
          const editions = payload.workflowReceipt?.editions;
          if (Array.isArray(editions) && editions.length <= 32) {
            for (const receipt of editions) {
              if (!publicationInProject(receipt,projectId) || (direct && (receipt.run !== runId || receipt.session !== sessionId))) continue;
              const audit = receipt.name === 'mcp-call-' + runId + '.json' && receipt.run === runId && receipt.session === sessionId;
              if (run.status !== 'succeeded' && !audit) continue;
              const next = run.status === 'succeeded' && nextForEdition(payload.workflowReceipt.next, receipt);
              publications.push({receipt:{...receipt}, runId, taskId, seq:event.seq, ...(next ? {next} : {})});
            }
          }
          if (typeof payload.summary === 'string' && (editions || run.status !== 'succeeded')) {
            const text = sanitizePublicText(payload.summary);
            if (text.trim()) {
              run.summary = text;
              messages.push({ id: 'native-outcome-' + runId, role: 'status', speakerBotId: null,
                runId, taskId, seq: event.seq, text, partial: false });
            }
          }
          if (run.status === 'succeeded') {
            if (!direct) finishRound(isRound(round) ? round : Math.max(1, ...run.rounds.keys(), ...run.drafts.keys(), ...run.usageByRound.keys()));
            for (const draft of run.drafts.values()) draft.message.partial = false;
          } else {
            if (run.status === 'interrupted') run.interruptedReason = isPublicCode(payload.reason) ? payload.reason : 'writer_lost';
            else run.errorCode = isPublicCode(payload.code) ? payload.code : run.status;
          }
          for (const task of run.workflowTasks.values()) {
            if (task.status === 'running') {
              task.status = 'unreported';
              task.statusSeq = event.seq;
            }
          }
          for (const key of run.tools) {
            const tool = tools.get(key);
            if (tool.status === 'running') {
              tool.status = run.status === 'succeeded' ? 'stopped' : run.status;
              tool.errorCode = run.errorCode || run.interruptedReason;
            }
            for (const member of tool.members || []) {
              if (member.state !== 'delegated') continue;
              member.state = 'unreported';
              member.statusSeq = event.seq;
            }
          }
          break;
        }
      }
      return { applied: true, seq: event.seq };
    }

    function summarizeRun(run) {
      const usage = { inputTokens: null, outputTokens: null };
      for (const counts of run.usageByRound.values()) {
        for (const field of Object.keys(usage)) {
          if (counts[field] != null) usage[field] = (usage[field] ?? 0) + counts[field];
        }
      }
      const rounds = [...run.rounds.values()].map(round => ({ ...round }));
      return {
        id: run.runId, botId: run.botId, taskId: run.taskId, mode: run.mode, goal: run.goal,
        status: run.status, botStatus: run.status === 'succeeded' ? 'completed' : run.status,
        errorCode: run.errorCode, interruptedReason: run.interruptedReason, usage, rounds,
        firstSeq: run.firstSeq, terminalSeq: run.terminalSeq, model: rounds.at(-1)?.model ?? null, summary: run.summary
      };
    }

    function getState() {
      const runList = [...runs.values()];
      const state = {
        engineKind: 'native-m1', dbId, projectId, sessionId, lastAppliedSeq, needsReplayFrom,
        run: runList.length ? summarizeRun(runList.at(-1)) : null,
        runs: runList.map(summarizeRun),
        tasks: runList.flatMap(run => [{
          id: run.taskId, runId: run.runId, parentTaskId: null, botId: run.botId,
          title: run.directTool || ([...run.tools].some(key => tools.get(key)?.members?.length) ? 'Research team run' : run.botId === 'chief' ? 'Chief run' : 'Research bot run'),
          status: run.status, mode: run.mode, dependencies: [], seq: run.firstSeq, terminalSeq: run.terminalSeq,
          model: [...run.rounds.values()].at(-1)?.model ?? null, inputSummary: run.goal,
          outputSummary: redactCredentials(run.summary || [...run.drafts.values()].at(-1)?.message.text || '').trim().slice(0, 180),
          errorCode: run.errorCode || run.interruptedReason
        }, ...[...run.workflowTasks.values()].map(task => ({
          ...task, dependencies: [...task.dependencies], editions:task.editions.map(receipt => ({...receipt}))
        })), ...[...run.tools].flatMap(key => {
          const tool = tools.get(key);
          return (tool.members || []).map(member => ({
            id: member.taskId, runId: run.runId, parentTaskId: run.taskId, leadBotId: run.botId,
            botId: member.botId, botRevision: member.revision, workerRunId: member.runId, workerSessionId: member.sessionId,
            title: 'Delegated research task', delegated: true, teamToolKey: tool.key, seq: tool.seq,
            status: memberStatus[member.state] ?? member.state, statusSeq: member.statusSeq,
            model: null, errorCode: member.code, outputSummary: member.text, dependencies: [], editions: []
          }));
        })]),
        messages: messages.filter(message => message.text.trim()).map(message => ({ ...message, text: redactCredentials(message.text) })),
        tools: [...tools.values()].map(tool => ({ ...tool, members: tool.members?.map(member => ({ ...member })) || null })),
        teamResults: [...tools.values()].filter(tool => tool.completedSeq).flatMap(tool => (tool.members || [])
          .filter(child => child.state === 'run.completed' && child.text)
          .map(child => ({ runId: tool.runId, childRunId: child.runId, taskId: child.taskId, botId: child.botId,
            sessionId: child.sessionId, seq: tool.completedSeq, status: 'completed', text: child.text }))),
        artifacts: publications.map(item => ({ ...item, receipt: { ...item.receipt },
          ...(item.next ? {next:{kind:item.next.kind,receipt:{...item.next.receipt},...(item.next.analysis ? {analysis:{...item.next.analysis}} : {})}} : {}) })),
        approvals: [],
        diagnostics: diagnostics.map(diagnostic => ({ ...diagnostic }))
      };
      return { ...state, timeline: projectTimeline(state) };
    }

    function applyReplayBatch(batch) {
      let appliedCount = 0;
      for (const event of [...batch].sort((a, b) => a.seq - b.seq)) {
        if (apply(event).applied) appliedCount++;
      }
      return { appliedCount, lastAppliedSeq, needsReplayFrom };
    }

    function applyNdjson(ndjson) {
      let appliedCount = 0;
      for (const line of String(ndjson).split(/\r?\n/)) {
        if (!line.trim()) continue;
        let event;
        try { event = JSON.parse(line); }
        catch { reject(null, 'invalid_json_line'); continue; }
        if (apply(event).applied) appliedCount++;
      }
      return { appliedCount, lastAppliedSeq, needsReplayFrom };
    }
    return Object.freeze({ apply, applyNdjson, applyReplayBatch, getState, getCursor: () => lastAppliedSeq });
  }

  window.AthenaEngineAdapter = Object.freeze({
    NATIVE_V1_KINDS,
    resolveCapabilities,
    sanitizePublicText,
    describeWorkflowTask,
    getBridgeStatus,
    createNativeV1Projector
  });
})();
