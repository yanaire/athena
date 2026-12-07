/* Native desktop bindings for the shared Antigravity workspace. */
(() => {
  'use strict';
  const root = document.getElementById('athena-codex');
  const q = selector => root.querySelector(selector);
  const qa = selector => [...root.querySelectorAll(selector)];
  const tauri = window.__TAURI__;
  const invoke = (command, args = {}) => tauri.core.invoke('native_' + command, args);
  const id = value => typeof value === 'string' && value.trim().length > 0;
  const statusLabel = { running: 'Running', succeeded: 'Completed', failed: 'Failed', cancelled: 'Cancelled', interrupted: 'Interrupted', stopped: 'Stopped' };
  const failure = error => typeof error?.message === 'string' ? error.message : typeof error === 'string' ? error : 'The desktop engine returned an error.';
  const nativeEngine = { engineKind: 'native', capabilities: {} };
  const projector = (projectId, sessionId) => window.AthenaEngineAdapter.createNativeV1Projector({ projectId, sessionId });
  const empty = projector().getState();
  const drafts = new Map(), signalDrafts = new Map();
  const rms = window.AthenaNativeSignalRms;
  const signalRequest = (scope, prompt) => signalDrafts.has(scope?.sessionId) &&
    rms.requestsRms(prompt) && (!asksForExplanation(prompt) || /(?:비교|계산|측정|분석)(?:해|하)/.test(prompt) ||
      /^\s*(?:please\s+|(?:can|could|would)\s+you\s+)?(?:compare|calculate|compute|measure|analy[sz]e)\b/i.test(prompt));
  let snapshot = null, models = [], modelsError = '', workspaceError = '', project = null, binding = null;
  let bots = [], botsError = '', botRequest = 0, focusedBotId = null, chosenMention = null, mentionSignature = '';
  let teamMode = 'single', teamMembers = [];
  const defaultBotIds = ['paper-explorer','data-analyst','engineering-bot','research-verifier'];
  let maxTokens = 16384, timeoutSeconds = 120, costLimit = 'local_only';
  const attachments = new Map();
  let connecting = false, changing = false, listing = false, listening = false, modelRequest = 0;
  let closingWorkspace = null;
  let panelTab = 'team', dialogOpener = null, leftOpen = root.clientWidth > 600;
  let literaturePanel = null;
  let browserReturnTab = 'tools';
  let renderFrame = 0, pollTimer = 0, teamSignature = '', navSignature = '', busySignature = '';
  const pendingIcons = { querySelectorAll: selector => qa(selector + ':not(svg)') };
  const icons = () => window.lucide.createIcons({ root: pendingIcons, attrs: { 'aria-hidden': 'true' } });
  const capabilities = () => snapshot?.capabilities || {};
  const browserCapabilities = () => ({
    navigation: capabilities().system_web_links === true,
    citationVerification: capabilities().citationVerification === true,
    pdfAcquisition: capabilities().publicPdfAcquisition === true,
  });
  const latest = () => binding?.projector.getState() || empty;
  const botProfile = botId => bots.find(bot => bot.id === botId);
  const teamAvailable = () => capabilities().team_mode === true;
  const scopedRouting = () => capabilities().scopedRouting === true;
  const modelFor = bot => bot?.model || (scopedRouting() || !bot ? project?.model : null);
  const teamEligible = bot => Boolean(bot?.enabled && (scopedRouting() ? models.includes(modelFor(bot)) : project?.model && (!bot.model || bot.model === project.model)));
  const delegates = () => teamMembers.filter(pin => pin.botId !== (routeBot()?.id || 'chief'));
  const leadTools = () => routeBot()?.model ? routeBot().modelTools : project?.modelTools;
  const teamIssue = () => !teamAvailable() ? 'Team execution is unavailable.'
    : leadTools() !== true || !models.includes(modelFor(routeBot())) ? 'Choose a lead model with tool support for delegation.'
      : !teamMembers.length ? 'Select one to four bots in the Team inspector.'
        : delegates().some(pin => {
          const bot = botProfile(pin.botId);
          return !teamEligible(bot) || bot.revision !== pin.revision;
        }) ? 'A selected Team profile changed. Remove it and select the current profile.' : null;
  const mentionsAvailable = () => capabilities().bot_direct === true && capabilities().mention_routing === true;
  const routeBot = () => {
    if ((!scopedRouting() && teamMode === 'team') || !capabilities().bot_direct) return null;
    if (!chosenMention) return botProfile(focusedBotId);
    const bot = botProfile(chosenMention.id);
    return mentionsAvailable() && chosenMention.projectId === project?.id && bot?.revision === chosenMention.revision ? bot : null;
  };
  const runActor = run => run?.botId && run.botId !== 'chief' ? botProfile(run.botId)?.name || 'Research bot' : 'Chief';
  const runActive = state => Boolean(binding?.admitting || binding?.pendingRunId || state.run?.status === 'running');
  function asksForExplanation(value) {
    // An explicit instruction to perform the work can be followed by a request
    // to explain its results in the same Korean sentence.
    if (/(?:분석|비교|검증|계산|측정)하고\s+(?:그\s*)?결과[를도]?\s*(?:설명|알려)/.test(value)) return false;
    return /^\s*(?:(?:please\s+)?(?:explain|define|describe)\b|(?:what|why|when|where|how)\b|(?:can|could|would)\s+you\s+(?:explain|describe|tell me)\b)/i.test(value) ||
      /무엇|뭐(?:야|예요|에요|죠)|뭔가요|어떻게|(?:방법|절차|원리|개념|차이|의미|뜻)(?:을|를|가|이|는)?\s*(?:설명|알려|뭐|무엇|궁금)|설명해/.test(value);
  }
  function isEmgRequest(value) {
    if (/^\/emg(?:\s|$)/i.test(value)) return true;
    if (asksForExplanation(value) || !/(?:\bEMG\b|electromyogra|근전도)/i.test(value)) return false;
    return /\b(?:analy[sz]e|compare|verify|compute|process|measure|calculate)\b|\b(?:run|perform|do)\s+(?:an?\s+|the\s+)?(?:EMG\s+)?analysis\b/i.test(value) ||
      /(?:분석|비교|검증|계산|측정)(?:해|하|을?\s*(?:부탁|요청|진행|실행))|(?:데이터(?:셋)?|자료|신호)\s*(?:분석|비교|검증)\s*[.!]?$/u.test(value);
  }
  function isManuscriptFollowup(value) {
    if (asksForExplanation(value)) return false;
    const wantsDraft = /초안|작성|써\s*줘|draft|writ(?:e|ing)|prepare|generate/i.test(value);
    const paper = /논문|원고|manuscript|paper/i.test(value);
    const earlier = /검증|결과|앞서|이전|verified|results?|findings|our study|previous/i.test(value);
    const asksForFreshMeasurements = /첨부|재분석|분석해|분석하|분석하고|\bCSV\b|dataset|analy[sz]e|new measurement/i.test(value);
    return wantsDraft && paper && earlier && !asksForFreshMeasurements;
  }
  function actorSelectionValid() {
    const lead = routeBot();
    return !(lead?.enabled === false || chosenMention && !lead ||
      binding?.directBot && lead?.id !== binding.directBot);
  }
  function executionScope() {
    const lead = routeBot();
    const members = teamMode === 'team' ? delegates() : [];
    if (!actorSelectionValid() || members.some(pin => {
      const bot = botProfile(pin.botId);
      return !bot?.enabled || bot.revision !== pin.revision;
    })) throw Error('A selected research bot changed. Review the team before continuing.');
    return {lead:lead ? {botId:lead.id,revision:lead.revision} : null, members,
      allowDelegation:teamMode === 'team',maxTokens,timeoutSeconds,costLimit};
  }
  let pendingModel = '', creatingFirstChat = false;
  const wantsStudy = prompt => capabilities().autonomousStudy === true
    && (executionMode.value === 'research' || executionMode.value === 'auto' && window.AthenaNativeStudy.wantsStudy(prompt));
  const canSend = (prompt = q('#ac-prompt-input')?.value || '', workspaceTab = false) => {
    if (teamMode === 'optimize') return false;
    if (!capabilities().streaming || changing || connecting) return false;
    if (!binding) return capabilities().sessions && (project || capabilities().projects) && (models.includes(project?.model || pendingModel) || wantsStudy(prompt));
    if (binding.loading || binding.archive || binding.error) return false;
    if (wantsStudy(prompt)) return true;
    if (!actorSelectionValid()) return false;
    if (!workspaceTab && signalRequest(binding, prompt)) return true;
    if (executionMode.value !== 'chat' && capabilities().emgAnalysis && isEmgRequest(prompt)) return true;
    if (executionMode.value !== 'chat' && isManuscriptFollowup(prompt) && scopedRouting()) return true;
    if (teamMode === 'team' && (!scopedRouting() || delegates().length)) return !teamIssue();
    const target = routeBot();
    const model = modelFor(target);
    return !!((!chosenMention || target) && (!target || target.enabled) && model && models.includes(model));
  };
  const isBlocked = () => connecting || changing || Boolean(binding?.admitting || closingWorkspace);
  const button = (label, cls = 'ac-button cursor-interaction') => {
    const element = document.createElement('button');
    element.type = 'button';
    element.className = cls;
    element.textContent = label;
    return element;
  };
  const node = (tag, value, cls) => {
    const element = document.createElement(tag);
    if (cls) element.className = cls;
    if (value) element.textContent = value;
    return element;
  };

  root.dataset.workspaceMode = 'runtime';
  q('#ac-live-projects').hidden = false;
  const sessionStatus = q('#ac-pi-session-status');
  sessionStatus.setAttribute('role', 'status');
  const projectCaption = document.createTextNode('');
  q('.ac-composer-caption > span:first-child').append(projectCaption);
  const scroller = q('.ac-conversation-inner');
  const emptyMessage = node('p', '', 'ac-project-empty ac-native-empty');
  const issue = q('#ac-pi-statuses');
  const retry = button('Retry', 'ac-text-button cursor-interaction');
  const issueText = node('span');
  issue.append(issueText, retry);
  scroller.append(emptyMessage);
  const remindersButton = button('', 'ac-nav-button cursor-interaction');
  remindersButton.dataset.action = 'reminders';
  remindersButton.setAttribute('aria-haspopup', 'dialog');
  remindersButton.innerHTML = '<i data-lucide="bell" aria-hidden="true"></i>Reminders';
  remindersButton.hidden = true;
  const papersButton = button('', 'ac-nav-button cursor-interaction');
  papersButton.dataset.action = 'paper-discovery';
  papersButton.setAttribute('aria-haspopup', 'dialog');
  papersButton.innerHTML = '<i data-lucide="search" aria-hidden="true"></i>Literature';
  papersButton.hidden = true;
  const browserButton = button('', 'ac-nav-button cursor-interaction');
  browserButton.dataset.action = 'browser';
  browserButton.innerHTML = '<i data-lucide="globe" aria-hidden="true"></i>Browser';
  browserButton.hidden = true;
  q('#ac-inspector-tools-slot').after(browserButton, remindersButton);
  q('#ac-workbench-slot').before(papersButton);

  const composer = window.AthenaComposer.mount(q('#ac-composer-slot'), {
    hosted: true, textOnly: true, canSubmit: canSend, onSubmit: send, onStop: stop,
    onBotMentionChange(mention) {
      chosenMention = mention;
      if (mention) team.clearBotSelection();
      scheduleRender();
    }
  });
  const attachButton = button('Attach file', 'ac-text-button cursor-interaction');
  const removeAttachment = button('Remove attachment', 'ac-text-button cursor-interaction');
  const attachedFile = node('span','','ac-draft-file');
  attachedFile.setAttribute('role','status');
  attachedFile.hidden = true;
  const signalDraftSlot = node('div', '', 'ac-signal-draft');
  q('.acm-input-row').before(signalDraftSlot);
  q('.acm-input-row').after(attachedFile);
  const runLimits = button('Chat run limits', 'ac-text-button cursor-interaction');
  const controls = q('.ac-composer-caption');
  const executionMode = node('select', '', 'ac-select');
  executionMode.setAttribute('aria-label', 'Execution mode');
  executionMode.append(new Option('Auto', 'auto'), new Option('Chat', 'chat'), new Option('Research', 'research'));
  executionMode.hidden = true;
  executionMode.onchange = scheduleRender;
  controls.append(executionMode,attachButton,removeAttachment,runLimits);
  attachButton.addEventListener('click', async () => { if (await ensureChat()) await pickAttachment(binding); });
  removeAttachment.addEventListener('click',()=>{attachments.delete(binding?.sessionId);scheduleRender();});
  runLimits.addEventListener('click',()=> {
    const tokens=node('input','','ac-select'), seconds=node('input','','ac-select');
    tokens.type=seconds.type='number';tokens.required=seconds.required=true; tokens.min='256';tokens.max='32768';tokens.value=maxTokens;
    seconds.min='1';seconds.max='600';seconds.value=timeoutSeconds;
    const tokenLabel=node('label','Reported token budget'),timeLabel=node('label','Time limit (seconds)');
    const cost=node('select','','ac-select'),costLabel=node('label','API spend limit');
    cost.append(new Option('No metered API calls (local Ollama only)','local_only'),new Option('No currency limit (provider charges may apply)','unlimited'));
    cost.value=costLimit;costLabel.append(cost);
    tokenLabel.append(tokens);timeLabel.append(seconds);
    openEditor('Run limits',[tokenLabel,timeLabel,costLabel,node('p','Token usage is checked at each completed model turn. Currency estimates are unavailable.')],'Apply',async()=>{
      if (![tokens,seconds].every(field=>field.checkValidity()&&Number.isSafeInteger(Number(field.value)))) return false;
      maxTokens=Number(tokens.value);timeoutSeconds=Number(seconds.value);costLimit=cost.value;return true;
    });
  });
  const modelSlot = q('#ac-model-picker-slot');
  modelSlot.classList.add('ac-native-model');
  const modelSelect = node('select', '', 'ac-select');
  modelSelect.id = 'ac-native-model';
  const modelLabel = node('label', 'Project model', 'ac-sr-only');
  modelLabel.htmlFor = modelSelect.id;
  const refreshModels = button('Refresh models', 'ac-icon-button cursor-interaction');
  refreshModels.innerHTML = '<i data-lucide="refresh-cw" aria-hidden="true"></i>';
  refreshModels.setAttribute('aria-label', 'Refresh models');
  refreshModels.dataset.morphTooltip = 'Refresh provider models';
  modelSlot.append(modelLabel, modelSelect, refreshModels);

  let scrollAnchor = null;
  const transcript = window.AthenaConversationStream.mount(q('#ac-pi-transcript'), {
    icons, localOnly: true,
    onOpenEdition(edition) { if (project && window.AthenaNativeResults.validEdition(edition,project.id)) {openPanel('results'); results.openEdition(edition);} },
    onResearchStep: openResearchStep,
    onOpenSignalSource: openSignalSource,
    onRecover(runId) {
      const prompt = latest().messages.find(message => message.runId === runId && message.role === 'user');
      if (prompt) draftSelection(prompt.text);
    },
    onBeforeLayout() { scrollAnchor = { top: scroller.scrollTop, atEnd: scroller.scrollHeight - scroller.clientHeight - scroller.scrollTop < 90 }; },
    onAfterLayout() {
      if (scrollAnchor) scroller.scrollTop = scrollAnchor.atEnd ? scroller.scrollHeight : scrollAnchor.top;
    }
  });

  const panel = q('#ac-research-panel');
  const surfaceSlot = q('#ac-surface-slot');
  const browser = window.AthenaNativeBrowser.mount(surfaceSlot, {
    invoke, failure, icons, currentProject: () => project?.id, currentSession:()=>binding?.sessionId,
    onClose: () => openPanel(browserReturnTab),
    onSave: (projectId, { name, version, sha256 }) => invoke('publication_save', { projectId, name, version, sha256 }),
    onOpenEdition(edition) { if (project && window.AthenaNativeResults.validEdition(edition,project.id)) {openPanel('results'); results.openEdition(edition);} },
  });
  const surfaceStore = window.AthenaSurfaceContract?.createSurfaceStore() || null;
  function parseArtifactKey(artifactId, version) {
    const raw = String(artifactId || '');
    const atIdx = raw.lastIndexOf('@');
    const name = atIdx > 0 ? raw.slice(0, atIdx) : raw;
    const verNum = Number(version ?? (atIdx > 0 ? raw.slice(atIdx + 1) : NaN));
    return { name, version: verNum };
  }
  function resolveNativeSurfaceRef(artifactId, version, sha256) {
    const entries = results?.getEntries?.() || [];
    const executions = results?.getExecutions?.() || [];
    const { name, version: verNum } = parseArtifactKey(artifactId, version);
    const edition = entries.find(e => e.name === name && Number(e.version) === verNum &&
      (!sha256 || e.sha256 === sha256));
    if (!edition) return null;
    const exec = executions.find(ex =>
      (ex.surfaces || []).some(s => s?.artifact?.name === edition.name && s.artifact.version === edition.version && s.artifact.sha256 === edition.sha256)
      || (ex.files || []).some(f => f?.name === edition.name && f.version === edition.version && f.sha256 === edition.sha256)
    ) || null;
    const desc = (exec?.surfaces || []).find(s => s?.artifact?.name === edition.name && s.artifact.version === edition.version && s.artifact.sha256 === edition.sha256) || null;
    const ref = window.AthenaSurfaceContract?.createPublicationRefFromReceipt?.(edition, { surfaceKind: desc?.kind || null });
    return ref ? { ref, resultKind: desc?.kind || null, execution: exec } : null;
  }
  async function readNativePublication(ref) {
    if (!project || !ref?.name || !ref?.sha256) return null;
    const verNum = Number(String(ref.version || '1').replace(/^v/i, '')) || 1;
    const res = await invoke('publication_read', { projectId: project.id, name: ref.name, version: verNum, sha256: ref.sha256 });
    let data = null;
    if (res?.receipt?.media_type === 'application/json' && typeof res.text === 'string' && !res.truncated) {
      try { data = JSON.parse(res.text); } catch (_) { data = null; }
    }
    const resolved = resolveNativeSurfaceRef(ref.artifactId || ref.name, verNum, ref.sha256);
    return { data, text: res?.text ?? null, execution: resolved?.execution || null, resultKind: resolved?.resultKind || ref.resultKind || null };
  }
  async function loadNativeBinaryFigure(ref, stage) {
    if (!project || !ref?.name || !ref?.sha256 || !stage) return;
    const verNum = Number(String(ref.version || '1').replace(/^v/i, '')) || 1;
    const payload = await invoke('publication_figure', { projectId: project.id, name: ref.name, version: verNum, sha256: ref.sha256 });
    const bytes = payload instanceof ArrayBuffer || ArrayBuffer.isView(payload) || Array.isArray(payload) ? new Uint8Array(payload) : null;
    if (!bytes || (ref.bytes != null && bytes.length !== ref.bytes) || bytes.length > 8 * 1024 * 1024) throw new Error('Invalid figure bytes');
    const hash = new Uint8Array(await crypto.subtle.digest('SHA-256', bytes));
    const digest = Array.from(hash, b => b.toString(16).padStart(2, '0')).join('');
    if (digest !== ref.sha256) throw new Error('Figure SHA-256 mismatch');
    const reader = new FileReader();
    reader.onload = () => {
      const img = document.createElement('img');
      img.alt = ref.name + ' · v' + verNum;
      img.src = reader.result;
      stage.replaceChildren(img);
    };
    reader.readAsDataURL(new Blob([bytes], { type: ref.mediaType || 'image/png' }));
  }
  async function handleNativeSurfaceBotAction(pubRef, selection, mode = 'ask') {
    const contract = window.AthenaSurfaceContract;
    const actionKind = mode === 'rerun' ? 'rerun_analysis' : 'submit_bot_selection_task';
    if (!contract?.classifyAction(actionKind)?.requiresHostPolicy) return;
    const structured = contract.buildStructuredSelectionContext(pubRef, selection);
    const promptText = contract.formatSelectionPrompt(pubRef, selection, mode);
    surfaceWorkspace?.setOpen(false);
    composer.setValue(promptText);
    if (binding && !binding.archive && project && capabilities().engineeringRuns && mode === 'rerun' && !runActive(latest())) {
      try {
        await invoke('engineering_chat', { projectId: project.id, sessionId: binding.sessionId, prompt: promptText + '\n[SurfaceSelectionContext ' + JSON.stringify(structured) + ']' });
        composer.setValue('');
        await refreshWorkflow();
        return;
      } catch (_) {
        // Fall back to standard composer focus when local engineering chat model is not selected.
      }
    }
    composer.focus();
  }
  async function handleNativeEngineeringSubmit({ pluginId, toolId, parameters, pubRef, selection }) {
    if (!project || !binding || binding.archive) return;
    try {
      const result = await window.AthenaNativeEngineering.submitTool({
        invoke, projectId: project.id, sessionId: binding.sessionId, pluginId, toolId, parameters
      });
      await refreshWorkflow();
      if (result?.status === 'completed' && result.surfaces?.length) {
        const first = result.surfaces[0];
        const nextRef = window.AthenaSurfaceContract?.createPublicationRefFromReceipt?.(first.artifact, { surfaceKind: first.kind });
        if (nextRef) {
          openPanel('results');
          surfaceWorkspace?.openTab({ ref: nextRef, resultKind: first.kind, execution: result }, { expand: true });
        }
      }
    } catch (error) {
      if (binding) { binding.operationError = failure(error); scheduleRender(); }
    }
  }
  const surfaceWorkspace = window.AthenaSurfaceWorkspace?.mount(root, q('#ac-surface-workspace-slot'), {
    surfaceStore,
    readNativePublication,
    loadBinaryFigure: loadNativeBinaryFigure,
    onSaveOriginal: ref => {
      if (!project || !ref?.name || !ref?.sha256) return;
      const verNum = Number(String(ref.version || '1').replace(/^v/i, '')) || 1;
      void invoke('publication_save', { projectId: project.id, name: ref.name, version: verNum, sha256: ref.sha256 });
    },
    onAskBot: (ref, sel) => void handleNativeSurfaceBotAction(ref, sel, 'ask'),
    onRerun: (ref, sel) => void handleNativeSurfaceBotAction(ref, sel, 'rerun'),
    onEngineeringSubmit: payload => void handleNativeEngineeringSubmit(payload),
    onVisibilityChange: () => { syncOverlay(); }
  }) || null;

  const results = window.AthenaNativeResults.mount(q('#ac-workbench-slot'), {
    invoke, failure, onBrowse: edition => openBrowser(null, edition), onMeasurements: openMeasurementSchedules,
    invokeBlob: (command, args) => tauri.core.invoke(command, args),
    sendToBot(ref, selection) {
      if (changing || !binding || binding.archive || binding.projectId !== ref.projectId || project?.id !== ref.projectId) return;
      if (ref.viewer === 'biomedical_signal' && selection.timeRange) {
        if (root.dataset.panelLayout === 'overlay') closePanel();
        void attachSignalInterval({projectId:ref.projectId, artifactId:ref.artifactId, artifactVersion:ref.version,
          sha256:ref.sha256, sourceKind:'signal_interval', channels:selection.selectedChannels, range:selection.timeRange});
        return;
      }
      const context = window.AthenaSurfaceContract.buildStructuredSelectionContext(ref, selection);
      composer.setValue('Analyze the selection from ' + ref.name + ' · v' + ref.version + '.\n' + JSON.stringify(context));
      if (root.dataset.panelLayout === 'overlay') closePanel();
      composer.focus();
    },
    getContext, onCommitted: refreshWorkflow, surfaceStore,
    onDatasetRegistered(entry) { workspaceBridge?.project?.addDataset(entry); },
    onEntriesLoaded() {
      if (binding?.sessionId && surfaceWorkspace) {
        surfaceWorkspace.syncWithSnapshot({ sessionId: binding.sessionId, projectId: project?.id || null }, resolveNativeSurfaceRef);
      }
    },
    onOpenSurfaceTab(ref, payload = {}) {
      if (workspaceBridge?.project && payload.receipt) { workspaceBridge.project.onOpenSurfaceTab(ref,payload); showWorkArea(true); return; }
      openPanel('results');
      surfaceWorkspace?.openTab({ ref, resultKind: payload.resultKind || ref.resultKind, data: payload.data ?? null, text: payload.text ?? null, execution: payload.execution || null }, { expand: true });
    },
    onAskBot: (ref, sel) => void handleNativeSurfaceBotAction(ref, sel, 'ask'),
    onRerun: (ref, sel) => void handleNativeSurfaceBotAction(ref, sel, 'rerun'),
    onEngineeringSubmit: payload => void handleNativeEngineeringSubmit(payload),
  });
  const extensions = window.AthenaNativeExtensions.mount(root, {
    invoke, icons,
    onUseSkill(skill) {
      const value = composer.getValue();
      const separator = value && !/\s$/.test(value) ? ' ' : '';
      composer.setValue(value + separator + '$' + skill.id + ' ');
      if (root.dataset.panelLayout === 'overlay') closePanel();
      composer.focus();
    },
  });
  function syncExtensions() {
    extensions.sync({
      available: capabilities().extensions === true,
      open: !panel.hidden && panelTab === 'skills',
      project, sessionId: binding?.sessionId, role: teamMode === 'team' ? null : routeBot() ? 'child' : 'parent',
    });
  }
  const dialog = q('#ac-dialog-backdrop');
  const editorDialog = dialog.querySelector('dialog');
  editorDialog?.addEventListener('cancel', event => { event.preventDefault(); closeDialog(); });
  const scrim = q('#ac-overlay-scrim');
  const sidebar = q('#ac-sidebar');
  const panelToggle = q('#ac-panel-toggle');
  const leftToggle = q('#ac-left-toggle');
  const layout = window.AthenaResize.mount(root, { onResize: syncOverlay });
  const optimize = window.AthenaNativeOptimize.mount(root, {
    invoke, inspect: () => openPanel('optimize'),
    configure: () => { team.setMode('optimize'); closePanel(); },
  });
  const team = window.AthenaResearchTeam.mount(root, {
    icons, nativeDesktop: true, getSnapshot: () => nativeEngine, onInspectorTab: openPanel, openExtensions:()=>openPanel('skills'), openEngineering, openCodeMode, openKnowledge, openLiterature:openPaperDiscovery,
    openSurface: (surface, from) => { if (surface === 'browser') openBrowser(from); },
    canChangeMode: () => !runActive(latest()) && !changing,
    onModeChange(mode, from) {
      teamMode = mode;
      if (from && binding) binding.scopeChosen = true;
      if (mode === 'team') {
        if (!scopedRouting()) { team.clearBotSelection(); composer.clearBotMention(); }
        if (from && !scopedRouting()) openPanel('team', from);
      }
      scheduleRender();
    },
    onTeamMemberChange(botId, selected) {
      if (teamMode !== 'team' || !teamAvailable() || isBlocked() || runActive(latest())) return;
      if (!selected) teamMembers = teamMembers.filter(pin => pin.botId !== botId);
      else {
        const bot = botProfile(botId);
        if (!teamEligible(bot) || teamMembers.length >= 4 || teamMembers.some(pin => pin.botId === botId)) return;
        teamMembers = [...teamMembers, { botId, revision: bot.revision }];
      }
      scheduleRender();
    },
    onLayoutChange() { layout.refresh(); syncOverlay(); },
    onSelectBot() { q('#ac-prompt-input')?.focus({ preventScroll: true }); },
    onBotFocusChange() {
      focusedBotId = team.getActiveBot()?.id ?? null;
      if (focusedBotId) composer.clearBotMention();
      scheduleRender();
    },
    onCreateBot() { showBotEditor(); },
    onConfigureBot(id) { const bot = botProfile(id); if (bot) showBotEditor(bot); }
  });
  const palette = window.AthenaCommandPalette?.mount(root,{
    getSnapshot:()=>({...snapshot,...latest(),sessionId:binding?.sessionId}),
    getBots:()=>team.getBots(),selectBot:id=>team.selectBot(id),openEngineering,openCodeMode,openKnowledge,
    openSettings:section=>openSettings(section),openInspectorTab:tab=>openPanel(tab),newProject:()=>showDialog('project'),newResearch:()=>showDialog('session'),
    openSession:id=>project && changeSelection('select_session',{projectId:project.id,sessionId:id}),
    toggleLeft:()=>toggleSidebar(!leftOpen),toggleExpand:()=>{openPanel(panelTab);team.setExpanded(!team.isExpanded());},icons
  });
  window.AthenaControls.tooltip(root);
  const chatLayout = q('.ac-workspace');
  const workArea = node('section');
  workArea.className = 'ac-product-workspace';
  workArea.setAttribute('aria-label', 'Project workspace');
  workArea.hidden = true;
  chatLayout.before(workArea);
  const primaryNav = q('.ac-primary-nav');
  const newChat = q('[data-action="new-research"]');
  newChat.lastChild.textContent = 'New chat';
  const navigationButton = (name, icon, activate) => {
    const item = button('', 'ac-nav-button cursor-interaction');
    const glyph = node('i');
    glyph.dataset.lucide = icon;
    glyph.setAttribute('aria-hidden','true');
    item.append(glyph, document.createTextNode(name));
    item.onclick = activate;
    return item;
  };
  const searchButton = navigationButton('Search','search', () => palette?.open(searchButton));
  const projectList = q('#ac-live-projects');
  const projectLabel = q('.ac-sidebar-content > .ac-sidebar-label');
  const projectButton = navigationButton('Research projects','folder', () => {
    projectList.hidden = !projectList.hidden;

    projectButton.setAttribute('aria-expanded',String(!projectList.hidden));
  });
  projectButton.setAttribute('aria-controls','ac-live-projects');
  projectButton.setAttribute('aria-expanded','false');
  projectList.hidden = true;
  projectLabel.querySelector('span').replaceWith(projectButton);
  const workButton = navigationButton('Workspace','panels-top-left', () => showWorkArea(true));
  primaryNav.append(searchButton,workButton,navigationButton('Plugins & MCP','blocks', () => openPanel('skills')));
  const recent = node('div','','ac-recent-chats');
  projectList.after(node('h2','Recent conversations','ac-recent-label'),recent);
  const chatButton = button('Back to conversation','ac-text-button');
  const dockButton = button('Athena chat','ac-text-button');
  const chatTitle = node('h1','What are we researching?', 'ac-chat-heading');
  q('.ac-composer-dock').prepend(chatTitle);
  const panelActions = node('div','','ac-chat-actions');
  for (const [label,icon,tab] of [['Artifacts','files','results'],['Workflow','git-branch','flow'],['Research team','users','team']]) {
    const item = navigationButton(label,icon,() => !panel.hidden && panelTab === tab ? closePanel() : openPanel(tab,item));
    item.title = label;
    item.setAttribute('aria-label',label);
    item.dataset.chatTarget = tab;
    panelActions.append(item);
  }
  const suggestions = node('div','','ac-chat-suggestions');
  const startResearch = button('Start research', 'ac-suggestion');
  startResearch.hidden = true;
  startResearch.onclick = focusResearch;
  suggestions.append(startResearch);
  for (const [label,prompt] of [['Find papers','Find papers on '],['Analyze data','Analyze this dataset and summarize '],
    ['Run simulation','Help me simulate '],['Write code','Write code to ']]) {
    const item = button(label,'ac-suggestion');
    item.onclick = () => { const draft = composer.getValue(); composer.setValue(draft ? draft + '\n' + prompt : prompt); composer.focus(); };
    suggestions.append(item);
  }
  q('.ac-composer-dock').append(suggestions);
  let dockVisible = true;
  let teamExplorer = null;
  const teamNode = q('#ac-sidebar-team');
  const teamContext = node('div','','ac-chat-team-context');
  q('#ac-inspector-team-slot').before(teamContext);
  function placeTeam() {
    const inChat = root.dataset.desktopView === 'conversation' && !panel.hidden && panelTab === 'team';
    teamContext.hidden = !inChat;
    const target = inChat ? teamContext : teamExplorer || q('.ac-sidebar-content');
    if (teamNode.parentNode !== target) target.append(teamNode);
  }
  dockButton.onclick = () => {
    const inspector = workArea.querySelector('[data-athena-slot="inspector"]');
    dockVisible = !dockVisible || inspector?.hidden;
    if (dockVisible) workspaceBridge?.project?.setPanel('inspector',{collapsed:false});
    showWorkArea(true);
  };
  workButton.hidden = chatButton.hidden = true;
  q('.ac-header-title').after(chatButton,dockButton,panelActions);
  const breadcrumb = node('span', 'Athena', 'ac-workspace-breadcrumb');
  q('.ac-header-title').append(breadcrumb);
  const brand = node('strong', 'Athena', 'ac-workspace-brand');
  q('.ac-header-title').prepend(brand);
  const stage = q('.ac-stage');
  let workspaceBridge, workspaceKey;
  const workspaceChats = new Set();
  const workspaceStateNotice = node('output');
  workspaceStateNotice.hidden = true;
  const workspaceState = window.AthenaNativeWorkspaceState.connect(invoke, (projectId, error) => {
    if (projectId !== project?.id) return;
    workspaceStateNotice.textContent = error ? failure(error) : '';
    workspaceStateNotice.hidden = !error;
  });
  const flushWorkspace = () => workspaceState.flush(project?.id);
  let changingWorkspace = false;
  function syncWorkspaceInput() {
    workArea.inert = changingWorkspace || Boolean(closingWorkspace);
  }
  function showWorkArea(show) {
    const inspector = workArea.querySelector('[data-athena-slot="inspector"]');
    const docked = Boolean(show && inspector && dockVisible);
    const parent = docked ? inspector : stage;
    if (chatLayout.parentNode !== parent) parent.append(chatLayout);
    root.dataset.desktopView = show ? 'workspace' : 'conversation';
    root.dataset.unified = String(show);
    root.dataset.chatDock = String(docked);
    workArea.hidden = !show;
    chatLayout.hidden = show && !docked;
    chatButton.hidden = !show;
    dockButton.hidden = !show || !inspector;
    dockButton.setAttribute('aria-pressed', String(docked && !inspector.hidden));
    panelActions.hidden = show;
    placeTeam();
    syncOverlay();
    workButton.setAttribute('aria-pressed', String(show));
    chatButton.setAttribute('aria-pressed', String(!show));
  }
  workButton.onclick = () => { showWorkArea(true); workspaceStudy?.render(); syncStudySurface(); };
  chatButton.onclick = () => showWorkArea(false);

  async function navigateWorkspace(command, args) {
    if (!await changeSelection(command, args)) throw new Error(workspaceError || 'Workspace is busy.');
  }
  function draftSelection(text) {
    showWorkArea(false);
    const draft = composer.getValue();
    composer.setValue(draft ? draft + '\n\n' + text : text);
    composer.focus?.();
  }
  async function pinnedSignal(source, current) {
    const entries = await invoke('blob_list', {projectId:source.projectId});
    if (!current()) throw new Error('The conversation changed.');
    const entry = entries.find(item => item.dataset_id === source.artifactId &&
      item.version === source.artifactVersion && item.blob?.sha256 === source.sha256 && item.format?.kind === 'signal');
    if (!entry) throw new Error('The recorded signal edition is unavailable.');
    return window.AthenaSurfaceContract.createArtifactRef(entry, source.projectId, 'biomedical_signal',
      {...entry.format, encoding:'float32le-interleaved'});
  }

  async function openSignalSource(source, row, target, live) {
    const scope = binding;
    const current = () => live() && scope === binding && binding?.projectId === source.projectId;
    if (!current()) throw new Error('The conversation changed.');
    const ref = await pinnedSignal(source, current);
    if (!ref.signal.channels.includes(row.channel)) throw new Error('The recorded channel is unavailable.');
    const store = window.AthenaSurfaceContract.createSurfaceStore();
    store.setSelection(ref.dataVersionKey, {selectedChannels:[row.channel], timeRange:row.range});
    const viewer = window.AthenaSignalViewer.mount(target, {artifactRef:ref, view:'inline_chat', store,
      getProjectId:() => current() ? ref.projectId : null, initialRange:row.range, usePyramid:false,
      invoke:(command, args) => tauri.core.invoke(command, args)});
    await viewer.ready;
    return viewer;
  }

  async function attachSignalInterval(selection) {
    const scope = binding;
    if (!scope || scope.archive || scope.projectId !== selection.projectId || isBlocked() ||
        runActive(latest()) || !rms.rangeValid(selection.range)) return;
    const request = Symbol();
    scope.signalDraftRequest = request;
    const current = () => binding === scope && scope.signalDraftRequest === request;
    try {
      const ref = await pinnedSignal(selection, current);
      if (!current() || isBlocked() || runActive(latest())) return;
      signalDrafts.set(scope.sessionId, {ref, selection, channels:[...selection.channels],
        range:selection.range.map(String), comparison:['',''], comparisonChannel:''});
      scope.operationError = '';
      showWorkArea(false);
      composer.focus();
    } catch (error) {
      if (current()) scope.operationError = failure(error);
    } finally {
      if (current()) scheduleRender();
    }
  }

  let renderedSignalDraft;
  function renderSignalDraft(active) {
    const draft = signalDrafts.get(binding?.sessionId);
    if (draft !== renderedSignalDraft) {
      renderedSignalDraft = draft;
      signalDraftSlot.replaceChildren();
      if (draft) {
        const details = node('details');
        const summary = node('summary');
        const remove = button('Remove signal interval', 'ac-text-button cursor-interaction');
        const fields = node('fieldset');
        const liveStatus = node('p');
        liveStatus.setAttribute('role', 'status');
        const updateTitle = () => {
          const description = draft.channels.join(', ') + ' · [' + draft.range.join(', ') + ') s';
          summary.textContent = (draft.ref.signal.fileName || draft.ref.name) + ' · v' + draft.ref.version + ' · ' + description;
        };
        const channels = node('fieldset');
        channels.append(node('legend', 'Selected channels'));
        for (const channel of draft.ref.signal.channels) {
          const label = node('label');
          const check = node('input');
          check.type = 'checkbox'; check.checked = draft.channels.includes(channel);
          check.onchange = () => {
            draft.channels = draft.ref.signal.channels.filter(name => name === channel ? check.checked : draft.channels.includes(name));
            updateTitle();
          };
          label.append(check, channel);
          channels.append(label);
        }
        function ranges(values, name) {
          return values.map((value, index) => {
            const label = node('label', name + (index ? ' end (s)' : ' start (s)'));
            const input = node('input', '', 'ac-select');
            input.type = 'number'; input.min = '0'; input.step = 'any'; input.value = value;
            input.oninput = () => { values[index] = input.value; updateTitle(); };
            label.append(input);
            fields.append(label);
            return input;
          });
        }
        fields.append(channels);
        ranges(draft.range, 'Selection');
        const comparisonInputs = ranges(draft.comparison, 'Comparison');
        const label = node('label', 'Comparison channel');
        const select = node('select', '', 'ac-select');
        select.append(new Option('Same as selection', ''), ...draft.ref.signal.channels.map(name => new Option(name, name)));
        select.onchange = () => { draft.comparisonChannel = select.value; };
        label.append(select);
        fields.append(label, remove);
        updateTitle();
        remove.onclick = () => {
          signalDrafts.delete(binding.sessionId);
          binding.operationError = '';
          renderSignalDraft(false);
          composer.focus();
          scheduleRender();
        };
        draft.askComparison = message => {
          details.open = true;
          liveStatus.textContent = message;
          comparisonInputs[0].focus();
        };
        details.append(summary, fields);
        signalDraftSlot.append(details, liveStatus);
      }
    }
    const fields = signalDraftSlot.querySelector('details > fieldset');
    if (fields) fields.disabled = active || isBlocked();
  }

  function refreshWorkspace(value) {
    const enabled = value.capabilities?.workspaceShell === true;
    workButton.hidden = !enabled;
    const key = enabled && JSON.stringify([value.selectedProjectId, value.selectedSessionId,
      value.projects.map(p => [p.id,p.name]), value.sessions.map(s => [s.id,s.name])]);
    if (workspaceKey === key) return;
    const first = !workspaceKey;
    workspaceKey = key;
    if (workArea.contains(chatLayout)) stage.append(chatLayout);
    workspaceBridge?.destroy();
    workspaceBridge = null;
    workspaceStateNotice.hidden = true;
    workArea.replaceChildren();
    if (!enabled) { showWorkArea(false); return; }
    const host = node('div');
    workArea.append(workspaceStateNotice, host);
    host.setAttribute('aria-busy', 'true');
    host.replaceChildren(node('p', 'Opening workspace…', 'ac-workspace-loading'));
    const bridge = window.AthenaNativeWorkspaceBridge.mount(host, {
      snapshot: value, invoke, invokeNative: tauri.core.invoke, invokeBlob: tauri.core.invoke,
      navigate: navigateWorkspace, workspaceState,
      mountTeam(target, signal) {
        teamExplorer = target;
        placeTeam();
        signal.addEventListener('abort', () => {
          if (teamExplorer === target) teamExplorer = null;
          placeTeam();
        },{once:true});
      },
      selectWorkspace: () => showWorkArea(true),
      openLibrary: () => openSettings('files'),
      openModels: () => openSettings('models'),
      openSearch: () => palette?.open(document.activeElement),
      openAgents: () => { showWorkArea(false); openPanel('team'); },
      openFlow: () => { showWorkArea(false); openPanel('flow'); },
      mountStudy(target, signal) {
        const panel = window.AthenaNativeStudy.mount(target, {
          ...studyOptions, always:true, start:focusResearch,
          artifacts: () => { showWorkArea(false); openPanel('results'); },
          following: () => binding?.followStudy === true,
          setFollow(value) {
            if (!binding) return;
            binding.followStudy = value;
            binding.studySurface = null;
            syncStudySurface();
          },
          followNote: () => binding?.studySurface ? 'Opened by Follow AI · ' + binding.studySurface.title
            : binding?.followStudy ? 'Following recorded study outputs' : 'Manual workspace selection',
          open: edition => {
            if (binding) { binding.followStudy = false; binding.studySurface = null; }
            return openStudyEdition(edition, true);
          },
        });
        workspaceStudy = panel;
        signal.addEventListener('abort', () => { if (workspaceStudy === panel) workspaceStudy = null; }, {once:true});
        panel.render();
      },
      openLiterature: openPaperDiscovery,
      openSettings: () => openSettings('appearance'),
      refreshIcons: icons,
      async continueImport(kind) {
        const current = workspaceBridge;
        await current?.ready;
        if (!current?.project || workspaceBridge !== current) return;
        if (kind === 'dataset') { showWorkArea(false); openPanel('results'); return; }
        const preview = workArea.querySelector('[data-bundle-action="import-preview"]');
        if (!preview) throw new Error('Bundle tools are unavailable for this project.');
        preview.closest('details').open = true;
        preview.focus();
      },
      onSendToAgent: selection => selection.sourceKind === 'signal_interval' ? attachSignalInterval(selection) :
        draftSelection(JSON.stringify(selection)),
      askBot: draftSelection,
      manageDatasets() { showWorkArea(false); openPanel('results'); },
      mountChat(container, ctx) {
        const draft = node('textarea');
        draft.setAttribute('aria-label', 'Conversation draft');
        draft.value = ctx.draft;
        const history = node('div');
        const stream = window.AthenaConversationStream.mount(history, { icons, localOnly: true, onOpenSignalSource:openSignalSource });
        const submit = button('Send');
        const activeSession = () => !ctx.signal.aborted && project?.id === ctx.projectId && binding?.sessionId === ctx.sessionId;
        function update() {
          submit.disabled = !activeSession() || !draft.value.trim() || !canSend(draft.value, true) || isBlocked() || runActive(latest());
          if (activeSession()) status.textContent = binding.operationError || binding.error || '';
        }
        draft.oninput = () => { ctx.setDraft(draft.value); update(); };
        submit.onclick = async () => {
          if (!activeSession() || submit.disabled) return;
          const value = draft.value;
          if (!wantsStudy(value) && executionMode.value !== 'chat' && (isEmgRequest(value) || isManuscriptFollowup(value))) {
            full.click();
            return;
          }
          submit.disabled = true;
          if (await send(value, {workspaceTab:true}) && activeSession() && draft.value === value) {
            draft.value = '';
            ctx.setDraft('');
          }
          if (!ctx.signal.aborted) update();
        };
        const full = button('Open full conversation');
        const status = node('output');
        full.onclick = async () => {
          full.disabled = true;
          const text = draft.value;
          try {
            if (project?.id !== ctx.projectId || ctx.signal.aborted) return;
            if (binding?.sessionId !== ctx.sessionId) await navigateWorkspace('select_session', {
              projectId: ctx.projectId, sessionId: ctx.sessionId
            });
            if (project?.id !== ctx.projectId || binding?.sessionId !== ctx.sessionId) return;
            if (text) draftSelection(text); else showWorkArea(false);
          } catch (err) { if (!ctx.signal.aborted) status.textContent = failure(err); }
          finally { if (!ctx.signal.aborted) full.disabled = false; }
        };
        const chat = {activeSession, stream, update};
        workspaceChats.add(chat);
        container.append(history, draft, submit, full, status);
        update();
        scheduleRender();
        return {destroy() { workspaceChats.delete(chat); stream.destroy(); }};
      }
    });
    workspaceBridge = bridge;
    bridge.ready.then(() => {
      if (bridge !== workspaceBridge) return;
      host.removeAttribute('aria-busy');
      showWorkArea(root.dataset.desktopView === 'workspace');
      syncStudySurface();
    }).catch(err => {
      host.removeAttribute('aria-busy');
      if (bridge !== workspaceBridge) return;
      const message = node('output', failure(err));
      const retryLoad = button('Reload workspace');
      retryLoad.onclick = () => { workspaceKey = null; refreshWorkspace(snapshot); };
      message.setAttribute('role', 'alert');
      const recovery = node('section', '', 'ac-workspace-recovery');
      recovery.append(node('h2', 'Could not open workspace'), message, retryLoad);
      host.replaceChildren(recovery);
    });
    if (first) showWorkArea(false);
  }
  function cancelWorkspaceClose(requestId) {
    if (closingWorkspace !== requestId) return;
    closingWorkspace = null;
    syncWorkspaceInput();
    scheduleRender();
  }
  window.addEventListener('athena-workspace-flush', async ({ detail: requestId }) => {
    closingWorkspace = requestId;
    syncWorkspaceInput();
    scheduleRender();
    let saved = false;
    try {
      await Promise.all([flushWorkspace(), settings.flushDevicePreferences()]);
      saved = true;
    } catch (_) {
      showWorkArea(true);
    }
    if (closingWorkspace !== requestId) return;
    const accepted = await invoke('workspace_state_flushed', { requestId, saved }).catch(() => false);
    if (!saved || !accepted) cancelWorkspaceClose(requestId);
  });
  window.addEventListener('athena-workspace-flush-cancelled', ({ detail: requestId }) => {
    if (closingWorkspace !== requestId) return;
    cancelWorkspaceClose(requestId);
    workspaceStateNotice.textContent = 'Workspace is still saving. Try closing Athena again after it finishes.';
    workspaceStateNotice.hidden = false;
    showWorkArea(true);
  });
  window.addEventListener('keydown', async event => {
    if (event.key !== 'Escape' || !closingWorkspace) return;
    const requestId = closingWorkspace;
    if (await invoke('workspace_state_flushed', { requestId, saved: false }).catch(() => false)) {
      cancelWorkspaceClose(requestId);
    }
  });

  const settings = window.AthenaSettings.mount(root, {
    icons,native:true,defaultTheme:'system', getSidebarOpen:()=>leftOpen,onSidebarChange:toggleSidebar,
    onResetLayout:()=>layout.reset(), isRuntimeConnected:()=>!!snapshot,
    onChange(preferences){
      composer.setSendKey?.(preferences.sendKey);
      if (typeof preferences.sidebarCollapsed === 'boolean' && leftOpen === preferences.sidebarCollapsed) toggleSidebar(!preferences.sidebarCollapsed,false);
      if (preferences.dismissedMigrationFingerprints) migration?.restoreDismissal(preferences.dismissedMigrationFingerprints);
    },
    onSectionChange(section){
      providerSettings.update(section === 'models' && settings.isOpen());
      localAi.update(section === 'models' && settings.isOpen());
      migration.show(section === 'files' && settings.isOpen());
    },
    onClose(){ providerSettings.update(false); localAi.update(false); migration.show(false); },
  });
  const settingsButton=button('Settings','ac-nav-button cursor-interaction');
  settingsButton.dataset.action='settings';
  settingsButton.setAttribute('aria-haspopup','dialog');
  const gear = node('i');
  gear.dataset.lucide = 'settings';
  settingsButton.prepend(gear);
  sidebar.append(settingsButton);
  const currentProvider=node('p');
  function settingsAction(container,label,action) {
    const trigger=button(label,'ast-button cursor-interaction');
    trigger.addEventListener('click',()=>{settings.close(false);action();});
    q(container).append(trigger);
  }
  q('#ast-model-settings-slot').append(currentProvider);
  settingsAction('#ast-model-settings-slot','Select project model',()=>modelSelect.focus());
  const providerSettings = window.AthenaNativeProviderSettings.mount(q('#ast-provider-profiles-slot'), {
    invoke, mutate: mutateProviderSettings, failure,
    getContext: () => ({ available: capabilities().nativeProviderSettings === true,
      activeProfileId: snapshot?.activeProviderProfileId, providerId: snapshot?.providerId,
      modelSelection: capabilities().modelSelection === true, project, locked: isBlocked() || runActive(latest()) }),
  });
  const localAiSlot = node('div');
  q('#ast-provider-profiles-slot').after(localAiSlot);
  const localAi = window.AthenaNativeLocalAi.mount(localAiSlot, {
    invoke, mutate: mutateProviderSettings, failure,
    getContext: () => ({ available: capabilities().workspaceShell === true, project,
      activeProfileId: snapshot?.activeProviderProfileId, providerId: snapshot?.providerId,
      modelSelection: capabilities().modelSelection, locked: isBlocked() || runActive(latest()),
      activeStream: binding && latest().run?.status === 'running'
        ? { projectId: project?.id, sessionId: binding.sessionId, runId: latest().run.id } : null })
  });
  settingsAction('#ast-agent-model-settings-slot','Open research team',()=>openPanel('team'));
  settingsAction('#ast-panel-compute','Chat run limits',()=>runLimits.click());
  settingsAction('#ast-panel-compute','Open project workspace',()=>showWorkArea(true));
  settingsAction('#ast-panel-browser','Open browser',()=>openBrowser('tools'));
  settingsAction('#ast-panel-browser','Search papers',openPaperDiscovery);
  settingsAction('#ast-panel-notifications','Open research reminders',openReminders);
  settingsAction('#ast-files-contract-slot','Research publications',()=>openPanel('results'));
  const migration = window.AthenaNativeMigration.mount(q('#ast-native-migration-slot'), {
    noticeAnchor: scroller, invoke, failure, mutate: mutateMigration,
    openFiles: () => openSettings('files'), openModels: () => settings.open('models'),
    onSaveDismissal: hash => settings.rememberDismissal(hash),
    getDismissals: () => settings.getState().dismissedMigrationFingerprints || [],
    onDismiss: () => composer.focus(),
  });
  const res=q('[data-action="pi-resources"]');
  if (res) res.addEventListener('click',()=>{settings.close(false);openPanel('skills');});
  const about=q('.ast-about-brand');
  if (about) {
    about.querySelector('img')?.remove();
    about.querySelector('p').textContent='Native desktop';
    q('.ast-about-details dd').textContent='Rust desktop host';
    q('.ast-about-note').textContent='Projects, runs and publication receipts are saved by the native host.';
  }
  function openSettings(section='appearance'){
    if (!dialog.hidden || isBlocked()) return;
    palette?.close(false);
    settings.open(section);
  }

  function syncOverlay() {
    const drawer = root.dataset.unified !== 'true' && leftOpen && root.clientWidth <= 600;
    const inspectorOverlay = root.dataset.desktopView !== 'workspace' && !panel.hidden && root.dataset.panelLayout === 'overlay';
    root.dataset.leftDrawer = String(drawer);
    sidebar.inert = !dialog.hidden || inspectorOverlay && !drawer;
    panel.inert = !dialog.hidden || drawer;
    q('#ac-conversation').inert = !dialog.hidden || drawer || inspectorOverlay;
    q('.ac-header').inert = !dialog.hidden;
    scrim.hidden = !drawer && !inspectorOverlay;
  }

  function toggleSidebar(next = !leftOpen, persist = true) {
    leftOpen = next;
    root.dataset.leftOpen = String(next);
    sidebar.hidden = !next;
    leftToggle.hidden = next;
    leftToggle.setAttribute('aria-expanded', String(next));
    layout.refresh();
    syncOverlay();
    if (persist) settings.setSidebarCollapsed(!next);
  }

  function openPanel(tab = panelTab, from = document.activeElement) {
    if (from && !panel.contains(from) && root.clientWidth <= 600) toggleSidebar(false);
    if (workArea.querySelector('[data-athena-slot="workspace-center"]')) showWorkArea(false);
    panelTab = tab;
    root.dataset.chatPanel = ({results:'artifacts',flow:'workflow',team:'agents'})[tab] || tab;
    panel.hidden = false;
    root.dataset.panelOpen = 'true';
    panelToggle.setAttribute('aria-expanded', 'true');
    panelToggle.setAttribute('aria-pressed', 'true');
    panelToggle.setAttribute('aria-label', 'Close side view');
    panelToggle.dataset.morphTooltip = 'Close side view';
    optimize.showInspector(tab === 'optimize');
    const workbench = tab === 'flow' || tab === 'results';
    surfaceSlot.hidden = tab !== 'browser';
    if (tab !== 'browser') browser.hide();
    q('#ac-inspector-team-slot').hidden = tab !== 'team';
    q('#ac-inspector-tools-slot').hidden = tab !== 'tools';
    q('#ac-workbench-slot').hidden = !workbench;
    placeTeam();
    updateHeader(latest());
    renderNavigation();
    team.syncInspectorTabs(workbench ? 'workbench' : tab === 'browser' ? 'surface' : tab === 'skills' ? 'tools' : tab, tab === 'results' ? 'artifacts' : 'workflow');
    renderWorkbench(latest());
    layout.refresh();
    syncOverlay();
    if ((from && panel.contains(from) && !from.getClientRects().length) || root.dataset.panelLayout === 'overlay') {
      q('#ac-inspector-nav [aria-pressed="true"]')?.focus({preventScroll:true});
    }
  }

  function closePanel() {
    optimize.showInspector(false);
    results.hide();
    papersButton.hidden = true;
    if (panelTab === 'browser') { browser.hide(); panelTab = browserReturnTab; }
    panel.hidden = true;
    root.dataset.chatPanel = 'none';
    root.dataset.panelOpen = 'false';
    panelToggle.setAttribute('aria-expanded', 'false');
    panelToggle.setAttribute('aria-pressed', 'false');
    panelToggle.setAttribute('aria-label', 'Open side view');
    panelToggle.dataset.morphTooltip = 'Open side view';
    placeTeam();
    updateHeader(latest());
    renderNavigation();
    team.setExpanded(false);
    syncExtensions();
    layout.refresh();
    syncOverlay();
    panelToggle.focus({ preventScroll: true });
  }

  function openBrowser(from, edition) {
    const options = browserCapabilities();
    if (isBlocked() || !project || !(options.navigation || edition && options.citationVerification) ||
      (edition && !window.AthenaNativeResults.validEdition(edition, project.id))) return;
    if (panelTab !== 'browser') browserReturnTab = panel.hidden ? 'tools' : panelTab;
    openPanel('browser', from);
    browser.show(project.id, edition, options);
  }

  function showDialog(kind) {
    const creatingProject = kind === 'project';
    if (isBlocked() || (creatingProject ? !capabilities().projects : !project || !capabilities().sessions)) return;
    dialogOpener = document.activeElement;
    const command = creatingProject ? 'create_project' : 'create_session';
    if (root.clientWidth <= 600) toggleSidebar(false);
    const input = node('input', '', 'ac-select');
    input.id = 'ac-native-name';
    input.required = true;
    input.maxLength = 120;
    const label = node('label', creatingProject ? 'Project name' : 'Conversation name', 'ac-field-label');
    label.htmlFor = input.id;
    const projectOptions = creatingProject ? window.AthenaNativeWorkspaceBridge?.projectOptions?.(snapshot) : null;
    const fields = [label, input];
    let folderInput = null;
    if (creatingProject) {
      const folderLabel = node('label', 'Local folder (optional)', 'ac-field-label');
      const folderRow = node('div', '', 'ac-folder-pick-row');
      folderRow.style.cssText = 'display:flex;gap:6px;align-items:center;';
      folderInput = node('input', '', 'ac-select');
      folderInput.id = 'ac-native-folder';
      folderLabel.htmlFor = folderInput.id;
      folderInput.placeholder = '~/Documents/AthenaProjects';
      folderInput.style.flex = '1';
      const pickBtn = button('Choose…', 'ac-btn');
      pickBtn.onclick = async () => {
        try {
          const picked = await invoke('pick_project_folder', { defaultName: input.value.trim() || null });
          if (picked) folderInput.value = picked;
        } catch (_) {}
      };
      folderRow.append(folderInput, pickBtn);
      fields.push(folderLabel, folderRow);
    }
    if (projectOptions) fields.push(projectOptions.node);
    openEditor(creatingProject ? 'New project' : 'New conversation', fields, 'Create', async () => {
      const name = input.value.trim();
      if (!name) return false;
      const localPath = folderInput?.value.trim() || null;
      return changeSelection(command, creatingProject ? { name, localPath, ...projectOptions?.values() } : { projectId: project.id, name });
    });
  }

  function openEditor(title, elements, action, save, closeOnSave = true, requireOperator = false) {
    disposeLiterature();
    const error = node('p', '', 'ac-project-empty');
    error.setAttribute('role', 'alert');
    const primary = q('#ac-dialog-primary');
    q('#ac-dialog-title').textContent = title;
    q('#ac-dialog-content').replaceChildren(...elements, error);
    primary.textContent = action;
    primary.hidden = false;
    primary.disabled = false;
    const input = q('#ac-dialog-content input');
    const submit = async event => {
      if (requireOperator && !event.isTrusted) return;
      workspaceError = '';
      error.textContent = '';
      primary.disabled = true;
      const saved = await save();
      if (dialog.hidden || !q('#ac-dialog-content').contains(error)) return;
      if (saved && closeOnSave) { closeDialog(); composer.focus(); }
      else {
        error.textContent = saved ? '' : workspaceError || 'Enter a name.';
        primary.disabled = false;
        input?.focus();
      }
    };
    primary.onclick = submit;
    input?.addEventListener('keydown', event => { if (event.key === 'Enter' && !event.isComposing && !primary.disabled) { event.preventDefault(); void submit(event); } });
    dialog.hidden = false;
    if (editorDialog && !editorDialog.open) editorDialog.showModal?.();
    syncOverlay();
    (input || editorDialog || primary).focus();
  }

  function openMeasurementSchedules(edition) {
    if (isBlocked() || !project || capabilities().measurementScheduling !== true || edition?.name !== 'experiment-plan.json' ||
      !window.AthenaNativeResults.validEdition(edition, project.id)) return;
    dialogOpener = document.activeElement;
    const primary = q('#ac-dialog-primary');
    const scheduler = window.AthenaNativeMeasurements.create(edition, {
      invoke, failure,
      visible: content => !dialog.hidden && dialog.contains(content) && project?.id === edition.project,
      setReady(ready) { primary.disabled = !ready; },
      onOpenEdition(receipt) {
        if (isBlocked()) return;
        closeDialog();
        openPanel('results');
        results.openEdition(receipt);
      },
    });
    openEditor('Measurement schedules', [scheduler.content], 'Approve recurring measurement', async () => {
      try { await scheduler.approve(); return true; }
      catch (error) { workspaceError = failure(error); return false; }
    }, false, true);
    primary.disabled = true;
    void scheduler.load();
  }

  function openReminders() {
    if (isBlocked() || !project || capabilities().reminderManagement !== true) return;
    const projectId = project.id;
    dialogOpener = document.activeElement;
    if (root.clientWidth <= 600) toggleSidebar(false);
    const intro = node('p', 'Reminders are recorded while Athena is open.', 'art-mini-meta');
    const list = node('ul', '', 'ac-native-edition-list');
    list.setAttribute('aria-label', 'Project reminder schedules');
    const status = node('p', '', 'art-mini-meta');
    status.setAttribute('role', 'status');
    const message = node('input', '', 'ac-select');
    message.id = 'ac-native-reminder-message';
    message.maxLength = 4096;
    const messageLabel = node('label', 'Reminder message', 'ac-field-label');
    messageLabel.htmlFor = message.id;
    const minutes = node('input', '', 'ac-select');
    minutes.id = 'ac-native-reminder-interval';
    minutes.type = 'number';
    minutes.min = '1';
    minutes.step = '1';
    minutes.max = String(Math.floor(0xffffffff / 60));
    minutes.value = '60';
    const minutesLabel = node('label', 'Repeat every (minutes)', 'ac-field-label');
    minutesLabel.htmlFor = minutes.id;
    const visible = () => !dialog.hidden && q('#ac-dialog-content').contains(list) && project?.id === projectId;
    const read = async () => {
      try {
        const records = await invoke('reminder_schedules', { projectId });
        if (!visible()) return;
        if (!Array.isArray(records) || !records.every(record => record?.projectId === projectId && id(record.id)
          && typeof record.message === 'string' && Number.isSafeInteger(record.nextDueAt) && Number.isSafeInteger(record.intervalSeconds)
          && record.intervalSeconds > 0 && typeof record.enabled === 'boolean')) throw new Error('The desktop engine returned an invalid reminder list.');
        list.replaceChildren();
        if (!records.length) list.append(node('li', 'No reminders scheduled.'));
        for (const record of records) {
          const row = node('li');
          const interval = record.intervalSeconds % 60 === 0 ? record.intervalSeconds / 60 + ' min' : record.intervalSeconds + ' sec';
          const detail = record.enabled ? 'Every ' + interval + ' · Next ' + new Date(record.nextDueAt * 1000).toLocaleString() : 'Stopped';
          row.append(node('strong', record.message), node('p', detail, 'art-mini-meta'));
          if (record.enabled) {
            const stop = button('Stop', 'ac-text-button cursor-interaction');
            stop.setAttribute('aria-label', 'Stop ' + record.message);
            stop.addEventListener('click', async () => {
              stop.disabled = true;
              try {
                const stopped = await invoke('reminder_stop', { projectId, scheduleId: record.id });
                if (!visible()) return;
                status.textContent = stopped ? 'Reminder stopped.' : 'The reminder was already stopped or unavailable.';
                await read();
              } catch (error) {
                if (visible()) { status.textContent = failure(error); stop.disabled = false; }
              }
            });
            row.append(stop);
          }
          list.append(row);
        }
      } catch (error) {
        if (visible()) status.textContent = failure(error);
      }
    };
    openEditor('Project reminders', [intro, list, status, messageLabel, message, minutesLabel, minutes], 'Schedule reminder', async () => {
      const value = Number(minutes.value);
      if (!message.value.trim() || !Number.isSafeInteger(value) || value < 1 || value > Number(minutes.max)) {
        workspaceError = 'Enter a message and a positive repeat interval in minutes.';
        return false;
      }
      try {
        await invoke('reminder_create', { projectId, message: message.value.trim(), intervalSeconds: value * 60 });
        if (visible()) { message.value = ''; status.textContent = 'Reminder scheduled.'; await read(); }
        return true;
      } catch (error) {
        workspaceError = failure(error);
        return false;
      }
    }, false);
    void read();
  }

  function disposeLiterature() {
    literaturePanel?.dispose();
    literaturePanel = null;
  }

  function openLiteratureEvidence(projectId) {
    const scope = binding;
    const panel = node('section', '', 'ac-literature-evidence');
    openEditor('Workspace Evidence', [panel], '', () => false);
    q('#ac-dialog-primary').hidden = true;
    literaturePanel = window.AthenaNativeLiteratureEvidence.mount(panel, {
      projectId, invoke, getEditions: results.getEntries,
      openEdition(receipt) { closeDialog(); results.openEdition(receipt); },
      askBot(prompt) {
        if (!scope || binding !== scope || scope.archive || project?.id !== projectId || isBlocked() || runActive(latest())) {
          throw new Error('Open an idle conversation in this project to ask Research Bot.');
        }
        const bot = botProfile(scope.directBot || 'paper-explorer');
        if (!capabilities().bot_direct || !bot?.enabled) throw new Error('Enable the research bot for this conversation.');
        team.setMode('single');
        team.selectBot(bot.id);
        if (routeBot()?.id !== bot.id) throw new Error('Select the research bot in the conversation and try again.');
        const draft = composer.getValue();
        closeDialog();
        composer.setValue(draft ? draft + '\n\n' + prompt : prompt);
        composer.focus();
      }
    });
    panel.querySelector('input[type="search"]').focus();
  }

  function openPaperDiscovery() {
    if (isBlocked() || !project || capabilities().paperDiscovery !== true) return;
    const projectId = project.id;
    dialogOpener = document.activeElement;
    if (root.clientWidth <= 600) toggleSidebar(false);
    if (capabilities().literatureEvidence) return openLiteratureEvidence(projectId);
    const providers = new Map([['crossref', 'Crossref'], ['pubmed', 'PubMed'], ['europe-pmc', 'Europe PMC'], ['arxiv','arXiv']]);
    const source = node('select', '', 'ac-select');
    source.id = 'ac-native-paper-index';
    for (const [key, name] of providers) source.append(new Option(name, key));
    const sourceLabel = node('label', 'Literature index', 'ac-field-label');
    sourceLabel.htmlFor = source.id;
    const query = node('input', '', 'ac-select');
    query.type = 'search';
    query.id = 'ac-native-paper-query';
    query.maxLength = 500;
    const queryLabel = node('label', 'Search query', 'ac-field-label');
    queryLabel.htmlFor = query.id;
    const status = node('p', '', 'art-mini-meta');
    status.setAttribute('role', 'status');
    const matches = node('div');
    const visible = () => !dialog.hidden && q('#ac-dialog-content').contains(matches) && project?.id === projectId;
    openEditor('Literature', [sourceLabel, source, queryLabel, query, status, matches], 'Search', async () => {
      const selected = source.value;
      const value = query.value.trim();
      status.textContent = '';
      matches.replaceChildren();
      if (!providers.has(selected) || !value) { workspaceError = 'Choose a literature index and enter a query.'; return false; }
      status.textContent = 'Searching ' + providers.get(selected) + '…';
      source.disabled = query.disabled = true;
      try {
        const response = await invoke('paper_search', { projectId, source: selected, query: value });
        if (!visible()) return true;
        if (!window.AthenaNativeResults.validEdition(response?.receipt, projectId) || response.receipt.media_type !== 'application/json' ||
          !Array.isArray(response.papers) || response.papers.length > 5 || !response.papers.every(paper =>
            typeof paper?.title === 'string' && id(paper.id) && (paper.year == null || Number.isSafeInteger(paper.year)) &&
            (paper.doi == null || typeof paper.doi === 'string'))) throw new Error('The desktop engine returned invalid literature results.');
        const list = node('ul', '', 'ac-native-edition-list');
        for (const paper of response.papers) {
          const item = node('li');
          const metadata = [paper.year, paper.doi ? 'DOI ' + paper.doi : null].filter(value => value != null).join(' · ');
          item.append(node('strong', paper.title || 'Untitled record'));
          if (metadata) item.append(node('p', metadata, 'art-mini-meta'));
          list.append(item);
        }
        status.textContent = (response.papers.length === 1 ? '1 paper found.' : response.papers.length + ' papers found.') +
          ' Search results saved as ' + response.receipt.name + ' · v' + response.receipt.version + '.';
        if (list.childElementCount) matches.append(list);
        if (capabilities().publications === true) {
          const view = button('Open published edition', 'ac-text-button cursor-interaction');
          view.addEventListener('click', () => {
            if (!visible()) return;
            closeDialog();
            openPanel('results', papersButton);
            results.openEdition(response.receipt);
          });
          matches.append(view);
        }
        return true;
      } catch (error) {
        if (visible()) { status.textContent = ''; workspaceError = failure(error); }
        return false;
      } finally {
        source.disabled = query.disabled = false;
      }
    }, false);
  }

  function showBotEditor(bot = null) {
    if (isBlocked() || !project || !capabilities().bot_registry) return;
    dialogOpener = document.activeElement;
    if (root.clientWidth <= 600) toggleSidebar(false);
    const field = (tag, title, value) => {
      const control = node(tag, '', 'ac-select');
      control.id = 'ac-bot-' + title.toLowerCase().replaceAll(' ', '-');
      const label = node('label', title, 'ac-field-label');
      label.htmlFor = control.id;
      if (value != null) control.value = value;
      return [label, control];
    };
    const [nameLabel, name] = field('input', 'Bot name', bot?.name);
    name.maxLength = 120;
    const [roleLabel, role] = field('select', 'Bot role');
    role.append(...[['overall', 'Overall'], ['mission', 'Mission'], ['worker', 'Worker'], ['reviewer', 'Reviewer']].map(([id, text]) => new Option(text, id)));
    role.value = bot?.role || 'worker';
    const [instructionsLabel, instructions] = field('textarea', 'Bot instructions', bot?.instructions);
    instructions.rows = 3;
    const [modelLabel, model] = field('select', 'Bot model');
    model.append(new Option(bot?.model && !models.includes(bot.model) ? 'Keep ' + bot.model + ' (unavailable)' : 'Choose later', ''), ...models.map(tag => new Option(tag, tag)));
    model.value = models.includes(bot?.model) ? bot.model : '';
    const [enabledLabel, enabled] = field('input', 'Bot enabled');
    enabled.type = 'checkbox';
    enabled.checked = bot?.enabled ?? true;
    const more=[];
    if(bot && bot.id !== 'chief' && scopedRouting()){
      const direct=button('Open direct conversation'), remove=button('Remove bot');
      direct.addEventListener('click',async()=>{if(await changeSelection('bot_open_session',{projectId:project.id,botId:bot.id,revision:bot.revision})) closeDialog();});
      remove.addEventListener('click',()=>openEditor('Remove '+bot.name,[node('p','Existing conversations and receipts stay in the project.')],'Remove',async()=>{
        try{await invoke('bot_delete',{projectId:project.id,botId:bot.id,revision:bot.revision});await loadBots(project.id);return true;}
        catch(error){workspaceError=failure(error);return false;}
      },true,true));
      more.push(direct,remove);
    }
    openEditor(bot ? 'Configure bot' : 'New bot', [
      nameLabel, name, roleLabel, role, modelLabel, model, instructionsLabel, instructions, enabledLabel, enabled,...more
    ], bot ? 'Save changes' : 'Create bot', async () => {
      if (!name.value.trim()) return false;
      const draft = { name: name.value.trim(), role: role.value, instructions: instructions.value, enabled: enabled.checked,
        model: model.value && model.value !== bot?.model ? model.value : null };
      return saveBot(draft, bot);
    });
  }

  function closeDialog() {
    if (changing) return;
    disposeLiterature();
    editorDialog?.close?.();
    dialog.hidden = true;
    syncOverlay();
    if (dialogOpener?.isConnected && dialogOpener.getClientRects().length) dialogOpener.focus();
    else composer.focus();
  }

  let allProjectSessions = {};
  const collapsedProjects = new Set();
  const expandedMoreProjects = new Set();
  let allSessionsFetchId = 0;

  function iconOnlyButton(label, iconName, onClick) {
    const el = document.createElement('button');
    el.type = 'button';
    el.className = 'ac-icon-action cursor-interaction';
    el.title = label;
    el.setAttribute('aria-label', label);
    el.innerHTML = '<i data-lucide="' + iconName + '" aria-hidden="true"></i>';
    el.onclick = e => { e.stopPropagation(); onClick(e); };
    return el;
  }

  function refreshAllProjectSessions() {
    const seq = ++allSessionsFetchId;
    void invoke('list_all_project_sessions')
      .then(map => {
        if (seq !== allSessionsFetchId || !map || typeof map !== 'object') return;
        allProjectSessions = map;
        navSignature = '';
        renderNavigation();
      })
      .catch(() => {});
  }

  window.addEventListener('athena:session-renamed', e => {
    const detail = e?.detail;
    if (detail?.snapshot) {
      applySnapshot(detail.snapshot);
    }
    refreshAllProjectSessions();
  });

  function renderNavigation() {
    const list = q('#ac-live-projects');
    const busy = isBlocked();
    if (project?.id && Array.isArray(snapshot?.sessions)) {
      allProjectSessions[project.id] = snapshot.sessions;
    }
    const signature = JSON.stringify([
      snapshot?.projects,
      snapshot?.sessions,
      allProjectSessions,
      [...collapsedProjects],
      [...expandedMoreProjects],
      project?.id,
      binding?.sessionId,
      busy,
    ]);
    q('[data-action="new-project"]').disabled = busy || !capabilities().projects;
    newChat.disabled = busy || !capabilities().sessions;
    remindersButton.hidden = panel.hidden || panelTab !== 'tools' || capabilities().reminderManagement !== true;
    remindersButton.disabled = busy || !project;
    papersButton.hidden = capabilities().paperDiscovery !== true || panel.hidden || panelTab !== 'results';
    papersButton.disabled = busy || !project;
    browserButton.hidden = panel.hidden || panelTab !== 'tools' || capabilities().system_web_links !== true;
    browserButton.disabled = busy || !project;
    for (const control of [q('[data-action="new-research"]'), browserButton, remindersButton]) {
      control.title = control.disabled ? (busy ? 'Wait for the current operation to finish.' : !project ? 'Create or open a project first.' : 'Unavailable in this workspace.') : '';
    }
    if (signature === navSignature) return;
    navSignature = signature;
    const focused = document.activeElement?.dataset;
    list.replaceChildren();
    recent.replaceChildren();
    if (!snapshot?.projects.length) list.append(node('p', snapshot ? 'No projects yet. Create one to use conversations, browser and reminders.' : 'Loading projects…', 'ac-project-empty'));
    for (const item of snapshot?.projects || []) {
      const group = node('div', '', 'ac-live-project');
      const current = item.id === project?.id;
      const collapsed = collapsedProjects.has(item.id);
      const projectRow = node('div', '', 'ac-project-row');
      const pick = button('', 'ac-project-label cursor-interaction' + (current ? ' ac-selected' : ''));
      pick.dataset.selectProject = item.id;
      if (current) pick.setAttribute('aria-current', 'true');
      pick.title = item.name;
      pick.disabled = busy || !capabilities().projects;
      pick.innerHTML = '<i data-lucide="folder" aria-hidden="true"></i><span></span>';
      pick.querySelector('span').textContent = item.name;
      const folderActions = node('div', '', 'ac-project-actions');
      const newSessionBtn = iconOnlyButton('New conversation in ' + item.name, 'plus', async () => {
        if (item.id !== project?.id) {
          await changeSelection('select_project', { projectId: item.id });
        }
        await changeSelection('create_session', { projectId: item.id, name: 'New conversation' });
        refreshAllProjectSessions();
      });
      newSessionBtn.disabled = busy || !capabilities().sessions;
      const openFinder = iconOnlyButton('Open folder in Finder', 'folder-open', () => {
        void invoke('open_project_folder', { projectId: item.id }).catch(() => {});
      });
      openFinder.disabled = busy;
      const delProject = iconOnlyButton('Delete project', 'trash-2', () => {
        openEditor(
          'Delete project',
          [node('p', `Delete project "${item.name}" and move its local folder to Trash?`)],
          'Delete',
          async () => {
            const ok = await changeSelection('delete_project', { projectId: item.id });
            if (ok) refreshAllProjectSessions();
            return ok;
          },
        );
      });
      delProject.disabled = busy;
      folderActions.append(newSessionBtn, openFinder, delProject);
      projectRow.append(pick, folderActions);
      group.append(projectRow);
      if (!collapsed) {
        const projectSessions = Array.isArray(allProjectSessions[item.id])
          ? allProjectSessions[item.id]
          : (current ? (snapshot.sessions || []) : []);
        if (projectSessions.length) {
          const threads = node('div', '', 'ac-threads ac-project-threads');
          const showAll = expandedMoreProjects.has(item.id);
          const visible = showAll ? projectSessions : projectSessions.slice(0, 5);
          for (const session of visible) {
            const selected = current && session.id === binding?.sessionId;
            const select = button(session.name, 'ac-thread-item cursor-interaction' + (selected ? ' ac-selected' : ''));
            select.dataset.selectSession = session.id;
            select.dataset.projectId = item.id;
            select.title = session.name;
            if (selected) select.setAttribute('aria-current', 'page');
            select.disabled = busy || !capabilities().sessions;
            const row = node('div','','ac-recent-row');
            row.append(select);
            const rowActions = node('div', '', 'ac-session-actions');
            const rename = iconOnlyButton('Rename conversation', 'pencil', () => {
              const input = node('input','','ac-select'); input.value=session.name; input.maxLength=120;
              input.setAttribute('aria-label','Conversation name');
              openEditor('Rename conversation',[input],'Save', async () => {
                const ok = await changeSelection('rename_session',{projectId:item.id,sessionId:session.id,name:input.value.trim()});
                if (ok) refreshAllProjectSessions();
                return ok;
              });
              input.select();
            });
            rename.disabled = busy;
            const delSession = iconOnlyButton('Delete conversation', 'trash-2', () => {
              openEditor(
                'Delete conversation',
                [node('p', `Delete "${session.name}" and move its local chat folder to Trash?`)],
                'Delete',
                async () => {
                  const ok = await changeSelection('delete_session', { projectId: item.id, sessionId: session.id });
                  if (ok) refreshAllProjectSessions();
                  return ok;
                },
              );
            });
            delSession.disabled = busy;
            rowActions.append(rename, delSession);
            row.append(rowActions);
            threads.append(row);
          }
          if (projectSessions.length > 5) {
            const moreBtn = button(showAll ? '접기' : '더 보기', 'ac-more-threads cursor-interaction');
            moreBtn.onclick = () => {
              if (showAll) expandedMoreProjects.delete(item.id);
              else expandedMoreProjects.add(item.id);
              navSignature = '';
              renderNavigation();
            };
            threads.append(moreBtn);
          }
          group.append(threads);
        }
      }
      list.append(group);
    }
    const recentSection = recent.closest('.ac-sidebar-section') || recent.parentElement;
    if (recentSection && recentSection !== list.parentElement) recentSection.hidden = true;
    if (window.lucide?.createIcons) window.lucide.createIcons({ root: list });
    if (!busy && focused?.selectProject) list.querySelector('[data-select-project="' + CSS.escape(focused.selectProject) + '"]')?.focus({ preventScroll: true });
    if (!busy && focused?.selectSession) list.querySelector('[data-select-session="' + CSS.escape(focused.selectSession) + '"]')?.focus({ preventScroll: true });
  }

  function updateHeader(state) {
    const tabs = {results:state.artifacts.length,flow:state.runs?.length,team:state.tasks.some(t => t.delegated) || teamMode === 'team'};
    for (const btn of panelActions.children) {
      const tab = btn.dataset.chatTarget, selected = !panel.hidden && panelTab === tab;
      btn.hidden = !selected && !tabs[tab];
      btn.setAttribute('aria-pressed',String(selected));
      btn.dataset.morphTooltip = btn.title;
    }
  }

  async function openMcp() {
    if (!await ensureChat()) return;
    const scope = binding;
    let list;
    try { list = await invoke('chat_mcp_tools',{projectId:scope.projectId,sessionId:scope.sessionId}); }
    catch (err) { scope.operationError = failure(err); scheduleRender(); return; }
    if (scope !== binding || !dialog.hidden) return;
    if (!list.length) {
      openEditor('MCP tools',[node('p','This project has no approved local MCP tools. Registrations are managed in the Athena CLI.')],'Done',async()=>true);
      return;
    }
    const picker = node('select','','ac-select'), args = node('textarea','','ac-select');
    picker.setAttribute('aria-label','Approved MCP tool'); args.setAttribute('aria-label','Tool arguments (JSON)');
    list.forEach((entry,i) => picker.append(new Option(entry.serverId + ' / ' + entry.tool,String(i))));
    const schema = node('details'); schema.append(node('summary','Accepted arguments'),node('pre'));
    const description = node('p');
    const select = () => { const entry = list[Number(picker.value)]; description.textContent = entry.endpoint;
      schema.lastChild.textContent = JSON.stringify(entry.inputSchema,null,2); args.value = '{}'; };
    picker.onchange = select; select();
    openEditor('Run an MCP tool',[picker,description,schema,args],'Review call', async () => {
      if (scope !== binding) return false;
      try {
        const entry = list[Number(picker.value)], parameters = JSON.parse(args.value);
        await invoke('chat_mcp_call',{projectId:scope.projectId,sessionId:scope.sessionId,
          request:{serverId:entry.serverId,registrationSha256:entry.registrationSha256,tool:entry.tool,arguments:parameters}});
        if (binding === scope) await replay(scope);
        return true;
      } catch (err) { workspaceError = failure(err); return false; }
    },true,true);
  }

  const chatControls = window.AthenaNativeChatControls.mount(root,{
    button,node,attach:attachButton,removeAttachment,limits:runLimits,
    tools:()=>openPanel('tools'),mcp:openMcp,onSettings:()=>openSettings('models'),onRefresh:loadModels,
    onChoose(value) { modelSelect.value=value; modelSelect.dispatchEvent(new Event('change')); },
    async readCatalog() {
      if (!capabilities().nativeProviderSettings) return {};
      const [profiles, adapters] = await Promise.all([
        invoke('list_provider_profiles').catch(()=>[]),
        invoke('provider_catalog').catch(()=>[]),
      ]);
      const active = profiles.find(p=>p.id === snapshot?.activeProviderProfileId);
      const models = await invoke('discover_provider_models',{profileId:active?.id || null,revision:active?.revision || null}).catch(()=>[]);
      return {profiles,models,adapters};
    }
  });
  function renderModels(state) {
    const busy = runActive(state) || isBlocked();
    const options = models.map(model => new Option(model, model));
    const selected = project?.model || pendingModel;
    if (selected && !models.includes(selected)) options.unshift(new Option(selected + ' (unavailable)', selected, false, true));
    const provider = snapshot?.providerId || 'ollama';
    const local = provider === 'ollama';
    modelSelect.title = 'Project model · ' + provider;
    modelLabel.textContent = modelSelect.title;
    refreshModels.dataset.morphTooltip = 'Refresh ' + provider + ' models';
    const label = local
      ? (listing ? 'Loading local models…' : modelsError ? 'Local models unavailable' : models.length ? 'Choose a local model' : 'No local models installed')
      : (listing ? 'Loading ' + provider + ' models…' : modelsError ? provider + ' models unavailable' : models.length ? 'Choose a ' + provider + ' model' : 'No models returned by ' + provider);
    options.unshift(new Option(label, ''));
    options[0].disabled = true;
    const signature = JSON.stringify([label, selected, models]);
    if (modelSelect.dataset.signature !== signature) {
      modelSelect.replaceChildren(...options);
      modelSelect.dataset.signature = signature;
    }
    modelSelect.value = selected;
    modelSelect.disabled = busy || !models.length || !capabilities().modelSelection;
    refreshModels.disabled = listing || !capabilities().modelSelection;
    chatControls.update({selected,models,provider,activeId:snapshot?.activeProviderProfileId,locked:busy || !capabilities().modelSelection,
      loading:listing,error:modelsError,canMcp:capabilities().chatMcp === true});
  }

  const researchLabels = {
    register_hypothesis:'Register a hypothesis',propose_mission:'Prepare a mission proposal',
    review_proposal:'Review the proposal',run_approved:'Open approved experiment',
    continue_manuscript:'Continue to manuscript',review_manuscript:'Review the manuscript',
  };
  const researchKey = r => JSON.stringify([r.project,r.name,r.version,r.sha256]);
  function manuscriptRequested(goal) {
    return /(?:논문|원고).{0,30}(?:초안|작성|써\s*줘|쓰고|작성해)|(?:write|writing|draft|prepare|compose).{0,40}(?:manuscript|paper)|(?:manuscript|paper)\s+draft/i.test(goal);
  }
  function researchSteps(state) {
    const steps = new Map(), origins = new Map();
    const prompts = new Map(state.messages.filter(m => m.role === 'user' && m.workflow?.stage === 'emg_analysis').map(m => [m.runId,m.text]));
    for (const item of state.artifacts) {
      const next = item.next;
      if (next?.kind === 'register_hypothesis') {
        const goal = prompts.get(item.runId);
        if (goal && manuscriptRequested(goal)) {
          const key = researchKey(item.receipt);
          if (!origins.has(key)) origins.set(key,new Set());
          origins.get(key).add(goal);
        }
      }
    }
    for (const item of state.artifacts) {
      const key = researchKey(item.receipt), next = item.next;
      steps.delete(key);
      if (!next || !Object.hasOwn(researchLabels,next.kind)) continue;
      const goals = next.analysis ? [...origins.get(researchKey(next.analysis)) || []] : [];
      if (next.kind === 'continue_manuscript' && (!goals.length || !capabilities().paperWriting)) continue;
      steps.set(key, {kind:next.kind,runId:item.runId,goals,label:researchLabels[next.kind]});
    }
    return steps;
  }
  function researchStep(receipt) {
    return binding && window.AthenaNativeResults.validEdition(receipt,binding.projectId) ?
      researchSteps(latest()).get(researchKey(receipt)) : null;
  }
  function studySources(checkpoint, goal) {
    const state = latest(), matches = state.artifacts.filter(item =>
      item.next?.kind === 'continue_manuscript' && researchKey(item.receipt) === researchKey(checkpoint));
    const analyses = new Set(matches.filter(item=>item.next.analysis).map(item=>researchKey(item.next.analysis)));
    if (analyses.size !== 1) return [];
    const origins = new Set(state.artifacts.filter(item => item.next?.kind === 'register_hypothesis' &&
      analyses.has(researchKey(item.receipt))).map(item=>item.runId));
    const prompts = state.messages.filter(m=>m.role === 'user' && m.workflow?.stage === 'emg_analysis' && origins.has(m.runId));
    const exact = goal ? prompts.filter(m=>m.text === goal) : [];
    const candidates = exact.length ? exact : prompts;
    if (candidates.length !== 1) return [];
    return state.artifacts.filter(item=>item.runId === candidates[0].runId &&
      item.receipt.media_type === 'application/json' && item.receipt.name === 'discovery-crossref.json').map(item=>item.receipt);
  }
  function openResearchStep(receipt) {
    const scope = binding, step = researchStep(receipt);
    if (!step || scope.archive || runActive(latest())) return;
    if (step.kind !== 'continue_manuscript') {
      openPanel('results');
      results.openEdition(receipt);
    } else if (step.goals.length === 1) {
      void openVerifiedManuscript(scope,step.goals[0],receipt).catch(error=>{scope.operationError=failure(error);scheduleRender();});
    } else {
      const choice = node('select','','ac-select'), label = node('label','Recorded request');
      choice.append(new Option('Choose a research request',''));
      step.goals.forEach((goal,i)=>choice.append(new Option(goal,String(i))));
      label.append(choice);
      openEditor('Continue to manuscript',[label],'Use request',async()=>{
        if (!choice.value || scope !== binding) return false;
        return openVerifiedManuscript(scope,step.goals[Number(choice.value)],receipt);
      });
    }
  }
  function getContext() {
    const focused = routeBot(), lead = focused?.id || 'chief';
    const pins = teamMode === 'team' ? delegates() : [];
    const workflowBots = !actorSelectionValid() ? [] : scopedRouting() ? bots.filter(bot => bot.id === lead || pins.some(pin => pin.botId === bot.id && pin.revision === bot.revision)) : bots;
    return {projectId:project?.id,sessionId:binding?.sessionId,model:modelFor(routeBot()),researchModel:project?.model,bots,workflowBots,
      executionScope:scopedRouting() ? executionScope : undefined,
      capabilities:capabilities(),timeoutSeconds,maxTokens,costLimit,researchStep,studySources,openResearchStep,refreshWorkflow};
  }
  function refreshWorkflow() { if(binding) return replay(binding); }
  function openEngineering() {
    if(!binding || binding.archive || !capabilities().engineeringRuns || isBlocked()) return;
    window.AthenaNativeEngineering?.open({
      invoke, getContext, openEditor, node, failure, onCommitted: refreshWorkflow,
      onOpenSurface(surface, execution) {
        const ref = window.AthenaSurfaceContract?.createPublicationRefFromReceipt?.(surface?.artifact, { surfaceKind: surface?.kind });
        if (ref) {
          closeDialog();
          openPanel('results');
          surfaceWorkspace?.openTab({ ref, resultKind: surface.kind, execution }, { expand: true });
        }
      }
    });
  }
  function openCodeMode() {
    if (!binding || binding.archive || !capabilities().code_mode || isBlocked()) return;
    window.AthenaNativeAnalysis?.open({invoke,getContext,openEditor,node,failure,onCommitted:refreshWorkflow});
  }
  function openKnowledge() {
    if (!project || !capabilities().researchKnowledge || isBlocked()) return;
    window.AthenaNativeKnowledge?.open({
      invoke, failure, openEditor,
      getContext:()=>({...getContext(), readOnly:!!binding?.archive, botId:routeBot()?.id || null}),
      openEdition(edition) { closeDialog(); openPanel('results'); results.openEdition(edition); }
    });
  }
  let flowSelection = null;
  function appendDelegation(row, tool) {
    if (!tool.members?.length) return;
    const labels = {
      delegated: 'Delegated', 'run.completed': 'Result received', 'run.failed': 'Failed',
      'run.cancelled': 'Cancelled', 'run.interrupted': 'Interrupted', not_started: 'Did not start',
      result_unavailable: 'Result unavailable', unreported: 'No terminal receipt'
    };
    const children = node('ul', '', 'ac-native-flow-branches');
    children.setAttribute('aria-label', 'Delegated tasks');
    for (const member of tool.members) {
      const item = node('li');
      item.append(node('strong', botProfile(member.botId)?.name || 'Research bot'),
        node('span', labels[member.state] || 'Unknown', 'art-mini-meta'));
      children.append(item);
    }
    row.append(children);
  }
  function renderWorkbench(state) {
    papersButton.hidden = capabilities().paperDiscovery !== true || panel.hidden || panelTab !== 'results';
    syncExtensions();
    if (binding?.sessionId && surfaceWorkspace) {
      surfaceWorkspace.syncWithSnapshot({ sessionId: binding.sessionId, projectId: project?.id || null }, resolveNativeSurfaceRef);

    }
    if (panel.hidden || panelTab !== 'results') results.hide();
    if (panel.hidden) return;
    if (panelTab === 'results') {
      const { navigation, citationVerification } = browserCapabilities();
      results.show(project?.id || null, capabilities().publications === true, capabilities().researchBoard === true,
        navigation || citationVerification, capabilities().measurementScheduling === true);
      if (binding?.sessionId && surfaceWorkspace) {
        surfaceWorkspace.syncWithSnapshot({ sessionId: binding.sessionId, projectId: project?.id || null }, resolveNativeSurfaceRef);
      }
      return;
    }
    if (panelTab !== 'flow') return;
    const host = q('#ac-workbench-slot');
    const selected = flowSelection?.session === binding?.sessionId && state.runs?.find(item => item.id === flowSelection.run);
    const run = selected || state.run;
    const graphTools = state.tools.filter(tool => tool.runId === run?.id);
    const outputs = state.artifacts.filter(item => item.runId === run?.id);
    const operations = state.tasks.filter(task => task.runId === run?.id && task.operation);
    const signature = JSON.stringify([panelTab, binding?.sessionId, Boolean(binding?.studyView), run, runActor(run), state.tasks, outputs, operations.map(task =>
      window.AthenaEngineAdapter.describeWorkflowTask(task,bots)),
      graphTools.map(tool => [tool.key, tool.status, tool.members?.map(child => [child.botId, child.state, botProfile(child.botId)?.name])])]);
    if (host.dataset.signature === signature) { chatStudy.render(); return; }
    host.dataset.signature = signature;
    const area = node('div', '', 'art-inspector-scroll');
    if (binding?.studyView) { area.append(chatStudyHost); chatStudy.render(); }
    area.append(node('h2', 'Run history'));
    if (!run) {
      area.append(node('p', 'No runs recorded in this conversation.', 'art-empty-note'));
    } else {
      const runStatus = statusLabel[run.status];
      area.append(node('p', (selected ? 'Selected ' : 'Latest ') + runActor(run) + ' run · ' + runStatus, 'art-mini-meta'));
      if (state.runs.length > 1) {
        const select = node('select', '', 'ac-select');
        select.setAttribute('aria-label', 'Inspect a recorded run');
        select.append(new Option('Follow latest run', ''));
        state.runs.forEach((item, index) => {
          select.append(new Option((index + 1) + ' · ' + (item.goal || runActor(item)), item.id));
        });
        select.value = selected ? run.id : '';
        select.addEventListener('change', () => {
          flowSelection = select.value ? { session: binding.sessionId, run: select.value } : null;
          renderWorkbench(latest());
        });
        area.append(select);
      }
      const tasks = state.tasks.filter(task => task.runId === run.id);
      if (tasks.length && window.AthenaWorkflowGraph) {
        const graph = window.AthenaWorkflowGraph.project({run,tasks:tasks.map(task => ({...task,parentTaskId:task.delegated ? task.parentTaskId : null}))});
        const graphView = node('div','','ac-chat-graph');
        const actor = task => botProfile(task.botId)?.name || (task.botId === 'chief' ? 'Chief' : 'Research bot');
        graphView.innerHTML = window.AthenaWorkflowGraph.render(graph,{taskTitle:task => task.delegated ? actor(task) : task.title});
        const zoom = graphView.querySelector('[aria-label="Graph zoom"]');
        zoom?.remove();
        const detail = node('div','','ac-task-detail');
        const inspect = task => {
          const items = [['Agent',actor(task)],['Model',task.model || 'Not recorded'],['Status',statusLabel[task.status] || task.status],['Elapsed','Not recorded'],
            ['Input',task.inputSummary],['Output',task.outputSummary],['Error',task.errorCode]].filter(([,value]) => value);
          const fields = node('dl');
          for (const [label,value] of items) fields.append(node('dt',label),node('dd',value));
          detail.replaceChildren(node('h3',task.title),fields);
          for (const r of task.editions || []) {
            const open = button(r.name,'ac-text-button');
            open.onclick = () => { openPanel('results'); results.openEdition(r); };
            detail.append(open);
          }
        };
        graphView.addEventListener('click', event => {
          const selected = event.target.closest('[data-awv-task]');
          const task = tasks.find(t => t.id === selected?.dataset.awvTask);
          if (!task) return;
          for (const b of graphView.querySelectorAll('[data-awv-task]')) b.setAttribute('aria-pressed',String(b === selected));
          inspect(task);
        });
        area.append(graphView,detail);
      }
      const rounds = node('ol', '', 'ac-native-rounds');
      for (const round of run.rounds) {
        const row = node('li');
        row.append(node('strong', 'Round ' + round.round), node('p', [round.model, round.completed ? 'Completed' : 'Requested'].join(' · '), 'art-mini-meta'));
        for (const tool of graphTools.filter(tool => tool.round === round.round)) {
          const title = tool.name === 'descriptive_stats' ? 'Descriptive statistics' : tool.name === 'delegate_team' ? 'Team delegation' : 'Tool receipt';
          const detail = button(title + ' · ' + statusLabel[tool.status], 'ac-text-button cursor-interaction');
          detail.dataset.nativeTool = tool.key;
          row.append(detail);
          appendDelegation(row, tool);
        }
        rounds.append(row);
      }
      area.append(rounds);
      if (operations.length) {
        const tasks = node('ul', '', 'ac-native-flow-branches');
        tasks.setAttribute('aria-label','Recorded research tasks');
        for (const task of operations) {
          const {title,participants,status} = window.AthenaEngineAdapter.describeWorkflowTask(task,bots);
          const row = node('li');
          row.append(node('strong',title),node('p',participants + ' · ' + status,'art-mini-meta'));
          const inputs = task.dependencies.map(id => operations.find(prior => prior.id === id)?.title).filter(Boolean);
          if (inputs.length) row.append(node('p','Inputs from ' + inputs.join(', '),'art-mini-meta'));
          for (const receipt of task.editions) {
            const open = button(receipt.name + ' · v' + receipt.version,'ac-text-button cursor-interaction');
            open.addEventListener('click',() => { openPanel('results'); results.openEdition(receipt); });
            row.append(open);
          }
          tasks.append(row);
        }
        area.append(tasks);
      }
      if (outputs.length) {
        const group = node('div', '', 'ac-native-edition-actions');
        group.setAttribute('aria-label', 'Published by this run');
        for (const {receipt} of outputs) {
          const open = button(receipt.name + ' · v' + receipt.version, 'ac-text-button cursor-interaction');
          open.addEventListener('click', () => { openPanel('results'); results.openEdition(receipt); });
          group.append(open);
        }
        area.append(group);
      }
      const usage = run.usage;
      area.append(node('p', 'Input tokens ' + (usage.inputTokens ?? 'unknown') + ' · Output tokens ' + (usage.outputTokens ?? 'unknown'), 'art-mini-meta'));
      if (state.runs.length > 1) area.append(node('p', state.runs.length + ' recorded runs', 'art-mini-meta'));
    }
    host.replaceChildren(area);
  }

  function scheduleRender() {
    if (!renderFrame) renderFrame = setTimeout(() => { renderFrame = 0; render(); }, 16);
  }

  function render() {
    const state = latest();
    const active = runActive(state);
    executionMode.hidden = capabilities().autonomousStudy !== true;
    executionMode.disabled = active || isBlocked();
    startResearch.hidden = executionMode.hidden;
    updateStudyCard();
    workspaceStudy?.render();
    const session = snapshot?.sessions.find(item => item.id === binding?.sessionId);
    const target = routeBot();
    const error = workspaceError || binding?.error || binding?.operationError || modelsError || botsError;
    const base = !snapshot ? (connecting ? 'Connecting to the desktop engine…' : 'Desktop engine unavailable')
      : !project ? pendingModel ? '' : 'Choose a model to begin.'
        : !session ? 'Start a conversation in this project.'
          : binding.loading ? 'Restoring conversation…'
            : binding.archive ? 'Read-only Pi archive'
            : teamMode === 'optimize' ? 'Optimize · RC low-pass filter'
            : active ? binding?.studyView?.live ? 'Research is running' : runActor(state.run) + ' is running'
              : chosenMention && !target ? 'The selected mention changed or is unavailable. Remove it and choose the bot again.'
              : state.run?.status === 'failed' ? 'Run failed' + (state.run.errorCode ? ' · ' + state.run.errorCode : '')
                : state.run?.status === 'cancelled' ? 'Run cancelled'
                  : state.run?.status === 'interrupted' ? 'Run interrupted'
                    : teamMode === 'team' ? teamIssue() || 'Team · ' + teamMembers.length + (teamMembers.length === 1 ? ' member selected' : ' members selected')
                    : target ? !target.enabled ? 'This bot is disabled.' : !modelFor(target) ? 'Choose a model for ' + target.name
                      : !models.includes(modelFor(target)) ? 'The bot model is unavailable.' : 'Direct to ' + target.name + ' · ' + modelFor(target)
                    : !project.model ? 'Choose a model to send a message.'
                      : !models.includes(project.model) ? 'The project model is unavailable.'
                        : 'Local desktop engine';
    const set = (element, content) => { if (element.textContent !== content) element.textContent = content; };
    root.dataset.chatEmpty = String(!state.messages.length && !binding?.archive && !active && !binding?.loading);
    set(q('#ac-thread-title'), session?.name || 'New conversation');
    set(q('.ac-header-title > span'), project?.name || '');
    set(projectCaption, project?.name || 'No project selected');
    const quiet = !active && !binding?.error && !binding?.archive && ['Local desktop engine','','Start a conversation in this project.'].includes(base);
    set(sessionStatus, quiet ? '' : base);
    sessionStatus.hidden = quiet;
    projectCaption.parentElement.hidden = !project;
    updateHeader(state);
    emptyMessage.hidden = !!(state.messages.length || binding?.archive?.entries.length || active || binding?.loading);
    emptyMessage.hidden ||= root.dataset.chatEmpty === 'true' && !binding?.error;
    set(emptyMessage, session ? binding.error ? 'Conversation history unavailable.' : binding.archive ? 'This archive branch has no public messages.' : 'No messages yet.' : !snapshot ? base : project ? 'Start a conversation to begin.' : 'Create your first project.');
    set(issueText, error || '');
    retry.hidden = !!snapshot && !binding?.error && !modelsError && !botsError;
    issue.hidden = !error;
    root.dataset.projectId = project?.id || '';
    root.dataset.sessionId = session?.id || '';
    root.dataset.runStatus = state.run?.status || '';
    renderNavigation();
    renderModels(state);
    q('#ast-model-settings-slot').hidden = capabilities().nativeProviderSettings === true;
    currentProvider.textContent = snapshot ? 'Provider · '+(snapshot.providerId || 'Ollama')+' · '+(project?.model || 'No project model selected') : 'Connecting to the desktop host…';
    providerSettings.update(settings.isOpen() && settings.getSection() === 'models');
    localAi.update(settings.isOpen() && settings.getSection() === 'models');
    const canMention = !!binding && !binding.archive && (scopedRouting() || teamMode !== 'team') && mentionsAvailable();
    const mentionable = canMention ? bots.filter(bot => bot.enabled && models.includes(modelFor(bot))) : [];
    const nextMentions = JSON.stringify([canMention, mentionable.map(bot => [bot.id, bot.name, bot.model, bot.revision])]);
    if (nextMentions !== mentionSignature) {
      mentionSignature = nextMentions;
      composer.setBotMentions(mentionable.map(bot => ({ ...bot, caption: modelFor(bot) })), canMention);
    }
    const canStop = capabilities().cancellation === true && (state.run?.botId === 'chief' || capabilities().bot_direct) && state.run?.status === 'running' && !binding?.cancelling && !binding?.stopAccepted;
    const busyLabel = binding?.cancelling || binding?.stopAccepted ? 'Stopping response…' : binding?.admitting ? 'Sending message…' : binding?.studyView?.live ? 'Research is in progress' : runActor(state.run) + ' is working';
    const nextBusy = JSON.stringify([active, canStop, busyLabel, canSend(), binding?.retryStop]);
    if (nextBusy !== busySignature) {
      busySignature = nextBusy;
      composer.setBusy(active, active ? busyLabel : undefined, { canStop, retryStop: binding?.retryStop });
      if (binding) binding.retryStop = false;
    }
    const modelScope = target ? {model:modelFor(target), modelTools:leadTools()} : project;
    const teamLocked = active || changing;
    const teamOptions = bots.map(bot => {
      const pin = teamMembers.find(member => member.botId === bot.id && bot.id !== routeBot()?.id);
      const selected = !!pin;
      const eligible = teamEligible(bot);
      const note = selected && pin.revision !== bot.revision ? 'Profile changed'
        : !bot.enabled ? 'Disabled' : !project?.model ? 'Choose a project model'
          : !eligible ? 'Uses a different model' : '';
      return { id: bot.id, name: bot.name, selected, note,
        disabled: teamLocked || bot.id === (routeBot()?.id || 'chief') || (!selected && (!eligible || teamMembers.length >= 4)) };
    });
    for (const pin of teamMembers) if (!botProfile(pin.botId)) {
      teamOptions.push({ id: pin.botId, name: 'Unavailable profile', selected: true, disabled: teamLocked });
    }
    const teamResults = state.tools.filter(tool => tool.runId === state.run?.id && tool.members).flatMap(tool => tool.members);
    const optimizeAvailable = capabilities().optimize === true && !!session && !session.botId && !binding.archive && !binding.loading;
    optimize.update({ projectId: project?.id, sessionId: session?.id, available: optimizeAvailable,
      selected: teamMode === 'optimize', models, model: project?.model, locked: active || isBlocked() });
    if (!optimizeAvailable && panelTab === 'optimize' && !panel.hidden) openPanel('team');
    const view = { optimizeAvailable, ...nativeEngine, ...snapshot, ...state, projectId: project?.id || null,
      bots, teamMode, teamOptions, teamResults, teamLocked, study:binding?.studyView, activeModel: modelScope?.model,
      modelTools: teamMode !== 'team' && modelScope?.modelTools && (!target || target.enabled) };
    const signature = JSON.stringify([view.capabilities, optimizeAvailable, view.projectId, view.activeModel, view.modelTools,
      view.run?.id, view.run?.status, view.tasks, bots, teamMode, teamOptions, teamResults, teamLocked, view.study?.study?.status]);
    if (signature !== teamSignature) { teamSignature = signature; team.update(view); }
    if (binding?.directBot && !binding.directRestored && botProfile(binding.directBot)) {
      binding.directRestored = true;
      team.selectBot(binding.directBot);
    }
    attachButton.hidden = capabilities().attachmentImport !== true || !!binding?.archive;
    attachButton.disabled = changing || active;
    const attachment = attachments.get(binding?.sessionId);
    attachedFile.hidden = !attachment;
    renderSignalDraft(active || Boolean(binding?.archive));
    if (attachment && attachedFile.textContent !== attachment.name) {
      attachedFile.textContent = attachment.name;
      attachedFile.title = 'Attached file · ' + attachment.name;
    }
    attachButton.textContent = attachment ? 'Replace ' + attachment.name : 'Attach file';
    removeAttachment.hidden = !attachment || attachButton.hidden;
    runLimits.hidden = !scopedRouting() || !binding || !!binding.archive;
    q('#ac-composer-slot').hidden = !!binding?.archive || teamMode === 'optimize';
    if (teamMode === 'optimize') emptyMessage.hidden = true;
    const streams = [transcript];
    for (const chat of workspaceChats) {
      chat.update();
      if (chat.activeSession()) streams.push(chat.stream);
    }
    if (binding?.archive) for (const stream of streams) stream.archive(binding.archive.entries);
    else {
      const steps = researchSteps(state);
      const artifacts = state.artifacts.map(item => {
        const step = steps.get(researchKey(item.receipt));
        return {...item,actionLabel:step?.runId === item.runId ? step.label : null};
      });
      const conversation = { ...state,bots,artifacts, messages: state.messages.map(message => ({ ...message, speakerBotName: botProfile(message.speakerBotId)?.name })) };
      for (const stream of streams) stream.native(conversation);
    }
    renderWorkbench(state);
    icons();
    if (active && !pollTimer && binding && !binding.loading) {
      pollTimer = setTimeout(() => {
        pollTimer = 0;
        if (binding && runActive(latest())) void replay(binding);
      }, 1200);
    }
  }

  function applySnapshot(value) {
    if (value?.engineKind !== 'native' || !Array.isArray(value.projects) || !Array.isArray(value.sessions)) throw new Error('The desktop engine returned an invalid workspace.');
    const nextProject = value.projects.find(item => id(item?.id) && id(item.name) && item.id === value.selectedProjectId) || null;
    const nextSession = value.sessions.find(item => id(item?.id) && id(item.name) && item.id === value.selectedSessionId && nextProject && item.projectId === nextProject.id) || null;
    if (value.selectedProjectId != null && !nextProject || value.selectedSessionId != null && !nextSession) throw new Error('The desktop engine returned an invalid workspace selection.');
    const previous = binding;
    const changedProject = nextProject?.id !== project?.id;
    if (changedProject) { bots = []; botsError = ''; botRequest++; }
    if (nextProject?.id !== project?.id || nextSession?.id !== previous?.sessionId) {
      if (literaturePanel) {
        disposeLiterature();
        editorDialog?.close?.();
        dialog.hidden = true;
        syncOverlay();
      }
      if (previous) drafts.set(previous.sessionId, composer.captureDraft());
      clearTimeout(pollTimer);
      pollTimer = 0;
      binding = nextSession ? {
        projectId: nextProject.id, sessionId: nextSession.id, directBot:nextSession.botId, projector: projector(nextProject.id, nextSession.id),
        pending: new Map(), loading: true, error: '', operationError: ''
      } : null;
      transcript.clear();
      team.clearBotSelection();
      team.setMode('single');
      teamMode = 'single';
      teamMembers = [];
      if (!creatingFirstChat || previous) composer.restoreDraft(nextSession ? drafts.get(nextSession.id) : undefined);
    }
    snapshot = {
      ...value,
      projects: value.projects.filter(item => id(item?.id) && id(item.name)),
      sessions: value.sessions.filter(item => id(item?.id) && id(item.name) && nextProject && item.projectId === nextProject.id)
    };
    const firstToolModel = !project?.modelTools && !!nextProject?.modelTools;
    project = nextProject;
    if (snapshot.capabilities?.appearancePreferences) settings.connectDeviceStore({
      read: () => invoke('load_appearance_preferences'),
      write: preferences => invoke('save_appearance_preferences', { preferences })
    });
    refreshWorkspace(snapshot);
    initializeRoster();
    if (firstToolModel && scopedRouting() && binding?.rosterInitialized && !binding.scopeChosen && teamMembers.length) teamMode='team';
    if (changedProject) {
      browser.clear();
      if (panelTab === 'browser' && !panel.hidden) {
        const options = browserCapabilities();
        if (project && options.navigation) browser.show(project.id, null, options);
        else openPanel(browserReturnTab);
      }
    }
    if (changedProject && project && capabilities().bot_registry) void loadBots(project.id);
    if (binding?.loading && binding !== previous) {
      void replay(binding);
      if (!binding.directBot && capabilities().autonomousStudy) void readStudy(binding);
    }
    scheduleRender();
  }

  function reconcilePending(scope) {
    const { run, tasks } = scope.projector.getState();
    if (scope.pendingRunId && tasks.some(task => task.runId === scope.pendingRunId)) scope.pendingRunId = null;
    if (run?.id !== scope.stopAccepted || run?.status !== 'running') scope.stopAccepted = null;
  }

  function drain(scope) {
    const current = scope.projector;
    for (const seq of scope.pending.keys()) if (seq <= current.getCursor()) scope.pending.delete(seq);
    while (scope.pending.has(current.getCursor() + 1)) {
      const seq = current.getCursor() + 1;
      const candidate = scope.pending.get(seq);
      if (!current.apply(candidate).applied && current.getCursor() < seq) return false;
      scope.pending.delete(seq);
    }
    return scope.pending.size === 0;
  }

  function onLive({ payload } = {}) {
    const scope = binding;
    const event = payload?.event;
    if (!scope || scope.archive || payload?.projectId !== scope.projectId || event?.session_id !== scope.sessionId
      || !Number.isSafeInteger(event.seq) || event.seq <= scope.projector.getCursor()) return;
    scope.pending.set(event.seq, event);
    if (!scope.replaying && !drain(scope)) void replay(scope);
    reconcilePending(scope);
    if (event.kind === 'skill.loaded') extensions.refresh();
    scheduleRender();
  }

  function readArchivePage(scope, page, cursor, highWater) {
    const digest = value => typeof value === 'string' && /^[a-f0-9]{64}$/.test(value);
    const sameArchive = !scope.archive || scope.archive.sourceSha256 === page?.sourceSha256
      && scope.archive.leafSha256 === page?.branch?.leafSha256;
    const count = Math.min(128, highWater - cursor);
    if (page?.readOnly !== true || page.highWater !== highWater || page.branch?.sessionId !== scope.sessionId
      || page.branch.messages !== highWater || !digest(page.sourceSha256) || !digest(page.branch.leafSha256)
      || !sameArchive || !Array.isArray(page.entries) || page.entries.length !== count
      || page.entries.some((entry, i) => entry?.seq !== cursor + i + 1 || !digest(entry.sourceEntrySha256)
        || !['user', 'assistant'].includes(entry.role) || typeof entry.text !== 'string'
        || entry.timestamp !== null && typeof entry.timestamp !== 'string'
        || entry.stopReason !== null && !['pending', 'stop', 'length', 'toolUse', 'error', 'aborted', 'deferred'].includes(entry.stopReason))) {
      throw new Error('The desktop engine returned an invalid Pi archive page.');
    }
    if (!scope.archive) scope.archive = { sourceSha256: page.sourceSha256, leafSha256: page.branch.leafSha256, entries: [] };
    scope.archive.entries.push(...page.entries);
  }

  function replay(scope) {
    if (binding !== scope || !capabilities().replay) {
      if (binding === scope) { scope.loading = false; scope.error = 'Conversation history is unavailable.'; scheduleRender(); }
      return;
    }
    if (scope.replaying) return scope.replaying;
    const current = scope.projector;
    const admittedRunId = scope.pendingRunId;
    scope.replaying = (async () => {
      try {
        for (;;) {
          const cursor = () => scope.archive?.entries.length ?? current.getCursor();
          const start = cursor();
          let through;
          do {
            const after = cursor();
            const response = await invoke('replay', { projectId: scope.projectId, sessionId: scope.sessionId, after, ...(through === undefined ? {} : { through }) });
            if (binding !== scope) return;
            if (!Number.isSafeInteger(response?.highWater) || response.highWater < after ||
              (through !== undefined && through !== response.highWater) || !Array.isArray(response.events)) throw new Error('The desktop engine returned an invalid history cursor.');
            through = response.highWater;
            if (response.archive !== undefined) {
              if (response.events.length || current.getCursor() !== 0) throw new Error('Pi archive history mixed with native events.');
              readArchivePage(scope, response.archive, after, through);
              continue;
            }
            if (scope.archive) throw new Error('The Pi archive page is missing.');
            for (const event of response.events) {
              const expected = current.getCursor() + 1;
              if (event?.seq !== expected || event.seq > through) throw new Error('Conversation history has a sequence gap.');
              current.apply(event);
              if (current.getCursor() !== expected) throw new Error('Conversation history contains an unrecognized event.');
            }
            if (current.getCursor() < through && current.getCursor() === after) throw new Error('Conversation history is incomplete.');
          } while (cursor() < through);
          if (scope.archive || drain(scope)) break;
          if (cursor() === start) throw new Error('Waiting for missing conversation history.');
        }
        scope.error = '';
        reconcilePending(scope);
        if (admittedRunId && scope.pendingRunId === admittedRunId) {
          scope.pendingRunId = null;
          scope.operationError = 'The admitted run could not be restored from conversation history.';
        }
      } catch (error) {
        if (binding === scope) scope.error = failure(error);
      } finally {
        scope.replaying = null;
        if (binding === scope) {
          scope.loading = false;
          reconcilePending(scope);
          scheduleRender();
        }
      }
    })();
    return scope.replaying;
  }

  async function loadModels({ reset = false } = {}) {
    if ((listing && !reset) || !capabilities().modelSelection) return;
    const request = ++modelRequest;
    if (reset) models = [];
    listing = true;
    modelsError = '';
    scheduleRender();
    try {
      const values = await invoke('list_models');
      if (request !== modelRequest) return;
      if (!Array.isArray(values) || !values.every(id)) throw new Error('The desktop engine returned an invalid model list.');
      models = [...new Set(values)];
      if (!project && !models.includes(pendingModel)) pendingModel = snapshot?.providerId === 'ollama' && models.length === 1 ? models[0] : '';
    } catch (error) {
      if (request !== modelRequest) return;
      models = [];
      modelsError = failure(error);
    } finally {
      if (request === modelRequest) {
        listing = false;
        scheduleRender();
      }
    }
  }

  function initializeRoster() {
    if (!binding || !scopedRouting() || !bots.length || binding.rosterInitialized) return;
    binding.rosterInitialized = true;
    teamMembers = defaultBotIds.map(botProfile).filter(bot => bot?.enabled).map(bot => ({botId:bot.id,revision:bot.revision}));
    if (!binding.scopeChosen) teamMode = teamMembers.length && project?.modelTools ? 'team' : 'single';
  }

  async function loadBots(projectId) {
    const request = ++botRequest;
    try {
      const records = await invoke('bot_list', { projectId });
      if (!Array.isArray(records) || !records.every(bot => bot?.project === projectId && id(bot.id) && (bot.id !== 'chief' || (scopedRouting() && bot.role === 'overall'))
        && id(bot.name) && Number.isSafeInteger(bot.revision) && bot.revision > 0 && typeof bot.enabled === 'boolean'
        && ['overall', 'mission', 'worker', 'reviewer'].includes(bot.role))) throw new Error('The desktop engine returned an invalid bot list.');
      if (request !== botRequest) return;
      bots = records;
      botsError = '';
      if (focusedBotId && !botProfile(focusedBotId)) team.clearBotSelection();
      initializeRoster();
    } catch (error) {
      if (request === botRequest) botsError = failure(error);
    } finally {
      if (request === botRequest) scheduleRender();
    }
  }

  async function saveBot(draft, profile) {
    if (!project || isBlocked()) return false;
    changing = true;
    try {
      const projectId = project.id;
      const idArgs = profile ? { botId: profile.id, revision: profile.revision } : {};
      await invoke(profile ? 'bot_configure' : 'bot_create', { projectId, ...idArgs, draft });
      await loadBots(projectId);
      return true;
    } catch (error) {
      workspaceError = failure(error);
      if (error?.code === 'bot_revision_changed') void loadBots(project.id);
      return false;
    } finally {
      changing = false;
      scheduleRender();
    }
  }

  async function bootstrap() {
    if (connecting) return;
    void migration.detect();
    connecting = true;
    workspaceError = '';
    scheduleRender();
    try {
      if (!tauri?.core?.invoke || !tauri?.event?.listen) throw new Error('The desktop engine bridge is unavailable.');
      if (!listening) {
        await tauri.event.listen('athena-native-event', onLive, { target: { kind: 'WebviewWindow', label: 'native' } });
        listening = true;
      }
      const boot = await invoke('bootstrap');
      if (boot?.capabilities?.autonomousStudy && !studyListener) {
        studyListener = await tauri.event.listen('athena-native-study', ({payload}) => {
          if (binding?.projectId === payload?.projectId && binding?.sessionId === payload?.sessionId) void readStudy(binding);
        }, { target: { kind: 'WebviewWindow', label: 'native' } });
      }
      applySnapshot(boot);
      refreshAllProjectSessions();
      void loadModels();
    } catch (error) {
      workspaceError = failure(error);
    } finally {
      connecting = false;
      scheduleRender();
    }
  }

  async function changeSelection(command, args) {
    if (isBlocked()) return false;
    changing = true;
    changingWorkspace = true;
    syncWorkspaceInput();
    workspaceError = '';
    scheduleRender();
    try {
      await flushWorkspace();
      applySnapshot(await invoke(command, args));
      return true;
    } catch (error) {
      workspaceError = failure(error);
      return false;
    } finally {
      changingWorkspace = false;
      syncWorkspaceInput();
      changing = false;
      scheduleRender();
    }
  }

  async function mutateMigration(command, args) {
    if (!snapshot || isBlocked() || runActive(latest())) throw new Error('Wait for the current workspace operation to finish.');
    changing = true;
    changingWorkspace = true;
    syncWorkspaceInput();
    workspaceError = '';
    scheduleRender();
    try {
      await flushWorkspace();
      const receipt = await invoke(command, args);
      if (receipt?.selection) {
        try { applySnapshot({ ...snapshot, ...receipt.selection }); }
        catch (_) { workspaceError = 'The migration receipt was saved. Reopen Athena to refresh the workspace selection.'; }
      }
      return receipt;
    } finally {
      changingWorkspace = false;
      syncWorkspaceInput();
      changing = false;
      scheduleRender();
    }
  }

  async function mutateProviderSettings(command, args) {
    if (isBlocked() || runActive(latest())) throw new Error('Wait for the current workspace operation to finish.');
    changing = true;
    workspaceError = '';
    scheduleRender();
    const activeId = snapshot?.activeProviderProfileId;
    const touchesActive = Boolean(activeId && (args.profileId === activeId || args.profile?.id === activeId));
    async function refreshProviderSelection() {
      try { applySnapshot(await invoke('bootstrap')); }
      catch (_) { workspaceError = 'The provider change was saved. The workspace could not refresh its selection.'; }
    }
    try {
      const result = await invoke(command, args);
      if (result?.engineKind === 'native') applySnapshot(result);
      else if (touchesActive) await refreshProviderSelection();
      if (command === 'activate_provider_profile' || (touchesActive && command !== 'select_provider_model')) {
        void loadModels({ reset: true });
      }
      return result;
    } catch (error) {
      if (touchesActive && error?.code === 'provider_credential_cleanup') {
        await refreshProviderSelection();
        void loadModels({ reset: true });
      }
      throw error;
    } finally {
      changing = false;
      scheduleRender();
    }
  }

  async function ensureChat(name = 'New conversation', create = false) {
    if (isBlocked() || creatingFirstChat) return false;
    if (binding && !create) return true;
    const model = pendingModel;
    creatingFirstChat = !binding;
    try {
      if (!project && !await changeSelection('create_project', {name:'Personal research'})) return false;
      if ((!binding || create) && !await changeSelection('create_session',{projectId:project.id,name})) return false;
      if (!project.model && model && models.includes(model) &&
          !await changeSelection('select_model',{projectId:project.id,model})) return false;
      if (binding?.loading) await replay(binding);
      return Boolean(binding && !binding.error);
    } finally { creatingFirstChat = false; }
  }

  let workspaceStudy = null, studyListener = null;
  const chatStudyHost = node('section', '', 'ac-live-study');
  const studyCard = node('section', '', 'ac-native-edition-actions ac-live-study-card');
  studyCard.hidden = true;
  q('#ac-pi-transcript').after(studyCard);

  function focusResearch() {
    showWorkArea(false);
    executionMode.value = 'research';
    if (!models.includes(project?.model || pendingModel) && !capabilities().autonomousStudy) openSettings('models');
    else composer.focus();
  }

  function updateStudyCard() {
    const view = binding?.studyView;
    const study = view?.study;
    const status = study && (study.active.length && view.live ? study.active.map(window.AthenaNativeStudy.stageLabel).join(', ') : window.AthenaNativeStudy.statusLabel(study.status));
    const next = JSON.stringify([binding?.sessionId, status, view?.live]);
    if (studyCard.dataset.signature === next) return;
    studyCard.dataset.signature = next;
    studyCard.hidden = !study;
    studyCard.replaceChildren();
    if (study) {
      const show = button('Research progress', 'ac-text-button cursor-interaction');
      show.onclick = () => openPanel('flow', show);
      const state = node('span', status, 'art-mini-meta');
      state.setAttribute('role', 'status');
      studyCard.append(show, state);
    }
  }

  function studyArgs(scope) {
    return {projectId:scope.projectId, sessionId:scope.sessionId};
  }

  async function readStudy(scope) {
    if (!scope || scope !== binding) return;
    const request = scope.studyRequest = (scope.studyRequest || 0) + 1;
    try {
      const view = await invoke('study_status', studyArgs(scope));
      if (scope !== binding || request !== scope.studyRequest) return;
      scope.studyView = view;
      scheduleRender();
      syncStudySurface();
    } catch (error) {
      if (scope === binding && request === scope.studyRequest) {
        scope.operationError = failure(error);
        scheduleRender();
      }
    }
  }

  async function openStudyEdition(edition, workspace = false) {
    const scope = binding;
    if (!scope || !window.AthenaNativeResults.validEdition(edition, scope.projectId)) return;
    try {
      if (edition.media_type === 'application/x-athena-bundle') {
        await invoke('publication_save', {projectId:scope.projectId, name:edition.name, version:edition.version, sha256:edition.sha256});
      } else if (workspace && workspaceBridge?.project?.projectId === scope.projectId) {
        return await workspaceBridge.project.onOpenSurfaceTab({
          projectId:scope.projectId, name:edition.name, version:edition.version, sha256:edition.sha256
        }, {receipt:edition});
      } else {
        openPanel('results');
        await results.openEdition(edition);
      }
    } catch (error) {
      if (scope === binding) { scope.operationError = failure(error); scheduleRender(); }
    }
  }

  function syncStudySurface() {
    const scope = binding, study = scope?.studyView?.study;
    if (!study || !scope.followStudy || root.dataset.desktopView !== 'workspace'
        || workspaceBridge?.project?.projectId !== scope.projectId) return;
    const result = study.tasks.at(-1);
    const matchingFile = {
      report:'-manuscript.md', verify:'-verification_report.json',
      design:'-research_notebook.ipynb', baseline:'-baseline.json', proposed:'-proposed.json',
    }[result?.stage];
    const edition = matchingFile && result.artifacts.find(file => file.name.endsWith(matchingFile))
      || study.tasks.find(task => task.stage === 'discovery')?.output?.records?.find(paper => paper.edition)?.edition;
    if (!edition || scope.studySurface?.sha256 === edition.sha256) return;
    scope.studySurface = {sha256:edition.sha256, title:matchingFile && edition.name.endsWith(matchingFile)
      ? window.AthenaNativeStudy.fileLabel(edition) : 'Literature evidence'};
    void openStudyEdition(edition, true);
    workspaceStudy?.render();
  }

  const studyOptions = {
    context: () => binding ? {session:binding.sessionId, view:binding.studyView} : null,
    failure,
    open: edition => openStudyEdition(edition),
    async action(action) {
      const scope = binding;
      if (!scope) return;
      const response = await invoke('study_' + action, studyArgs(scope));
      if (scope === binding) { scope.studyView = response; scheduleRender(); void readStudy(scope); }
    }
  };
  const chatStudy = window.AthenaNativeStudy.mount(chatStudyHost, studyOptions);

  async function startStudy(scope, value, workspaceTab, selection) {
    if ((!selection && attachments.has(scope.sessionId)) || chosenMention || scope.directBot || routeBot()) {
      scope.operationError = 'Start research as Chief. For a recording, choose and attach a signal selection from the workspace.';
      scheduleRender();
      return false;
    }
    const goal = value.trim().replace(/^\/research(?:\s+|$)/i, '');
    if (!goal) { scope.operationError = 'Enter a research goal.'; scheduleRender(); return false; }
    scope.admitting = true;
    scope.operationError = '';
    scheduleRender();
    try {
      const response = await invoke('study_start', {...studyArgs(scope), goal, ...(selection ? {selection} : {})});
      if (scope === binding) {
        scope.studyView = response;
        if (selection) signalDrafts.delete(scope.sessionId);
        if (!workspaceTab && composer.getValue() === value) composer.setValue('');
        if (!workspaceTab) openPanel('flow');
        void readStudy(scope);
      }
      return true;
    } catch (error) {
      if (scope === binding) {
        scope.operationError = failure(error);
        if (error?.code === 'study_exists') openPanel('flow');
      }
      return false;
    } finally {
      scope.admitting = false;
      if (scope === binding) { scheduleRender(); void replay(scope); }
    }
  }

  async function send(value, {workspaceTab = false} = {}) {
    if (!binding && (!value.trim() || !canSend(value) || !await ensureChat(Array.from(value.replace(/[\s\p{Cc}]+/gu,' ').trim()).slice(0,60).join('') || 'New conversation'))) return;
    const scope = binding;
    if (!scope || !canSend(value, workspaceTab) || isBlocked() || runActive(latest()) || !value.trim()) return;
    const signalDraft = workspaceTab ? null : signalDrafts.get(scope.sessionId);
    const studyRequest = wantsStudy(value);
    const signalAnalysis = signalDraft && signalRequest(scope, value);
    if (!studyRequest && !signalAnalysis && executionMode.value !== 'chat' && capabilities().emgAnalysis === true && isEmgRequest(value) && !isManuscriptFollowup(value)) {
      await openEmg(value,scope); return;
    }
    if (!studyRequest && !signalAnalysis && executionMode.value !== 'chat' && scopedRouting() && isManuscriptFollowup(value)) {
      await openManuscriptFollowup(scope,value);
      return;
    }
    let signalArgs, signalContext;
    if (signalDraft) {
      const {ref, selection, range, channels} = signalDraft;
      const editedRange = range.every(value => value !== '') ? range.map(Number) : null;
      const duration = ref.bytes / (4 * ref.signal.channels.length) / ref.signal.samplingHz;
      if (!rms.rangeValid(editedRange) || editedRange[1] > duration || !channels.length) {
        scope.operationError = 'Choose at least one channel and a selection inside the recording.';
        scheduleRender();
        return;
      }
      signalContext = {...selection, channels, range:editedRange};
    }
    if (studyRequest) return startStudy(scope, value, workspaceTab, signalContext);
    if (signalAnalysis) {
      const {ref, comparison, comparisonChannel} = signalDraft;
      const {range:editedRange, channels, artifactId, artifactVersion, sha256} = signalContext;
      const readRange = values => values.every(value => value !== '') ? values.map(Number) : null;
      const match = comparison.some(value => value !== '')
        ? {range:readRange(comparison), channel:comparisonChannel || undefined}
        : rms.comparisonFromPrompt(value, editedRange || [], ref.signal.channels, channels);
      if (match && comparisonChannel) match.channel = comparisonChannel;
      const duration = ref.bytes / (4 * ref.signal.channels.length) / ref.signal.samplingHz;
      if (!rms.rangeValid(match?.range) || match.range[1] > duration ||
          (match.channel && !ref.signal.channels.includes(match.channel))) {
        signalDraft.askComparison(/[\uAC00-\uD7A3]/.test(value) ? '비교할 구간의 시작과 끝을 초 단위로 입력해 주세요.' :
          'Enter the start and end of the comparison interval in seconds.');
        return;
      }
      if (scope.directBot || routeBot()) {
        scope.operationError = 'Select Chief in the main conversation for this signal analysis.';
        scheduleRender();
        return;
      }
      if (!ref.signal.unit) {
        scope.operationError = 'This edition has no recorded unit. Register the signal with its unit and choose the new edition.';
        scheduleRender();
        return;
      }
      signalArgs = {selection:{artifactId,artifactVersion,sha256,channels,range:editedRange},
        comparison:match,costLimit,maxTokens,timeoutSeconds};
    }
    scope.admitting = true;
    scope.operationError = '';
    workspaceError = '';
    const target = routeBot();
    const submittedMention = chosenMention;
    const members = teamMode === 'team' ? [...teamMembers] : null;
    scheduleRender();
    try {
      const prompt = value.trim() + (signalContext && !signalArgs ? '\n\n' + JSON.stringify(signalContext) : '');
      const args = { projectId: scope.projectId, sessionId: scope.sessionId, prompt };
      const reply = signalArgs ? await invoke('signal_rms_send', {...args,...signalArgs})
        : scopedRouting() ? await invoke('conversation_send',{...args,
        scope:{...executionScope(),attachment:attachments.get(scope.sessionId) || null}}) : members ? await invoke('team_send', { ...args, members })
        : target ? await invoke('bot_send', { ...args, botId: target.id, revision: target.revision })
          : await invoke('send', args);
      if (!id(reply?.runId)) throw new Error('The desktop engine did not confirm the submitted run.');
      if (signalContext) signalDrafts.delete(scope.sessionId);
      if (!signalArgs) attachments.delete(scope.sessionId);
      scope.pendingRunId = reply.runId;
      reconcilePending(scope);
      if (!workspaceTab && binding === scope && composer.getValue() === value && submittedMention === chosenMention) {
        composer.setValue('');
        composer.clearBotMention();
      }
      return true;
    } catch (error) {
      if (binding === scope) scope.operationError = failure(error);
      if ((target || members) && error?.code === 'bot_revision_changed') void loadBots(scope.projectId);
    } finally {
      scope.admitting = false;
      if (binding === scope) {
        scheduleRender();
        void replay(scope);
      }
    }
  }

  async function openManuscriptFollowup(scope, prompt) {
    if (!capabilities().paperWriting) {
      scope.operationError = 'This provider does not support the independent manuscript workflow.';
      scheduleRender();
      return;
    }
    await replay(scope);
    if (scope !== binding || scope.error) return;
    const artifacts = scope.projector.getState().artifacts || [];
    const candidates = new Map();
    for (const item of artifacts) {
      const receipt = item.receipt;
      if (window.AthenaNativeResults.validEdition(receipt, scope.projectId) &&
          (receipt.name === 'verification.json' || /^mission-[a-f0-9-]{36}-[0-9]+-checkpoint\.json$/.test(receipt.name))) {
        candidates.set(receipt.name + '@' + receipt.version, receipt);
      }
    }
    if (!candidates.size) {
      scope.operationError = 'This conversation has no recorded independent experiment verification. Register a hypothesis from a measured edition and approve a reproduction first.';
      scheduleRender();
      return;
    }
    const source = node('select', '', 'ac-select');
    source.append(new Option('Choose a verification or checkpoint', ''));
    for (const [key, receipt] of candidates) source.append(new Option(receipt.name + ' · edition ' + receipt.version,key));
    if (candidates.size === 1) source.selectedIndex = 1;
    const label = node('label','Recorded evidence from this conversation');
    label.append(source);
    openEditor('Draft from verified research', [label], 'Use evidence', async () => {
      const selected = candidates.get(source.value);
      if (!selected || binding !== scope) { workspaceError='Choose the evidence to use.'; return false; }
      try {
        return await openVerifiedManuscript(scope,prompt,selected);
      } catch(error) {
        workspaceError=failure(error);
        return false;
      }
    },false);
  }

  async function openVerifiedManuscript(scope,prompt,selected) {
    const { name,version,sha256 } = selected;
    const preview = await invoke('publication_read',{projectId:scope.projectId,name,version,sha256});
    if (binding !== scope || preview.receipt.sha256 !== sha256 || preview.receipt.version !== version || preview.receipt.name !== name) {
      throw Error('The selected evidence has changed.');
    }
    const card = window.AthenaNativeResearchActions.create({
      preview, projectId:scope.projectId, sessionId:scope.sessionId, getContext:()=>({...getContext(),userGoal:prompt}), isCurrent:()=>binding === scope,
      invoke(key, args) { return invoke(key, key === 'paper_write' ? {...args, userGoal:prompt} : args); },
      failure, validEdition:window.AthenaNativeResults.validEdition, onCommitted:refreshWorkflow,
      open(edition){ closeDialog(); openPanel('results'); results.openEdition(edition); },
    });
    if (!card) throw Error('This edition does not contain a reproduced result from an independent reviewer.');
    openEditor('Draft from verified research',[card],'Close',async()=>true);
    if (composer.getValue() === prompt) composer.setValue('');
    return true;
  }

  async function pickAttachment(scope) {
    if (!scope || scope !== binding || scope.archive || isBlocked() || capabilities().attachmentImport !== true) return null;
    try {
      const receipt = await invoke('attachment_import',{projectId:scope.projectId,sessionId:scope.sessionId});
      if (!receipt || binding !== scope) return null;
      if (receipt.project !== scope.projectId || !id(receipt.name) || !Number.isSafeInteger(receipt.version) || !/^[a-f0-9]{64}$/.test(receipt.sha256)) throw Error('The file receipt is invalid.');
      const pin={name:receipt.name,version:receipt.version,sha256:receipt.sha256};
      attachments.set(scope.sessionId,pin);scheduleRender();return pin;
    } catch(e) {scope.operationError=failure(e);scheduleRender();return null;}
  }

  async function openEmg(value,scope) {
    const pin=attachments.get(scope.sessionId) || await pickAttachment(scope);
    if (!pin || binding!==scope) return;
    if (!pin.name.toLowerCase().endsWith('.csv')) {scope.operationError='Attach a CSV to analyze EMG.';scheduleRender();return;}
    const provenance=node('select','','ac-select');
    provenance.append(new Option('Choose provenance',''),new Option('Synthetic dataset','synthetic'),new Option('Measured dataset','measured'));
    const label=node('label','Dataset provenance');label.append(provenance);
    const query=node('input','','ac-select');query.maxLength=180;
    if(/literature|papers?|publications?|연구\s*문헌|논문|선행\s*연구/i.test(value)) query.value='surface electromyography RMS amplitude experimental conditions';
    const queryLabel=node('label','Optional public Crossref query');queryLabel.append(query);
    openEditor('Analyze EMG data',[node('p',pin.name+' · edition '+pin.version),label,queryLabel,
      node('p','The input stays in this workspace. If you provide a public search phrase, Athena sends that phrase to Crossref alongside the local analysis.')],'Analyze',async()=>{
      if (binding!==scope || !provenance.value) {workspaceError='Choose the provenance of the selected CSV.';return false;}
      changing=true;
      try {
        const outcome=await invoke('emg_analyze',{projectId:scope.projectId,sessionId:scope.sessionId,userGoal:value,source:pin,
          synthetic:provenance.value==='synthetic',literatureQuery:query.value.trim()||null,
          ...(scopedRouting() ? {scope:executionScope()} : {})});
        if (binding!==scope) return true;
        if (composer.getValue()===value) composer.setValue('');
        attachments.delete(scope.sessionId);await replay(scope);
        if (!outcome?.metrics) throw Error('The analysis did not return a measured edition.');
        return true;
      } catch(e) {workspaceError=failure(e);return false;} finally {changing=false;scheduleRender();}
    },true,true);
  }

  async function stop() {
    const scope = binding;
    const run = latest().run;
    if (run?.status !== 'running' || scope.cancelling || scope.stopAccepted) return;
    scope.cancelling = true;
    scope.operationError = '';
    scheduleRender();
    try {
      if (await invoke('cancel', { projectId: scope.projectId, sessionId: scope.sessionId, runId: run.id }) === true) {
        scope.stopAccepted = run.id;
        reconcilePending(scope);
      } else {
        scope.retryStop = true;
        await replay(scope);
        if (scope.projector.getState().run?.status === 'running') scope.operationError = 'The desktop engine has no active worker for this run.';
      }
    } catch (error) {
      scope.retryStop = true;
      scope.operationError = failure(error);
    } finally {
      scope.cancelling = false;
      if (binding === scope) scheduleRender();
    }
  }

  modelSelect.addEventListener('change', () => {
    if (!project && models.includes(modelSelect.value)) { pendingModel = modelSelect.value; scheduleRender(); return; }
    if (project && models.includes(modelSelect.value) && !runActive(latest()))
      void changeSelection('select_model', { projectId: project.id, model: modelSelect.value });
  });
  refreshModels.addEventListener('click', loadModels);
  retry.addEventListener('click', () => {
    if (!snapshot) void bootstrap();
    else if (binding?.error) void replay(binding);
    else if (modelsError) void loadModels();
    else if (botsError && project) void loadBots(project.id);
  });

  root.addEventListener('click', async event => {
    const control = event.target.closest('button');
    if (!control || control.disabled) return;
    const action = control.dataset.action;
    if (action === 'settings') {openSettings();return;}
    if (action === 'command-palette' && dialog.hidden) {palette?.open(control);return;}
    if (control.dataset.selectProject) {
      const pid = control.dataset.selectProject;
      if (pid === project?.id) {
        if (collapsedProjects.has(pid)) collapsedProjects.delete(pid);
        else collapsedProjects.add(pid);
        navSignature = '';
        renderNavigation();
      } else {
        collapsedProjects.delete(pid);
        if (await changeSelection('select_project', { projectId: pid }) && root.clientWidth <= 600) toggleSidebar(false);
        refreshAllProjectSessions();
      }
    } else if (control.dataset.selectSession) {
      const pid = control.dataset.projectId || project?.id;
      const sid = control.dataset.selectSession;
      if (pid && (pid !== project?.id || sid !== binding?.sessionId)) {
        if (await changeSelection('select_session', { projectId: pid, sessionId: sid }) && root.clientWidth <= 600) toggleSidebar(false);
        refreshAllProjectSessions();
      }
    } else if (action === 'toggle-left') {
      if (!leftOpen && root.clientWidth <= 600 && !panel.hidden) closePanel();
      toggleSidebar();
      q(leftOpen ? '#ac-sidebar-collapse' : '#ac-left-toggle').focus();
    } else if (action === 'toggle-panel') {
      if (panel.hidden) openPanel(panelTab, control); else closePanel();
    } else if (action === 'new-research') {
      const previous = binding;
      if (await ensureChat('New conversation',true) || binding && previous !== binding) { showWorkArea(false); composer.focus(); }
    } else if (action === 'new-project') {
      showDialog('project');
    } else if (action === 'reminders') {
      openReminders();
    } else if (action === 'paper-discovery') {
      openPaperDiscovery();
    } else if (action === 'browser') {
      openBrowser(control);
    } else if (action === 'close-dialog') {
      closeDialog();
    } else if (control === scrim) {
      if (root.dataset.leftDrawer === 'true') { toggleSidebar(false); leftToggle.focus(); }
      else if (!panel.hidden) closePanel();
    } else if (control.dataset.nativeTool) {
      if (root.dataset.panelLayout === 'overlay') closePanel();
      transcript.revealTool(control.dataset.nativeTool);
    }
  });

  root.addEventListener('keydown', event => {
    if ((event.ctrlKey || event.metaKey) && event.key===',') {event.preventDefault();openSettings();return;}
    if ((event.ctrlKey || event.metaKey) && event.key.toLowerCase()==='k' && dialog.hidden && palette) {event.preventDefault();palette.open(document.activeElement);return;}
    if (event.key === 'Escape' && !event.defaultPrevented) {
      if (!dialog.hidden) closeDialog();
      else if (root.dataset.leftDrawer === 'true') { toggleSidebar(false); leftToggle.focus(); }
      else if (!panel.hidden) closePanel();
    }
    if (event.key === 'Tab' && !dialog.hidden) {
      const controls = [...dialog.querySelectorAll('button:not([disabled]),input,select,textarea')].filter(item => item.getClientRects().length);
      const end = event.shiftKey ? controls.at(0) : controls.at(-1);
      if (document.activeElement === end) { event.preventDefault(); controls.at(event.shiftKey ? -1 : 0)?.focus(); }
    }
  });
  window.addEventListener('resize', syncOverlay);
  window.addEventListener('focus', () => { if (binding) void replay(binding); });
  root.dataset.chatPanel = 'none';
  showWorkArea(false);
  toggleSidebar(leftOpen,false);
  icons();
  render();
  window.AthenaApp = Object.freeze({
    openSurfaceTab: (entry, opts) => { openPanel('results'); return surfaceWorkspace?.openTab(entry, opts); },
    getSurfaceStore: () => surfaceStore,
    getState: () => ({
      ...latest(),
      projectId: project?.id || null,
      sessionId: binding?.sessionId || null,
      capabilities: capabilities(),
      surfaceWorkspace: { open: Boolean(surfaceWorkspace?.isOpen()), tabs: surfaceWorkspace?.getTabs() || [] }
    })
  });
  void bootstrap();
})();
