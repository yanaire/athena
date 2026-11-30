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
  function sanitizePublicText(input) {
    let text = String(input ?? '');
    text = text.replace(/<(think|reasoning)\b[^>]*>[\s\S]*?<\/\1>/gi, '');
    text = text.replace(/\b(sk-[A-Za-z0-9_-]{12,}|AIza[A-Za-z0-9_-]{16,})\b/g, '[redacted-key]');
    text = text.replace(/\bBearer\s+[A-Za-z0-9._-]{12,}\b/gi, 'Bearer [redacted-token]');
    return text;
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
      reason: connected ? 'Native bridge transport attached.' : 'Native Desktop Bridge arrives in M6.'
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
    const engineKind = src.engineKind === 'native-m1' || rawCaps.has('native_v1')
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
      multiBotDelegation: isLegacy ? true : has('multi_bot_delegation'),
      botRegistry: has('bot_registry'),
      mentionRouting: has('mention_routing'),
      steering: has('steer_run'),
      scheduler: has('scheduler'),
      persistentBotMemory: has('bot_memory'),
      approvals,
      numericTool: isNativeM1 ? has('numeric_tool') : isLegacy,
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

  /**
   * Stateful projector for Rust Native Engine M1 v1 NDJSON events.
   * Deduplicates by (dbId, session_id, seq), enforces contiguous sequence discipline
   * and full gap replay recovery, prevents per-round token double counting, settles
   * in-flight tools on terminal run states, and sanitizes hidden reasoning/secrets.
   */
  function createNativeV1Projector(options = {}) {
    const dbId = String(options.dbId || 'default');
    const sessionId = typeof options.sessionId === 'string' && options.sessionId ? options.sessionId : null;
    const projectId = typeof options.projectId === 'string' && options.projectId ? options.projectId : null;

    let lastAppliedSeq = Number.isInteger(options.afterSeq) && options.afterSeq >= 0 ? options.afterSeq : 0;
    let needsReplayFrom = null;
    let gapTargetSeq = null;
    const seenKeys = new Set();
    const messages = [];
    const runs = new Map();
    const tools = [];
    const toolIndex = new Map();
    const diagnostics = [];

    function ensureRun(event) {
      let run = runs.get(event.run_id);
      if (!run) {
        run = {
          runId: event.run_id,
          taskId: event.task_id || event.run_id,
          botId: event.bot_id || 'chief',
          status: 'running',
          botStatus: 'running',
          rounds: [],
          draftByRound: new Map(),
          rawDraftByRound: new Map(),
          accountedUsageRounds: new Set(),
          usage: { inputTokens: null, outputTokens: null },
          errorCode: null,
          interruptedReason: null
        };
        runs.set(event.run_id, run);
      }
      return run;
    }

    function addUsageOnce(run, round, usage) {
      if (!usage || typeof usage !== 'object') return;
      const roundKey = Number.isInteger(round) ? round : 'run-final';
      if (run.accountedUsageRounds.has(roundKey)) return;
      const inp = Number.isFinite(usage.input_tokens) ? usage.input_tokens : Number.isFinite(usage.input) ? usage.input : null;
      const out = Number.isFinite(usage.output_tokens) ? usage.output_tokens : Number.isFinite(usage.output) ? usage.output : null;
      if (inp == null && out == null) return;
      run.accountedUsageRounds.add(roundKey);
      if (inp != null) run.usage.inputTokens = (run.usage.inputTokens ?? 0) + inp;
      if (out != null) run.usage.outputTokens = (run.usage.outputTokens ?? 0) + out;
    }

    function settleRunningTools(runId, terminalStatus, errorCode) {
      for (const tool of tools) {
        if (tool.runId === runId && tool.status === 'running') {
          tool.status = terminalStatus;
          tool.errorCode = tool.errorCode || errorCode;
        }
      }
    }

    function apply(event) {
      if (!event || typeof event !== 'object') {
        diagnostics.push({ level: 'error', code: 'malformed_event', message: 'Ignored non-object native event.' });
        return { applied: false, reason: 'malformed' };
      }

      if (event.version !== 1) {
        diagnostics.push({ level: 'warn', code: 'unknown_version', version: event.version, seq: event.seq });
        return { applied: false, reason: 'unknown_version' };
      }

      if (typeof event.session_id !== 'string' || !event.session_id.trim()) {
        diagnostics.push({ level: 'error', code: 'missing_session_id', seq: event.seq });
        return { applied: false, reason: 'missing_session_id' };
      }

      if (projectId && typeof event.project_id === 'string' && event.project_id && event.project_id !== projectId) {
        diagnostics.push({ level: 'warn', code: 'wrong_project', projectId: event.project_id, seq: event.seq });
        return { applied: false, reason: 'wrong_project' };
      }

      if (sessionId && event.session_id !== sessionId) {
        return { applied: false, reason: 'wrong_session' };
      }

      if (!Number.isInteger(event.seq) || event.seq < 1) {
        diagnostics.push({ level: 'error', code: 'invalid_sequence', seq: event.seq });
        return { applied: false, reason: 'invalid_sequence' };
      }

      const dedupeKey = dbId + ':' + event.session_id + ':' + event.seq;
      if (seenKeys.has(dedupeKey) || event.seq <= lastAppliedSeq) {
        return { applied: false, reason: 'duplicate' };
      }

      if (event.seq > lastAppliedSeq + 1) {
        if (needsReplayFrom == null) needsReplayFrom = lastAppliedSeq;
        gapTargetSeq = Math.max(gapTargetSeq ?? 0, event.seq);
        diagnostics.push({ level: 'warn', code: 'sequence_gap', expected: lastAppliedSeq + 1, received: event.seq });
        return { applied: false, reason: 'gap', needsReplayFrom };
      }

      if (!NATIVE_V1_KINDS.includes(event.kind)) {
        seenKeys.add(dedupeKey);
        lastAppliedSeq = event.seq;
        if (gapTargetSeq != null && lastAppliedSeq >= gapTargetSeq) { needsReplayFrom = null; gapTargetSeq = null; }
        diagnostics.push({ level: 'warn', code: 'unknown_kind', kind: String(event.kind || ''), seq: event.seq });
        return { applied: false, reason: 'unknown_kind' };
      }

      const payload = event.payload && typeof event.payload === 'object' ? event.payload : {};
      const run = ensureRun(event);

      switch (event.kind) {
        case 'run.started': {
          run.status = 'running';
          run.botStatus = 'running';
          messages.push({
            id: 'native-user-' + event.run_id + '-' + event.seq,
            role: 'user',
            speakerBotId: null,
            runId: event.run_id,
            taskId: run.taskId,
            text: String(payload.message ?? ''),
            partial: false
          });
          break;
        }
        case 'model.requested': {
          const round = Number.isInteger(payload.round) ? payload.round : run.rounds.length + 1;
          run.rounds.push({ round, provider: String(payload.provider || ''), model: String(payload.model || ''), toolCalls: 0, completed: false });
          break;
        }
        case 'model.text_delta': {
          const round = Number.isInteger(payload.round) ? payload.round : 1;
          const chunk = String(payload.text ?? '');
          const prevRaw = run.rawDraftByRound.get(round) || '';
          const nextRaw = prevRaw + chunk;
          run.rawDraftByRound.set(round, nextRaw);
          let msg = run.draftByRound.get(round);
          if (!msg) {
            msg = {
              id: 'native-assistant-' + event.run_id + '-r' + round,
              role: 'assistant',
              speakerBotId: run.botId || 'chief',
              runId: event.run_id,
              taskId: run.taskId,
              round,
              text: '',
              partial: true
            };
            run.draftByRound.set(round, msg);
            messages.push(msg);
          }
          msg.text = sanitizePublicText(nextRaw);
          break;
        }
        case 'tool.started': {
          const round = Number.isInteger(payload.round) ? payload.round : 1;
          const key = event.run_id + ':' + round + ':' + String(payload.id || event.seq);
          const rec = {
            key,
            id: String(payload.id || key),
            runId: event.run_id,
            taskId: run.taskId,
            round,
            name: String(payload.name || 'tool'),
            status: 'running',
            result: null,
            errorCode: null,
            // Per PR #40: tool receipts are NEVER downloadable artifacts without a separate publication receipt.
            artifactHandle: null
          };
          toolIndex.set(key, rec);
          tools.push(rec);
          break;
        }
        case 'tool.completed': {
          const round = Number.isInteger(payload.round) ? payload.round : 1;
          const key = event.run_id + ':' + round + ':' + String(payload.id || '');
          const rec = toolIndex.get(key);
          if (rec) {
            rec.status = 'succeeded';
            rec.result = payload.result ?? null;
          }
          break;
        }
        case 'tool.failed': {
          const round = Number.isInteger(payload.round) ? payload.round : 1;
          const key = event.run_id + ':' + round + ':' + String(payload.id || '');
          const rec = toolIndex.get(key);
          if (rec) {
            rec.status = 'failed';
            rec.errorCode = String(payload.code || 'tool_failed');
          } else {
            const failed = {
              key,
              id: String(payload.id || key),
              runId: event.run_id,
              taskId: run.taskId,
              round,
              name: String(payload.name || 'tool'),
              status: 'failed',
              result: null,
              errorCode: String(payload.code || 'tool_failed'),
              artifactHandle: null
            };
            toolIndex.set(key, failed);
            tools.push(failed);
          }
          break;
        }
        case 'model.turn_completed': {
          const round = Number.isInteger(payload.round) ? payload.round : run.rounds.length || 1;
          const entry = run.rounds.find(r => r.round === round);
          if (entry) {
            entry.toolCalls = Number.isInteger(payload.tool_calls) ? payload.tool_calls : 0;
            entry.completed = true;
          }
          addUsageOnce(run, round, payload.usage);
          const draft = run.draftByRound.get(round);
          if (draft) draft.partial = false;
          break;
        }
        case 'run.completed': {
          const round = Number.isInteger(payload.round) ? payload.round : run.rounds.at(-1)?.round ?? null;
          run.status = 'succeeded';
          run.botStatus = 'completed';
          addUsageOnce(run, round, payload.usage);
          for (const draft of run.draftByRound.values()) draft.partial = false;
          break;
        }
        case 'run.failed': {
          run.status = 'failed';
          run.botStatus = 'failed';
          run.errorCode = String(payload.code || 'run_failed');
          settleRunningTools(event.run_id, 'failed', run.errorCode);
          break;
        }
        case 'run.cancelled': {
          run.status = 'cancelled';
          run.botStatus = 'cancelled';
          run.errorCode = String(payload.code || 'cancelled');
          settleRunningTools(event.run_id, 'cancelled', run.errorCode);
          break;
        }
        case 'run.interrupted': {
          run.status = 'interrupted';
          run.botStatus = 'interrupted';
          run.interruptedReason = String(payload.reason || 'writer_lost');
          settleRunningTools(event.run_id, 'interrupted', run.interruptedReason);
          break;
        }
      }

      seenKeys.add(dedupeKey);
      lastAppliedSeq = event.seq;
      if (gapTargetSeq != null && lastAppliedSeq >= gapTargetSeq) {
        needsReplayFrom = null;
        gapTargetSeq = null;
      }
      return { applied: true, seq: event.seq };
    }

    function applyNdjson(ndjsonText) {
      let appliedCount = 0;
      const lines = String(ndjsonText ?? '').split(/\r?\n/).filter(l => l.trim());
      for (const line of lines) {
        try {
          const parsed = JSON.parse(line);
          if (apply(parsed).applied) appliedCount += 1;
        } catch (_) {
          diagnostics.push({ level: 'error', code: 'invalid_json_line' });
        }
      }
      return { appliedCount, lastAppliedSeq, needsReplayFrom };
    }

    function applyReplayBatch(batch) {
      const sorted = (Array.isArray(batch) ? [...batch] : []).sort((a, b) => (a?.seq ?? 0) - (b?.seq ?? 0));
      let appliedCount = 0;
      for (const item of sorted) {
        if (apply(item).applied) appliedCount += 1;
      }
      return { appliedCount, lastAppliedSeq, needsReplayFrom };
    }

    function getState() {
      const runList = [...runs.values()];
      const activeRun = runList.at(-1) || null;
      return {
        engineKind: 'native-m1',
        dbId,
        projectId,
        sessionId,
        lastAppliedSeq,
        needsReplayFrom,
        run: activeRun ? {
          id: activeRun.runId,
          status: activeRun.status,
          botStatus: activeRun.botStatus,
          errorCode: activeRun.errorCode,
          interruptedReason: activeRun.interruptedReason,
          usage: { ...activeRun.usage },
          rounds: activeRun.rounds.map(r => ({ ...r }))
        } : null,
        tasks: runList.map(r => ({
          id: r.taskId,
          parentTaskId: null,
          botId: r.botId,
          title: 'Chief run',
          status: r.status,
          dependencies: []
        })),
        messages: messages.map(m => ({ ...m })),
        tools: tools.map(t => ({ ...t })),
        // Per PR #40: M1 produces tool receipts, never published downloadable artifacts.
        artifacts: [],
        approvals: [],
        diagnostics: diagnostics.map(d => ({ ...d }))
      };
    }

    return Object.freeze({
      apply,
      applyNdjson,
      applyReplayBatch,
      getState,
      getCursor: () => lastAppliedSeq
    });
  }

  window.AthenaEngineAdapter = Object.freeze({
    NATIVE_V1_KINDS,
    sanitizePublicText,
    getBridgeStatus,
    resolveCapabilities,
    createNativeV1Projector
  });
})();
