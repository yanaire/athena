/* Public conversation messages and observed actions in their original order.
 * Context links work to a turn; it is not a message identity. Hidden reasoning
 * and raw tool results are never used as progress descriptions.
 */
(() => {
  'use strict';
  const text = content => typeof content === 'string' ? content : (Array.isArray(content) ? content : []).filter(block => block?.type === 'text').map(block => String(block.text || '')).join('\n');
  const context = value => value && typeof value.runId === 'string' && typeof value.attemptId === 'string' ? Object.fromEntries(['projectId', 'sessionId', 'runId', 'taskId', 'parentTaskId', 'agentSessionId', 'attemptId'].filter(key => typeof value[key] === 'string' || key === 'parentTaskId' && value[key] === null).map(key => [key, value[key]])) : null;
  const timestamp = value => Number.isFinite(value) ? value : typeof value === 'string' && Number.isFinite(Date.parse(value)) ? Date.parse(value) : null;
  const archiveStopLabel = Object.freeze({ pending: 'Pending when archived', length: 'Length limit', toolUse: 'Tool use', error: 'Response error', aborted: 'Response aborted', deferred: 'Response deferred' });
  const attachmentNames = value => (Array.isArray(value) ? value : []).filter(file => file && typeof file.name === 'string' && file.name).map(file => ({ name: file.name }));

  function mount(host, options = {}) {
    const view = window.AthenaPiSessionView.mount(host, { ...options, managedLayout: true });
    const nodes = new Map(), tools = new Map(), activities = new Map();
    let entries = [], generation = 0, userCounter = 0, lastObservedOrder = 0, pendingUser = null, liveOwner = null, liveKeys = new Set(), destroyed = false, error = null;

    function toolRecord(block, owner, status = 'queued') {
      return { id: block.id, toolCallId: block.id, toolName: block.name || 'custom', args: block.arguments || {}, status, active: status === 'running', output: '', athena: owner };
    }
    function assign(node, owner) {
      for (const key of ['runId', 'taskId', 'attemptId']) {
        if (owner?.[key]) node.dataset[key] = owner[key]; else delete node.dataset[key];
      }
    }
    const rawTextCache = new WeakMap();
    const copyFeedbackTimers = new WeakMap();
    const exportUrls = new Set();

    function exportMarkdown(value, label = 'athena-response') {
      try {
        const blob = new Blob([String(value ?? '')], { type: 'text/markdown;charset=utf-8' });
        const url = URL.createObjectURL(blob);
        exportUrls.add(url);
        const a = document.createElement('a');
        a.href = url;
        a.download = label.replace(/[^a-z0-9-_]+/gi, '-').toLowerCase() + '.md';
        a.click();
        setTimeout(() => { URL.revokeObjectURL(url); exportUrls.delete(url); }, 1000);
        options.toast?.('Exported Markdown response.');
      } catch (_) {
        options.toast?.('Export is unavailable in this environment.');
      }
    }

    async function copyText(value, button) {
      try {
        if (!navigator.clipboard?.writeText) throw new Error('clipboard-unavailable');
        await navigator.clipboard.writeText(String(value ?? ''));
        if (button) {
          button.dataset.copied = 'true';
          const label = button.querySelector('span');
          const prev = label?.textContent;
          if (label && prev && prev !== 'Copied') {
            label.textContent = 'Copied';
            clearTimeout(copyFeedbackTimers.get(button));
            copyFeedbackTimers.set(button, setTimeout(() => {
              delete button.dataset.copied;
              if (label.isConnected) label.textContent = prev;
            }, 1600));
          }
        }
      } catch (_) { /* Clipboard unavailable in headless/restricted context */ }
    }

    const onHostClick = event => {
      const editionButton = event.target?.closest?.('[data-stream-edition]');
      if (editionButton) {
        const entry = entries.find(item => item.key === editionButton.dataset.streamEdition);
        if (entry?.receipt) {
          if (editionButton.hasAttribute('data-research-step')) options.onResearchStep?.(entry.receipt);
          else options.onOpenEdition?.(entry.receipt);
        }
        return;
      }
      const copyCode = event.target?.closest?.('[data-ac-copy-code]');
      if (copyCode) {
        const code = copyCode.closest('.ac-md-code-block')?.querySelector('pre code')?.textContent ?? '';
        copyText(code, copyCode);
        return;
      }
      const copyMsg = event.target?.closest?.('[data-ac-copy-message]');
      if (copyMsg) {
        const article = copyMsg.closest('.ac-stream-message');
        const raw = rawTextCache.get(article) ?? article?.querySelector('.ac-stream-text')?.textContent ?? '';
        copyText(raw, copyMsg);
        return;
      }
      const inlineBtn = event.target?.closest?.('[data-asr-inline-action]');
      if (inlineBtn) {
        const act = inlineBtn.dataset.asrInlineAction;
        const artifactId = inlineBtn.dataset.artifactId;
        const version = inlineBtn.dataset.artifactVersion || undefined;
        if (act === 'inspect') options.onInspectArtifact?.(artifactId, version, inlineBtn);
        else if (act === 'open-tab') options.onOpenArtifactTab?.(artifactId, version, inlineBtn);
        return;
      }
      const exportMsg = event.target?.closest?.('[data-ac-export-message]');
      if (exportMsg) {
        const article = exportMsg.closest('.ac-stream-message');
        const raw = rawTextCache.get(article) ?? article?.querySelector('.ac-stream-text')?.textContent ?? '';
        exportMarkdown(raw);
      }
    };
    host.addEventListener('click', onHostClick);

    function makeNode(entry) {
      const article = document.createElement(entry.kind === 'handoff' ? 'details' : entry.kind === 'tool' ? 'div' : 'article');
      article.className = entry.kind === 'tool' ? 'ac-stream-tool' : 'ac-pi-history-message ac-stream-message';
      article.dataset.streamKey = entry.key;
      if (entry.kind === 'workflow-task') {
        article.className = 'ac-stream-workflow-task';
        article.setAttribute('aria-label','Research task');
        article.append(document.createElement('strong'),document.createElement('div'));
        article.children[1].className = 'art-mini-meta';
        if (entry.description) {
          const detail = document.createElement('details'), label = document.createElement('summary'), body = document.createElement('p');
          label.textContent = 'Details'; body.textContent = entry.description;
          detail.append(label,body); article.append(detail);
        }
        if (entry.recovery && options.onRecover) {
          const retry = document.createElement('button');
          retry.type = 'button'; retry.textContent = 'Edit and retry';
          retry.onclick = () => options.onRecover(entry.athena.runId);
          article.append(retry);
        }
      } else if (entry.kind === 'signal-rms') {
        window.AthenaNativeSignalRms.card(article, entry.result, options.onOpenSignalSource);
      } else if (entry.kind === 'edition') {
        const button = document.createElement('button');
        button.type = 'button';
        button.dataset.streamEdition = entry.key;
        button.className = 'art-chip-btn cursor-interaction';
        const rawBase = String(entry.receipt.name || '')
          .replace(/^study-[a-f0-9]{16,64}-(?:live-\d+-)?/i, '')
          .replace(/^literature-page-[a-f0-9]{16,64}\.json$/i, 'literature-search-page.json');
        const rep = rawBase.match(/^replication-(\d+)-(.+)$/i);
        const repPrefix = rep ? `Replication ${rep[1]} · ` : '';
        const coreName = rep ? rep[2] : rawBase;
        const friendlyNames = {
          'manuscript.md': 'Research Manuscript',
          'literature_review.md': 'Literature Review',
          'research_gap.md': 'Research Gap Analysis',
          'verification_report.json': 'Verification Comparison',
          'experiment_results.csv': 'Classification Results Table',
          'baseline.json': 'Baseline Experiment',
          'proposed.json': 'Proposed Experiment',
          'experiment_protocol.json': 'Experiment Protocol',
          'hypothesis.json': 'Research Hypothesis',
          'research_plan.json': 'Research Plan',
          'references.bib': 'Bibliography',
          'research_notebook.ipynb': 'Python Notebook',
          'project.athena': 'Reproducible Study Bundle',
        };
        const displayName = repPrefix + (friendlyNames[coreName.toLowerCase()] || coreName);
        button.title = entry.receipt.name + ' · v' + entry.receipt.version;
        button.style.maxWidth = '100%';
        button.style.overflow = 'hidden';
        button.style.textOverflow = 'ellipsis';
        button.style.whiteSpace = 'nowrap';
        button.textContent = 'Open ' + displayName + ' · v' + entry.receipt.version;
        article.append(button);
        if (entry.actionLabel && options.onResearchStep) {
          const next = document.createElement('button');
          next.type = 'button';
          next.dataset.streamEdition = entry.key;
          next.dataset.researchStep = '';
          next.className = 'art-chip-btn cursor-interaction';
          next.textContent = entry.actionLabel;
          article.append(next);
        }
      } else if (entry.kind === 'handoff') {
        article.className = 'ac-stream-handoff';
        const label = document.createElement('summary'); label.className = 'cursor-interaction'; label.textContent = entry.handoff;
        const body = document.createElement('p'); body.className = 'ac-stream-text';
        article.append(label, body);
      } else if (entry.kind !== 'tool') {
        article.dataset.role = entry.role;
        const label = document.createElement('strong');
        if (entry.archived) {
          article.dataset.piArchive = '';
          label.textContent = entry.role === 'user' ? 'User' : 'Pi assistant';
        } else if (entry.role === 'status') {
          label.textContent = 'Run outcome';
        } else if (entry.botRequest) {
          label.textContent = 'Bot request';
        } else if (entry.speakerBotId && entry.speakerBotId !== 'chief') {
          label.className = 'ac-speaker-heading';
          label.textContent = entry.speakerBotName || 'Research bot';
        } else if (entry.role === 'assistant' && typeof window.AthenaResearchTeam?.botMarkHTML === 'function') {
          label.className = 'ac-speaker-heading';
          label.innerHTML = '<span class="ac-speaker-avatar" aria-hidden="true">' + window.AthenaResearchTeam.botMarkHTML({ id: 'chief', role: 'researcher' }, 'done', 20) + '</span><span>Athena</span><small class="ac-speaker-role">Chief</small>';
        } else {
          label.textContent = entry.role === 'user' ? 'You' : 'Athena';
        }
        const isAssistantMd = !entry.archived && entry.role === 'assistant' && typeof window.AthenaMarkdown?.render === 'function';
        const body = document.createElement(isAssistantMd ? 'div' : 'p');
        body.className = isAssistantMd ? 'ac-stream-text ac-md-body' : 'ac-stream-text';
        article.append(label, body);
        if (entry.archived && (entry.at != null || archiveStopLabel[entry.stopReason])) {
          const metadata = document.createElement('small');
          metadata.className = 'art-mini-meta';
          if (entry.at != null) {
            const time = document.createElement('time');
            time.dateTime = new Date(entry.at).toISOString();
            time.textContent = time.dateTime.replace('T', ' ').replace('Z', ' UTC');
            metadata.append(time);
          }
          if (archiveStopLabel[entry.stopReason]) {
            metadata.append((entry.at != null ? ' · ' : '') + archiveStopLabel[entry.stopReason]);
          }
          label.after(metadata);
        }
        if (entry.role === 'assistant') {
          const actions = document.createElement('div');
          actions.className = 'ac-stream-actions';
          const copyBtn = document.createElement('button');
          copyBtn.type = 'button';
          copyBtn.className = 'ac-stream-action-btn cursor-interaction';
          copyBtn.dataset.acCopyMessage = '';
          copyBtn.setAttribute('aria-label', 'Copy response');
          copyBtn.innerHTML = '<i data-lucide="copy" aria-hidden="true"></i><span>Copy</span>';
          const exportBtn = document.createElement('button');
          exportBtn.type = 'button';
          exportBtn.className = 'ac-stream-action-btn cursor-interaction';
          exportBtn.dataset.acExportMessage = '';
          exportBtn.setAttribute('aria-label', 'Export response as Markdown');
          exportBtn.innerHTML = '<i data-lucide="download" aria-hidden="true"></i><span>Export .md</span>';
          actions.append(copyBtn, exportBtn);
          article.appendChild(actions);
        }
      }
      nodes.set(entry.key, article);
      return article;
    }
    function handoffLabel(owner,message){
      if(!owner)return;
      if(message.researchContinuation===true)return 'Research resumed';
      if(message.manuscriptHandoff===true)return 'Manuscript instructions';
    }
    function currentTools() {
      const workspace = options.getWorkspace?.();
      return [...tools.values()].map(tool => {
        if (tool.nativeReceipt) return tool;
        // Saved host tool outcomes remain authoritative across retries and
        // restarts, even if the parent task's latest status has changed.
        const recorded = workspace?.tools?.find(item => item.id === tool.id || item.toolCallId === tool.id);
        if (!recorded) return tool;
        const status = ['succeeded','failed','stopped','cancelled'].includes(tool.status) && ['queued','running'].includes(recorded.status) ? tool.status : recorded.status;
        return { ...tool, status, active: status === 'running', taskId: recorded.taskId, sessionId: recorded.sessionId };
      });
    }
    const groups = new Map();
    function arrange(parent, children) {
      let cursor = parent.firstElementChild;
      for (const node of children) {
        if (node === cursor) cursor = cursor.nextElementSibling;
        else parent.insertBefore(node, cursor);
      }
    }
    function activityBlocks(ordered) {
      const visible = [], kept = new Set();
      let block = null;
      for (const item of ordered) {
        if (!item.activity && !['tool', 'handoff'].includes(item.entry.kind)) {
          visible.push(item.node); block = null; continue;
        }
        const run = item.activity?.runId || item.entry?.athena?.runId || '';
        if (!block || block.run !== run) {
          const anchor = item.activity?.attemptId || item.activity?.key || item.entry?.toolId || item.entry?.athena?.attemptId || item.entry?.key;
          const key = JSON.stringify([run, anchor]);
          block = groups.get(key);
          if (!block) {
            const node = document.createElement('details'), summary = document.createElement('summary'), body = document.createElement('div');
            node.className = 'ac-stream-activity'; summary.className = 'cursor-interaction';
            body.className = 'ac-stream-steps'; node.append(summary, body);
            block = { node, summary, body, run };
            groups.set(key, block);
          }
          kept.add(key); visible.push(block.node);
          block.children = []; block.statuses = []; block.agents = [];
        }
        block.children.push(item.node);
        const st = item.activity ? item.node.querySelector('.aw-attempt-heading [data-status]')?.dataset.status : item.node.querySelector('[data-pi-status]')?.dataset.piStatus;
        block.statuses.push(st);
        if (item.activity?.taskId) block.agents.push({ id: item.activity.taskId, status: st || 'waiting' });
      }
      const workspace = options.getWorkspace?.();
      for (const [key, group] of groups) {
        if (!kept.has(key)) { group.node.remove(); groups.delete(key); continue; }
        arrange(group.body, group.children);
        const stateKey = group.statuses.includes('failed') ? 'failed' : group.statuses.includes('blocked') ? 'blocked'
          : group.statuses.includes('running') ? 'running' : group.statuses.some(s => ['stopped','cancelled'].includes(s)) ? 'stopped' : 'complete';
        const state = stateKey === 'failed' ? 'Needs attention' : stateKey === 'blocked' ? 'Waiting for input'
          : stateKey === 'running' ? 'Working' : stateKey === 'stopped' ? 'Stopped' : '';
        const count = group.children.length;
        const label = ['Research activity', count + (count === 1 ? ' step' : ' steps'), state].filter(Boolean).join(' · ');
        const avatarHtml = typeof window.AthenaAvatars?.html === 'function' && group.agents.length
          ? '<span class="ac-activity-avatars" aria-hidden="true">' + group.agents.slice(0, 4).map(a => {
              const agentRec = workspace?.agents?.find(item => item.taskId === a.id);
              return window.AthenaAvatars.html({ agentId: agentRec?.id || a.id, role: agentRec?.role || 'analyst', status: a.status, size: 16 });
            }).join('') + '</span>'
          : '';
        const sig = stateKey + '|' + label + '|' + avatarHtml;
        if (group.summary.dataset.sig !== sig) {
          group.summary.dataset.sig = sig;
          group.node.dataset.activityState = stateKey;
          group.summary.innerHTML = '<span class="ac-activity-dot" data-state="' + stateKey + '" aria-hidden="true"></span>'
            + '<span class="ac-activity-label"></span>' + avatarHtml
            + '<span class="ac-activity-chevron" aria-hidden="true">›</span>';
          group.summary.querySelector('.ac-activity-label').textContent = label;
        }
      }
      return visible;
    }
    function layout() {
      if (destroyed) return;
      const arranged = entries.filter(entry => entry.kind === 'tool' || entry.kind === 'edition' || entry.text !== '' || entry.attachments?.length || (entry.archived && entry.stopReason)).map(entry => ({ entry, node: nodes.get(entry.key) })).filter(item => item.node);
      // A child attempt belongs to an exact run supplied by the host. Use
      // recorded timestamps only for placement within that run; unmatched
      // legacy records stay in the workspace fallback instead of being guessed.
      for (const item of [...activities.values()].sort((a, b) => (a.at ?? Infinity) - (b.at ?? Infinity))) {
        const owned = arranged.filter(row => row.entry?.athena?.runId === item.runId);
        if (!owned.length) { const fallback = options.getActivityFallback?.(); if (fallback && item.node.parentElement !== fallback) fallback.appendChild(item.node); else if (!fallback) item.node.remove(); continue; }
        const next = item.at == null ? null : owned.find(row => row.entry.at != null && row.entry.at > item.at);
        const anchor = next || owned[owned.length - 1];
        let index = arranged.indexOf(anchor) + (next ? 0 : 1);
        // Preserve sibling/retry order when they share one message anchor.
        while (index < arranged.length && arranged[index].activity && arranged[index].activity.runId === item.runId && (arranged[index].activity.at ?? Infinity) <= (item.at ?? Infinity)) index++;
        arranged.splice(index, 0, { node: item.node, activity: item });
      }
      arrange(host, activityBlocks(arranged));
      host.hidden = !arranged.length && !error;
    }
    function withLayout(change) {
      options.onBeforeLayout?.();
      try { return change(); } finally { options.onAfterLayout?.(); }
    }
    function render() {
      if (!destroyed) return withLayout(renderContents);
    }
    function renderContents() {
      if (destroyed) return;
      view.render({ runId: 'conversation', tools: currentTools(), error });
      const present = new Set(entries.map(entry => entry.key));
      for (const [key, node] of nodes) if (!present.has(key)) { node.remove(); nodes.delete(key); }
      for (const entry of entries) {
        const node = nodes.get(entry.key) || makeNode(entry);
        assign(node, entry.athena);
        if (entry.speakerBotId) node.dataset.botId = entry.speakerBotId;
        if (entry.kind === 'workflow-task') {
          node.dataset.botId = entry.botId;
          node.firstElementChild.textContent = entry.participants;
          node.children[1].textContent = entry.title + ' · ' + entry.status;
          continue;
        }
        if (entry.kind === 'edition' || entry.kind === 'signal-rms') continue;
        if (entry.kind === 'tool') {
          const row = view.getToolElement(entry.toolId);
          if (row && row.parentElement !== node) node.appendChild(row);
        } else {
          const body = node.querySelector('.ac-stream-text');
          if (entry.speakerBotId && entry.speakerBotId !== 'chief') node.querySelector('.ac-speaker-heading').textContent = entry.speakerBotName || 'Research bot';
          const prevRaw = rawTextCache.get(node);
          if (prevRaw !== entry.text) {
            rawTextCache.set(node, entry.text);
            if (entry.role === 'assistant' && typeof window.AthenaMarkdown?.render === 'function' && body.classList.contains('ac-md-body')) {
              body.innerHTML = entry.text ? window.AthenaMarkdown.render(entry.text, { externalMedia: !options.localOnly }) : '';
              if (window.lucide && body.querySelector('i[data-lucide]')) {
                window.lucide.createIcons({ root: body, attrs: { 'aria-hidden': 'true' } });
              }
            } else if (body.textContent !== entry.text) {
              body.textContent = entry.text;
            }
          }
          const actions = node.querySelector('.ac-stream-actions');
          if (actions) actions.hidden = !entry.text;
          if (entry.partial != null) node.dataset.partial = String(entry.partial);
          node.hidden = !entry.text && !entry.attachments?.length && !(entry.archived && entry.stopReason);
          let attachmentList = node.querySelector('.ac-message-attachments');
          if (entry.attachments?.length) {
            if (!attachmentList) { attachmentList = document.createElement('div'); attachmentList.className = 'ac-message-attachments'; node.appendChild(attachmentList); }
            const signature = JSON.stringify(entry.attachments.map(file => file.name));
            if (attachmentList.dataset.attachments !== signature) {
              attachmentList.replaceChildren(); attachmentList.dataset.attachments = signature;
              for (const file of entry.attachments) { const label = document.createElement('span'); label.className = 'ac-message-attachment'; label.textContent = file.name; attachmentList.appendChild(label); }
            }
          } else attachmentList?.remove();
        }
      }
      // Attach verified Inline Surface cards once on the final completed assistant message per run.
      const ws = options.getWorkspace?.();
      const contract = window.AthenaSurfaceContract;
      const renderer = window.AthenaSurfaceRenderer;
      const lastAssistantByRun = new Map();
      for (const entry of entries) {
        if (entry.kind === 'message' && entry.role === 'assistant' && entry.text && entry.athena?.runId) {
          lastAssistantByRun.set(entry.athena.runId, entry.key);
        }
      }
      for (const entry of entries) {
        const node = nodes.get(entry.key);
        if (!node || entry.kind !== 'message') continue;
        const runId = entry.athena?.runId;
        const isFinalRunAnchor = Boolean(runId && lastAssistantByRun.get(runId) === entry.key && !entry.partial);
        const runArtifacts = isFinalRunAnchor && ws?.mode === 'runtime' && contract && renderer
          ? (ws.artifacts || []).filter(item => {
            if (!item || item.status === 'unavailable') return false;
            const proc = (ws.processes || []).find(p => p.id === item.processId);
            const itemRun = item.runId || proc?.runId;
            if (itemRun !== runId) return false;
            return Boolean(window.AthenaResultFiles?.href(ws.sessionId, item, proc));
          })
          : [];
        let strip = node.querySelector('.asr-inline-strip');
        if (runArtifacts.length) {
          const sig = JSON.stringify(runArtifacts.map(a => [a.id, a.version, a.file?.name || a.title, a.file?.sha256, a.review?.status]));
          if (!strip) { strip = document.createElement('div'); strip.className = 'asr-inline-strip'; node.appendChild(strip); }
          if (strip.dataset.inlineSig !== sig) {
            strip.dataset.inlineSig = sig;
            strip.innerHTML = runArtifacts.map(item => {
              const proc = (ws.processes || []).find(p => p.id === item.processId);
              const reg = proc && window.AthenaResultFiles?.mcpOutput(proc, item);
              const file = item.file || item;
              const pubRef = contract.createPublicationRef({
                projectId: item.projectId || ws.projectId || 'default',
                sessionId: item.sessionId || ws.sessionId || null,
                artifactId: item.id,
                name: file.name || item.title || 'Result file',
                version: item.version != null ? String(item.version) : '1',
                mediaType: file.mimeType || item.mimeType || 'application/octet-stream',
                bytes: file.bytes ?? item.bytes ?? null,
                sha256: file.sha256 || item.sha256 || null,
                uri: window.AthenaResultFiles?.href(ws.sessionId, item, proc) || null,
                resultKind: reg?.resultKind || null,
                runId,
                taskId: item.taskId || proc?.taskId || null,
                processId: item.processId || proc?.id || null,
                review: item.review || null,
                verification: item.verification || null,
                verificationContext: { receiptMatched: true }
              });
              return renderer.inlineCardHTML(pubRef, reg?.name ? reg.name + ' · ' + pubRef.mediaType : '');
            }).join('');
          }
        } else {
          strip?.remove();
        }
      }
      layout();
    }
    function clear(keepActivities = false) {
      generation++; entries = []; tools.clear(); pendingUser = null; liveOwner = null; liveKeys.clear(); lastObservedOrder = 0; error = null;
      for (const node of nodes.values()) node.remove();
      nodes.clear();
      if (!keepActivities) {
        for (const group of groups.values()) group.node.remove();
        groups.clear();
        for (const item of activities.values()) item.node.remove(); activities.clear(); }
      view.reset(); host.hidden = true;
    }
    function history(messages) {
      if (destroyed) return;
      // History replacement must start its transaction before clear() removes
      // the old height; a render-only hook would mistake that empty view for
      // a user at the bottom and pull someone reading earlier messages down.
      return withLayout(() => restoreHistory(messages));
    }
    function restoreHistory(messages) {
      // The live feed and the durable transcript share host-owned call IDs.
      // Keep a reader's place when a settled run replaces its streaming rows.
      const expanded = new Map();
      for (const entry of entries) {
        if (entry.kind !== 'tool' || !entry.athena) continue;
        const row = view.getToolElement(entry.toolId);
        if (!row?.open) continue;
        const diagnostic = row.querySelector('[data-aw-diagnostics]');
        expanded.set(entry.toolId, { attempt: entry.athena.attemptId, diagnostic: diagnostic.open,
          focused: document.activeElement === row.querySelector('summary') ? 'summary' :
            document.activeElement === diagnostic.querySelector('summary') ? '[data-aw-diagnostics] > summary' : null });
      }
      clear(true);
      for (const [index, message] of (messages || []).entries()) {
        const owner = context(message.athena), at = timestamp(message.timestamp);
        if (message.role === 'toolResult') {
          const tool = tools.get(message.toolCallId);
          if (tool) { tool.status = message.isError === true ? 'failed' : 'succeeded'; tool.active = false; tool.output = text(message.content); }
          continue;
        }
        if (!['user', 'assistant'].includes(message.role)) continue;
        if (message.role === 'user') {
          const handoff=handoffLabel(owner,message);
          entries.push({ key: 'history:' + index, kind: handoff ? 'handoff' : 'message', handoff, role: 'user', text: text(message.content), attachments: attachmentNames(message.attachments), athena: owner, at });
          continue;
        }
        const content = typeof message.content === 'string' ? [{ type: 'text', text: message.content }] : message.content || [];
        for (const [part, block] of content.entries()) {
          if (block?.type === 'text') entries.push({ key: 'history:' + index + ':' + part, kind: 'message', role: 'assistant', text: String(block.text || ''), athena: owner, at });
          else if (block?.type === 'toolCall' && typeof block.id === 'string' && !tools.has(block.id)) {
            tools.set(block.id, toolRecord(block, owner));
            entries.push({ key: 'tool:' + block.id, kind: 'tool', toolId: block.id, athena: owner, at });
          }
        }
      }
      render();
      for (const entry of entries) {
        const saved = expanded.get(entry.toolId);
        if (!saved || saved.attempt !== entry.athena?.attemptId) continue;
        const row = view.getToolElement(entry.toolId);
        row.open = true;
        row.querySelector('[data-aw-diagnostics]').open = saved.diagnostic;
        if (saved.focused) row.querySelector(saved.focused).focus({preventScroll:true});
      }
    }
    function finish() { generation++; pendingUser = null; liveOwner = null; liveKeys.clear(); lastObservedOrder = 0; error = null; }
    function beginUser(value, attachments = []) {
      finish();
      pendingUser = { key: 'user:' + generation + ':' + (++userCounter), kind: 'message', role: 'user', text: String(value), attachments: attachments.map(file => ({ name: file.name })), athena: null, at: null, order: 0, observed: false };
      entries.push(pendingUser); liveKeys.add(pendingUser.key); render();
    }
    function observe(event) {
      const owner = context(event);
      if (owner) {
        liveOwner = owner;
        if (pendingUser && !pendingUser.athena) pendingUser.athena = owner;
      }
      if (event.type === 'message_start' && event.message?.role === 'user') {
        const handoff = handoffLabel(owner,event.message);
        if (!pendingUser || pendingUser.observed || handoff) {
          pendingUser = { key: 'user:' + generation + ':' + (++userCounter), kind: handoff ? 'handoff' : 'message', handoff, role: 'user', text: '', athena: owner, at: null, order: lastObservedOrder + 0.5 };
          entries.push(pendingUser); liveKeys.add(pendingUser.key);
        }
        pendingUser.observed = true;
        pendingUser.text = text(event.message.content);
        if (Array.isArray(event.message.attachments)) pendingUser.attachments = attachmentNames(event.message.attachments);
        pendingUser.at = timestamp(event.message.timestamp);
        pendingUser.athena = owner || pendingUser.athena;
        render();
      }
    }
    function live(snapshot) {
      const added = [];
      for (const message of snapshot.messages || []) {
        const prefix = 'live:' + generation + ':' + message.id + ':';
        const parts = message.parts?.length ? message.parts : [{ index: 0, text: message.text, order: message.order }];
        const present = new Set(parts.map(part => prefix + part.index));
        entries = entries.filter(entry => !entry.key.startsWith(prefix) || present.has(entry.key));
        for (const part of parts) {
          const key = prefix + part.index;
          let entry = entries.find(item => item.key === key);
          if (!entry) { entry = { key, kind: 'message', role: 'assistant', text: '', order: part.order ?? Infinity, athena: context(message.athena) || liveOwner, at: timestamp(message.timestamp) }; added.push(entry); liveKeys.add(key); }
          entry.text = part.text;
          entry.order = part.order ?? Infinity;
          entry.athena ||= context(message.athena) || liveOwner;
          entry.at ??= timestamp(message.timestamp);
        }
      }
      for (const tool of snapshot.tools || []) {
        tools.set(tool.id, { ...tool });
        const key = 'tool:' + tool.id;
        if (!entries.some(item => item.key === key)) {
          added.push({ key, kind: 'tool', toolId: tool.id, order: tool.order ?? Infinity, athena: context(tool.athena) || liveOwner, at: timestamp(tool.startedAt) }); liveKeys.add(key);
        }
      }
      entries.push(...added);
      lastObservedOrder = Math.max(lastObservedOrder, ...entries.filter(entry => liveKeys.has(entry.key) && Number.isFinite(entry.order)).map(entry => entry.order));
      const liveEntries = entries.filter(entry => liveKeys.has(entry.key)).sort((a, b) => a.order - b.order);
      entries = entries.filter(entry => !liveKeys.has(entry.key)).concat(liveEntries);
      error = snapshot.error || null;
      render();
    }
    function native(snapshot) {
      const owner = item => ({ runId: item.runId, taskId: item.taskId, attemptId: item.workerRunId || item.runId });
      tools.clear();
      entries = (snapshot.messages || []).map(message => ({
        key: message.id, kind: 'message', role: message.role, text: message.text,
        speakerBotId: message.speakerBotId, speakerBotName: message.speakerBotName,
        botRequest: message.role === 'user' && message.botId !== 'chief',
        partial: message.partial, order: message.seq, athena: owner(message)
      }));
      if (Array.isArray(snapshot.timeline)) {
        const receipts = new Map((snapshot.artifacts || []).map(item => [JSON.stringify([item.runId,item.receipt.name,item.receipt.version,item.receipt.sha256]),item]));
        const toolRows = new Map((snapshot.tools || []).map(tool => [tool.key,tool]));
        const taskRows = new Map((snapshot.tasks || []).map(task => [JSON.stringify([task.runId,task.id]),task]));
        const botName = id => (snapshot.bots || []).find(bot => bot.id === id)?.name || (id === 'chief' ? 'Chief' : 'Research bot');
        const statuses = {succeeded:'Completed',completed:'Completed',failed:'Failed',cancelled:'Cancelled',interrupted:'Interrupted',running:'Running',delegated:'Delegated',not_started:'Did not start',result_unavailable:'Result unavailable',unreported:'No terminal receipt'};
        entries = [];
        for (const item of snapshot.timeline) {
          const base = {key:item.key,order:item.seq,athena:owner(item)};
          const tool = toolRows.get(item.toolKey);
          if (item.kind === 'message') {
            const m = item.message;
            entries.push({...base,kind:'message',role:m.role,text:m.text,partial:m.partial,
              speakerBotId:m.speakerBotId,speakerBotName:botName(m.speakerBotId),botRequest:m.role === 'user' && m.botId !== 'chief'});
          } else if (item.kind === 'tool-invocation' && tool) {
            tools.set(tool.key,{id:tool.key,toolName:tool.name,status:tool.status,active:tool.status === 'running',args:{},nativeReceipt:tool,athena:base.athena});
            entries.push({...base,kind:'tool',toolId:tool.key});
          } else if (item.kind === 'tool-result' && tool?.name === 'signal_rms_compare' && tool.status === 'succeeded' &&
              window.AthenaNativeSignalRms?.validResult(tool.result, snapshot, tool)) {
            entries.push({...base,kind:'signal-rms',result:tool.result});
          } else if (item.kind === 'artifact') {
            const r = item.receipt;
            if (!options.onOpenEdition || !window.AthenaNativeResults?.validEdition(r,snapshot.projectId)) continue;
            const source = receipts.get(JSON.stringify([item.runId,r.name,r.version,r.sha256]));
            entries.push({...base,key:base.key + ':' + (source?.actionLabel || ''),kind:'edition',receipt:r,actionLabel:source?.actionLabel});
          } else {
            const task = taskRows.get(JSON.stringify([item.runId,item.taskId]));
            const operation = task?.operation && window.AthenaEngineAdapter.describeWorkflowTask(task,snapshot.bots || []);
            const labels = {'tool-result':'Tool result','agent-delegation':'Delegation','agent-status':'Task update',error:'Run failed','task-completion':'Run outcome'};
            if (!labels[item.kind]) continue;
            const title = item.kind === 'tool-result' ? tool?.name?.replaceAll('_',' ') : task?.operation ? task.title : botName(item.botId);
            entries.push({...base,kind:'workflow-task',participants:operation ? operation.participants : labels[item.kind],title:title || 'Research task',
              status:operation && item.kind === 'agent-status' && task.status === item.status ? operation.status : statuses[item.status] || 'Status unavailable',botId:item.botId,description:item.summary || item.errorCode || '',
              recovery:item.kind === 'error' || ['cancelled','interrupted'].includes(item.status)});
          }
        }
        render();
        return;
      }
      const operationEditions = [];
      for (const task of snapshot.tasks || []) {
        if (!task.operation) continue;
        const activity = window.AthenaEngineAdapter?.describeWorkflowTask(task,snapshot.bots || []);
        if (!activity) continue;
        entries.push({key:'workflow-task:' + JSON.stringify([task.runId,task.id]), kind:'workflow-task', ...activity,
          order:task.seq, botId:task.botId, athena:{runId:task.runId,taskId:task.id,attemptId:task.workerRunId}});
        for (const receipt of task.editions) operationEditions.push({receipt,runId:task.runId,taskId:task.id,seq:task.terminalSeq});
      }
      if (options.onOpenEdition) {
        const editionKeys = new Set();
        for (const item of [...(snapshot.artifacts || []), ...operationEditions]) {
          if (!window.AthenaNativeResults?.validEdition(item.receipt, snapshot.projectId) || !item.runId || !Number.isSafeInteger(item.seq)) continue;
          const { name, version, sha256 } = item.receipt;
          const identity = JSON.stringify([item.runId, name, version, sha256]);
          if (editionKeys.has(identity)) continue;
          editionKeys.add(identity);
          const key = 'edition:' + identity + ':' + (item.actionLabel || '');
          entries.push({ key, kind: 'edition', receipt: item.receipt, actionLabel:item.actionLabel, order: item.seq, athena: owner(item) });
        }
      }
      const childKeys = new Set();
      for (const member of snapshot.teamResults || []) {
        if (member.status !== 'completed' || !member.runId || !member.taskId || !member.botId ||
            !Number.isSafeInteger(member.seq) || typeof member.text !== 'string' || !member.text.trim()) continue;
        const key = 'team-message:' + JSON.stringify([member.runId, member.taskId]);
        if (childKeys.has(key)) continue;
        childKeys.add(key);
        const profile = (snapshot.bots || []).find(bot => bot.id === member.botId);
        entries.push({
          key, kind: 'message', role: 'assistant', text: member.text, partial: false,
          speakerBotId: member.botId, speakerBotName: profile?.name || 'Research bot',
          order: member.seq, athena: owner(member)
        });
      }
      for (const tool of snapshot.tools || []) {
        tools.set(tool.key, {
          id: tool.key, toolName: tool.name, status: tool.status, active: tool.status === 'running',
          args: {}, nativeReceipt: tool, athena: owner(tool)
        });
        entries.push({ key: 'tool:' + tool.key, kind: 'tool', toolId: tool.key, order: tool.seq, athena: owner(tool) });
      }
      entries.sort((a, b) => a.order - b.order);
      render();
    }
    function archive(messages) {
      tools.clear();
      entries = messages.map(message => ({
        key: 'pi-archive:' + message.sourceEntrySha256, kind: 'message', role: message.role,
        text: message.text, archived: true, at: timestamp(message.timestamp), stopReason: message.stopReason
      }));
      render();
    }
    return Object.freeze({
      history, beginUser, observe, render: live, native, archive, reset: finish, clear, refresh: render,
      revealTool: view.revealTool, hasTool: id => tools.has(id),
      removeActivity(id) { return withLayout(() => { const item = activities.get(id); item?.node.remove(); activities.delete(id); }); },
      placeActivity(node, details) { return withLayout(() => { const key = details.attemptId || details.key, previous = activities.get(key); if (previous && previous.node !== node) previous.node.remove(); const item = { node, ...details, at: timestamp(details.at) }; activities.set(key, item); layout(); return entries.some(entry => entry.athena?.runId === details.runId); }); },
      destroy() { if (destroyed) return; for (const url of exportUrls) URL.revokeObjectURL(url); exportUrls.clear(); host.removeEventListener('click', onHostClick); clear(); view.destroy(); destroyed = true; }
    });
  }
  window.AthenaConversationStream = Object.freeze({ mount });
})();
