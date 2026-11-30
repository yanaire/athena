/* Actions offered by the selected host on an exact project publication. */
(() => {
  'use strict';
  const pin = ({name,version,sha256}) => ({name,version,sha256});
  const samePin = (a,b) => a?.name === b?.name && a?.version === b?.version && a?.sha256 === b?.sha256;
  const title = item => item.name + ' · v' + item.version;
  const make = (tag, text) => {
    const node = document.createElement(tag);
    if (text != null) node.textContent = text;
    return node;
  };
  function create({preview, projectId, sessionId, getContext, isCurrent, invoke, open, failure, validEdition, onCommitted}) {
    if (!sessionId || !isCurrent()) return null;
    const {receipt, text, truncated} = preview;
    const context = getContext(), caps = context.capabilities || {};
    const valid = edition => validEdition(edition, projectId);
    if (!valid(receipt)) return null;
    let data = null;
    if (!truncated && receipt.media_type === 'application/json') {
      try { data = JSON.parse(text); } catch (_) { return null; }
    }
    const card = make('section');
    card.className = 'ac-research-actions';
    const notice = make('p'), output = make('div');
    notice.setAttribute('role','status');
    let pending = false;
    const command = async (key, args) => {
      if (!isCurrent()) throw new Error('The selected project, conversation or edition changed.');
      try {
        const {executionScope,timeoutSeconds,maxTokens} = getContext();
        const payload = {projectId, sessionId, ...args};
        if (executionScope) payload.scope = executionScope();
        if (key === 'numeric_mission' || key === 'paper_write') {
          if (timeoutSeconds != null) payload.timeoutSeconds = timeoutSeconds;
          if (maxTokens != null) payload.maxTokens = maxTokens;
        }
        return await invoke(key, payload);
      } finally {
        if (key !== 'numeric_mission' || args.action?.kind !== 'status') {
          if (isCurrent()) Promise.resolve(onCommitted?.()).catch(() => {});
        }
      }
    };
    function button(label, handler, target = card) {
      const node = make('button', label);
      node.className = 'ac-text-button cursor-interaction';
      node.type = 'button';
      node.addEventListener('click', async () => {
        if (pending || !isCurrent()) return;
        pending = true;
        node.disabled = true;
        notice.textContent = 'Working…';
        try {
          await handler();
          if (isCurrent() && notice.textContent === 'Working…') notice.textContent = '';
        } catch (e) {
          if (isCurrent()) notice.textContent = failure(e);
        } finally { pending = false; node.disabled = false; }
      });
      target.append(node);
      return node;
    }
    function results(items, target = output) {
      if (!Array.isArray(items) || !items.length || !items.every(valid)) throw new Error('The host returned an invalid publication receipt.');
      if (!isCurrent()) return;
      target.replaceChildren();
      for (const item of items) button('Open ' + title(item), () => open(item), target);
    }
    function field(caption, input, parent = card) {
      const label = make('label');
      input.setAttribute('aria-label',caption);
      label.append(make('span',caption), input);
      parent.append(label);
      return input;
    }
    function input(caption, type = 'text') {
      const node = make('input');
      node.type = type;
      return field(caption,node);
    }
    function select(label, options, placeholder) {
      const node = make('select');
      for (const [value,name] of [...(placeholder ? [['',placeholder]] : []), ...options]) {
        const option = make('option',name); option.value = value; node.append(option);
      }
      return field(label,node);
    }
    function people(label, roles, preferred, {optional = false, exclude = () => null} = {}) {
      const node = select(label,[],'Select bot');
      let edited = false;
      function refresh() {
        const ctx = getContext(), prior = node.value;
        const model = ctx.researchModel || ctx.model;
        const bots = (ctx.workflowBots || ctx.bots || []).filter(b => b.project === projectId && b.enabled === true &&
          roles.includes(b.role) && b.id !== exclude() && (!b.model || !model || b.model === model));
        const signature = JSON.stringify(bots.map(b => [b.id,b.name,b.revision]));
        if (signature === node.dataset.bots) return;
        node.dataset.bots = signature;
        node.replaceChildren();
        const empty = make('option',optional ? 'No additional figure' : bots.length ? 'Select bot' : 'No eligible bot in this scope');
        empty.value = ''; node.append(empty);
        for (const bot of bots) {
          const option = make('option',bot.name + ' · ' + bot.role); option.value = bot.id; node.append(option);
        }
        if (prior || edited || optional) {
          node.value = bots.some(b => b.id === prior) ? prior : '';
        } else {
          node.value = bots.find(b => b.id === preferred)?.id || (bots.length === 1 ? bots[0].id : '');
        }
      }
      node.addEventListener('change',() => { edited = true; });
      node.addEventListener('focus',refresh);
      node.refreshActors = refresh;
      refresh();
      return node;
    }
    function required(node) {
      node.refreshActors?.();
      const value = node.value.trim();
      if (!value) throw new Error(node.refreshActors ? 'Choose an eligible bot in your collaboration scope for each required role.' :
        'Complete each required field before continuing.');
      return value;
    }
    function number(node, label, min, max) {
      const value = Number(required(node));
      if (!Number.isFinite(value) || value < min || value > max) throw new Error('Enter a valid ' + label + '.');
      return value;
    }
    function picker(label, accepts, limit, selected = []) {
      const list = make('fieldset'), controls = make('div');
      list.append(make('legend',label));
      card.append(list, controls);
      let after = null;
      const choices = [];
      function add(item, checked) {
        if (!valid(item) || !accepts(item) || choices.some(entry => samePin(entry.item,item))) return;
        const checkbox = make('input');
        checkbox.type = 'checkbox';
        checkbox.checked = checked;
        field(title(item),checkbox,list);
        choices.push({item,checkbox});
      }
      selected.forEach(item=>add(item,true));
      const load = button('Load project editions', async () => {
        const page = await invoke('publication_list',{projectId, after});
        if (!isCurrent()) return;
        if (!Array.isArray(page?.editions) || page.editions.length > 32 || !page.editions.every(valid))
          throw new Error('Invalid publication page.');
        for (const item of page.editions) add(item,false);
        after = page.nextAfter || null;
        load.hidden = !after;
        if (after) load.textContent = 'Load more project editions';
        if (!choices.length && !after) notice.textContent = 'No matching project editions.';
      },controls);
      return () => {
        const selected = choices.filter(c => c.checkbox.checked).map(c => pin(c.item));
        if (selected.length > limit) throw new Error('Select at most ' + limit + ' additional editions.');
        return selected;
      };
    }
    const check = receipt.name === 'verification.json' && receipt.run && receipt.session &&
      data?.reviewer?.run === receipt.run && data.reviewer.session === receipt.session ? data :
      /^mission-[a-f0-9-]{36}-[0-9]+-checkpoint\.json$/.test(receipt.name) && valid(data?.approval) ? data.assessed : null;
    const mission = action => command('numeric_mission',{action});
    const phaseName = {proposal_due:'Proposal due',approval_required:'Approval required',approved:'Approved',next_available:'Next proposal available',
      goal_met:'Goal met',iteration_limit:'Iteration limit reached',expired:'Time limit reached',stopped:'Stopped'};
    function missionState(status, expected) {
      if (!isCurrent()) return;
      const manifest = status?.manifest, id = manifest?.data?.id;
      if (!id || (expected && expected !== id) || !valid(manifest.receipt) || manifest.receipt.name !== 'mission-' + id + '-manifest.json' ||
        !Object.hasOwn(phaseName,status.phase) || !Array.isArray(status.iterations)) throw new Error('Invalid mission status.');
      output.replaceChildren(make('h3',manifest.data.title),make('p',phaseName[status.phase]));
      const last = status.iterations.at(-1), proposal = last?.proposal;
      if (proposal?.data?.note?.text && valid(proposal.receipt)) output.append(make('p',proposal.data.note.text));
      const run = async (kind, args = {}) => {
        if ((kind === 'run' || kind === 'next') && Array.isArray(getContext().workflowBots)) {
          const requiredActors = [kind === 'run' ? manifest.data.overall : manifest.data.planner];
          if (kind === 'run') {
            const planPin = proposal?.data?.input;
            if (!valid(planPin)) throw new Error('The approved experiment plan is unavailable.');
            const saved = await invoke('publication_read',{projectId,...pin(planPin)});
            if (!isCurrent() || !samePin(saved?.receipt,planPin) || saved.truncated) throw new Error('The approved experiment plan changed.');
            const plan = JSON.parse(saved.text);
            requiredActors.push({id:plan.input.worker,revision:plan.worker_revision},{id:plan.input.reviewer,revision:plan.reviewer_revision});
          }
          const allowed = getContext().workflowBots;
          if (requiredActors.some(actor=>!actor || !allowed.some(bot=>bot.enabled === true && bot.id === actor.id && bot.revision === actor.revision))) {
            throw new Error('Include the registered experiment bots in your collaboration scope before continuing.');
          }
        }
        missionState(await mission({kind,mission:id,...args}),id);
      };
      if (status.phase === 'approval_required' && valid(proposal?.receipt)) {
        output.append(make('code',proposal.receipt.sha256));
        const note = field('Reason for approval',make('input'),output);
        button('Approve this proposal',() => run('approve',{proposal_sha256:proposal.receipt.sha256,note:required(note)}),output);
      }
      if (status.phase === 'approved') button('Run approved experiment',() => run('run'),output);
      if (['proposal_due','next_available'].includes(status.phase)) button('Request next proposal',() => run('next'),output);
      if (['approval_required','approved','next_available','proposal_due'].includes(status.phase)) {
        const note = field('Reason for stopping',make('input'),output);
        button('Stop mission',() => run('stop',{note:required(note)}),output);
      }
      if (valid(last?.checkpoint?.receipt)) {
        const checkpoint = last.checkpoint.receipt;
        button('Open recorded checkpoint',() => open(checkpoint),output);
        const continuation = () => {
          if (!isCurrent() || !output.contains(refresh)) return;
          const step = getContext().researchStep?.(checkpoint);
          if (step?.kind === 'continue_manuscript') button('Continue to manuscript',()=>getContext().openResearchStep?.(checkpoint),output);
        };
        const refresh = output.lastElementChild;
        if (getContext().researchStep) Promise.resolve(getContext().refreshWorkflow?.()).then(continuation).catch(() => {});
      }
      button('Refresh mission',() => run('status'),output);
    }
    if (caps.emgAnalysis && receipt.media_type === 'text/csv' &&
        typeof text === 'string' && text.split(/\r?\n/,1)[0].trim() === 'condition,time_s,amplitude_mv') {
      card.append(make('h3','EMG analysis'));
      const origin = select('Sample provenance',[['measured','Measured'],['synthetic','Synthetic']],'Choose provenance');
      const query = input('Optional public literature query sent to Crossref');
      button('Analyze selected CSV',async () => {
        const result = await command('emg_analyze',{source:pin(receipt),synthetic:required(origin) === 'synthetic',literatureQuery:query.value.trim() || null});
        if (!samePin(result?.input,receipt)) throw new Error('EMG analysis used a different input edition.');
        const editions = [result.metrics,result.figure,result.windows,result.verification,result.summary];
        if (result.literature?.receipt) editions.push(result.literature.receipt);
        results(editions);
        if (isCurrent() && result.literature?.error) notice.textContent = 'Measurements published. Literature search failed.';
      });
    } else if (caps.numericMission && receipt.name === 'emg-metrics.json' && data?.schema_version === 1 &&
        data.window_samples === 32 && valid(data.input) && data.conditions && typeof data.synthetic === 'boolean') {
      const options = Object.entries(data.conditions).filter(([,v]) => Number.isFinite(v?.rms_mv) && Array.isArray(v.window_rms_mv) && v.window_rms_mv.length);
      if (!options.length) return null;
      card.append(make('h3','Experiments'),make('p',data.synthetic ? 'Synthetic samples' : 'Measured samples'));
      const table = make('table'), header = make('tr');
      for (const label of ['Condition','RMS (mV)','Samples','32-sample windows']) header.append(make('th',label));
      table.append(header);
      for (const [name,value] of options) {
        const row = make('tr');
        for (const cell of [name,value.rms_mv.toPrecision(5),value.samples,value.window_rms_mv.length]) row.append(make('td',cell));
        table.append(row);
      }
      card.append(table);
      const condition = select('Condition',options.map(([name]) => [name,name]));
      const goal = input('Research goal'), expected = input('Expected mean window RMS (mV)','number'), tolerance = input('Tolerance (mV)','number');
      for (const n of [expected,tolerance]) { n.step = 'any'; n.min = '0'; }
      const worker = people('Worker',['worker'],'data-analyst'), reviewer = people('Independent reviewer',['reviewer'],'research-verifier');
      button('Register hypothesis',async () => results([await mission({kind:'plan_emg',source:pin(receipt),condition:required(condition),goal:required(goal),
        expected_mean_rms_mv:number(expected,'expected mean',0,Infinity),tolerance_mv:number(tolerance,'tolerance',0,Infinity),worker:required(worker),reviewer:required(reviewer)})]));
    } else if (caps.numericMission && receipt.name === 'experiment-plan.json' && typeof data?.input?.goal === 'string') {
      card.append(make('h3','Research Plan'));
      const name = input('Mission title'); name.maxLength = 180;
      const overall = people('Overall coordinator',['overall'],'chief'), planner = people('Mission planner',['mission'],'engineering-bot');
      const additional = picker('Additional candidate plans', p => p.name === receipt.name && !samePin(p,receipt),3);
      const iterations = input('Maximum iterations (1–4)','number'); iterations.value = '1';
      const timeout = input('Mission time budget in seconds','number');
      const timeLimit = () => Math.min(600,getContext().timeoutSeconds ?? 600);
      const refreshLimit = () => {
        timeout.min = '1'; timeout.max = String(timeLimit());
        if (!timeout.value || Number(timeout.value) > timeLimit()) timeout.value = timeout.max;
      };
      refreshLimit();
      timeout.addEventListener('focus',refreshLimit);
      button('Request mission proposal',async () => {
        const candidates = [pin(receipt),...additional()];
        const max_iterations = number(iterations,'iteration limit',1,candidates.length), timeout_seconds = number(timeout,'time budget up to ' + timeLimit() + ' seconds',1,timeLimit());
        if (!Number.isInteger(max_iterations) || !Number.isInteger(timeout_seconds)) throw new Error('Use whole numbers for mission limits.');
        missionState(await mission({kind:'propose',title:required(name),overall:required(overall),planner:required(planner),candidates,max_iterations,timeout_seconds}));
      });
    } else if (caps.numericMission && data?.id && receipt.name === 'mission-' + data.id + '-manifest.json') {
      card.append(make('h3','Research Plan'));
      const showMission = async () => missionState(await mission({kind:'status',mission:data.id}),data.id);
      button('Show mission status',showMission);
      const next = getContext().researchStep?.(receipt);
      if (next?.kind === 'review_proposal' || next?.kind === 'run_approved') {
        showMission().catch(err => { if (isCurrent()) notice.textContent = failure(err); });
      }
    } else if (caps.paperWriting && check?.reproduced === true && valid(check.input) && check.input.name === 'experiment-plan.json' &&
        check.worker?.bot && check.reviewer?.bot && check.worker.bot !== check.reviewer.bot &&
        Number.isFinite(check.worker.result?.mean) && Number.isFinite(check.reviewer.result?.mean)) {
      card.append(make('h3','Manuscript Progress'),make('p','Verified plan · ' + title(check.input)));
      const name = input('Manuscript title'), planner = people('Planner',['overall','mission'],'chief'), writer = people('Writer',['worker'],'paper-explorer'), reviewer = people('Reviewer',['reviewer'],'research-verifier');
      const plotter = people('Figure author',['worker'],null,{optional:true,exclude:()=>writer.value});
      const sources = picker('Source editions (up to eight)', e => e.media_type === 'application/json' && e.name.startsWith('discovery-') ||
        ['text/plain','text/markdown'].includes(e.media_type),8,context.studySources?.(receipt,context.userGoal) || []);
      const revise = input('Revise once after a rejected review','checkbox');
      button('Write and review manuscript',async () => {
        plotter.refreshActors();
        if (plotter.value && plotter.value === writer.value) throw new Error('Choose a distinct worker for the figure.');
        const originalGoals = getContext().researchStep?.(receipt)?.goals;
        const result = await command('paper_write',{plan:pin(check.input),plotter:plotter.value || null,planner:required(planner),writer:required(writer),reviewer:required(reviewer),
          title:required(name),sources:sources(),reviseOnRejection:revise.checked,
          ...(originalGoals?.length === 1 ? {userGoal:originalGoals[0]} : {})});
        results([result.receipt]);
      });
    } else if (data?.id && receipt.name === data.id + '-receipt.json' && /^paper-[a-f0-9-]{36}$/.test(data.id) &&
        valid(data.frozen_inputs) && valid(data.evidence) && valid(data.latest_draft) && data.draft_claims_verified === false) {
      card.append(make('h3','Manuscript Editor'));
      button('Open Manuscript Editor',() => manuscript());
      if (caps.paperExport && valid(data.reviewed_draft) && samePin(data.reviewed_draft,data.latest_draft) && data.decisions?.length) {
        const compile = input('Compile PDF with the offline TeX compiler','checkbox');
        button('Export reviewed edition',async () => results((await command('paper_export',{receipt:pin(receipt),compile:compile.checked})).files));
      }
    } else return null;
    async function manuscript() {
      const draft = await invoke('publication_read',{projectId,...pin(data.latest_draft)});
      if (!isCurrent()) return;
      if (!valid(draft?.receipt) || !samePin(draft.receipt,data.latest_draft) || typeof draft.text !== 'string') throw new Error('Manuscript text is unavailable.');
      const editor = make('dialog'), layout = make('div');
      editor.className = 'aps-edition-dialog'; layout.className = 'aps-three-pane';
      const refs = make('aside'), main = make('section'), review = make('aside');
      refs.append(make('h3','Sources'),make('p',title(data.frozen_inputs)),make('p',title(data.evidence)));
      main.append(make('h3','Manuscript'),make('p',title(draft.receipt)),make('pre',draft.text));
      if (draft.truncated) main.append(make('p','Preview limited to 64 KiB.'));
      review.append(make('h3','Review'),make('p',String(data.status).replaceAll('_',' ')),make('p','Draft claims are unverified.'));
      for (const entry of data.decisions || []) if (valid(entry.review)) review.append(make('p',title(entry.review)));
      const close = make('button','Close Manuscript Editor'); close.type = 'button'; close.className = 'ac-text-button';
      close.onclick = () => editor.close(); editor.onclose = () => editor.remove();
      layout.append(refs,main,review); editor.append(close,layout); card.append(editor);
      editor.showModal(); close.focus();
    }
    card.append(notice,output);
    return card;
  }
  window.AthenaNativeResearchActions = Object.freeze({create});
})();
