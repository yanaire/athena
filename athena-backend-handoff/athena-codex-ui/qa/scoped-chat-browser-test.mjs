// Verify conversational routing and display preferences in the packaged shared shell.
// Inference and OS file selection are controlled at the Tauri boundary.
import assert from 'node:assert/strict';
import { readFile } from 'node:fs/promises';
import { chromium } from 'playwright';

const frontend = new URL('../../../src-tauri/frontend/', import.meta.url);
const base = 'https://native-chat.test';
const browser = await chromium.launch(process.env.ATHENA_TEST_CHROMIUM ? {executablePath:process.env.ATHENA_TEST_CHROMIUM} : {});
try {
  const page = await browser.newPage({viewport:{width:1440,height:900}});
  const failures = [];
  page.on('pageerror', error => failures.push(error.message));
  const seen = [];
  const project = 'p', session = 's';
  const receipt = name => ({name,project,version:1,sha256:'a'.repeat(64),media_type:'application/json',size:120,run:'review',session:'independent-review'});
  const verification = receipt('verification.json');
  const plan = receipt('experiment-plan.json');
  const trialId = '11111111-2222-4333-8444-555555555555';
  const metrics = receipt('emg-metrics.json'), source = receipt('attachment-recording.csv');
  const literature = receipt('discovery-crossref.json');
  const checkpoint = receipt('mission-'+trialId+'-1-checkpoint.json');
  const approval = receipt('mission-'+trialId+'-1-approval.json');
  const originalGoal = 'EMG 데이터셋을 분석하고 관련 논문을 찾아 실험 결과를 독립적으로 검증한 뒤 논문 초안을 작성해 줘.';
  const roles = [['chief','overall'],['engineering-bot','mission'],['data-analyst','worker'],['research-verifier','reviewer'],['paper-explorer','worker']];
  const records = roles.map(([id,role])=>({project,id,name:id,role,revision:1,enabled:true,model:null,modelTools:false,instructions:''}));
  const events = [
    ['run.started',{message:{role:'user',content:'Review the study'}}],
    ['run.completed',{summary:'Measurements reproduced.',workflowReceipt:{editions:[verification]}}],
  ].map(([kind,payload],i)=>({version:1,session_id:session,bot_id:'chief',run_id:'verified',task_id:'verified',seq:i+1,kind,payload}));
  await page.route(base+'/**',async route=>{
    const name=new URL(route.request().url()).pathname.slice(1);
    const types={'native.html':'text/html','native-assets/workspace.js':'text/javascript','native-assets/workspace.css':'text/css'};
    if (!types[name]) return route.fulfill({status:404,body:''});
    return route.fulfill({contentType:types[name],body:await readFile(new URL(name,frontend))});
  });
  await page.exposeFunction('chatCommand', async (name,args) => {
    seen.push({name,args});
    switch(name) {
      case 'native_bootstrap': return {engineKind:'native',providerId:'ollama',capabilities:{projects:true,sessions:true,streaming:true,replay:true,
        modelSelection:true,bot_registry:true,bot_direct:true,team_mode:true,mention_routing:true,scopedRouting:true,emgAnalysis:true,paperWriting:true,attachmentImport:true},
        selectedProjectId:project,selectedSessionId:session,projects:[{id:project,name:'Study',model:'local',modelTools:true}],sessions:[{id:session,name:'Chat',projectId:project}]};
      case 'native_list_models': return ['local'];
      case 'native_bot_list': return records;
      case 'native_replay': return {events:events.filter(e=>e.seq>args.after),highWater:events.length};
      case 'native_conversation_send': {
        const runId='answer-'+events.length;
        events.push({version:1,session_id:session,bot_id:'chief',run_id:runId,task_id:runId,seq:events.length+1,
          kind:'run.started',payload:{message:{role:'user',content:args.prompt}}});
        return {runId};
      }
      case 'native_attachment_import': return {...receipt('attachment-measurements.csv'),media_type:'text/csv'};
      case 'native_emg_analyze': return {metrics};
      case 'native_publication_read': {
        if (args.name === checkpoint.name) {
          assert.deepEqual(args,{projectId:project,name:checkpoint.name,version:1,sha256:checkpoint.sha256});
          return {receipt:checkpoint,truncated:false,text:JSON.stringify({approval,assessed:{reproduced:true,input:plan,
            worker:{bot:'data-analyst',result:{mean:4}},reviewer:{bot:'research-verifier',result:{mean:4}}}})};
        }
        assert.deepEqual(args,{projectId:project,name:verification.name,version:1,sha256:verification.sha256});
        return {receipt:verification,truncated:false,text:JSON.stringify({reproduced:true,input:plan,worker:{bot:'data-analyst',result:{mean:4}},
          reviewer:{bot:'research-verifier',run:verification.run,session:verification.session,result:{mean:4}}})};
      }
      case 'native_paper_write': return {receipt:receipt('paper-'+trialId+'-receipt.json')};
      default: throw Error('Unexpected native invocation '+name);
    }
  });
  await page.addInitScript(()=>{
    window.__TAURI__ = {core:{invoke:(name,args={})=>window.chatCommand(name,args)},event:{listen:async()=>()=>{}}};
  });
  await page.goto(base+'/native.html');
  const input=page.locator('#ac-prompt-input');
  async function sendWithEnter(prompt) {
    await input.fill(prompt);
    await page.getByRole('button',{name:'Send message',exact:true}).click({trial:true});
    await input.press('Enter');
  }
  function waitForRun(runId,status,action) {
    return page.waitForFunction(expected => {
      const run = window.AthenaApp.getState().run;
      return run?.id === expected.runId && run.status === expected.status &&
        document.querySelector('.acm-send')?.getAttribute('aria-label') === expected.action;
    },{runId,status,action});
  }
  await page.waitForFunction(()=>window.AthenaApp?.getState().artifacts?.length===1);
  await input.fill('First line');
  await input.press('Shift+Enter');
  await input.type('Second line');
  assert.equal(await input.inputValue(), 'First line\nSecond line');
  await input.dispatchEvent('compositionstart');
  await input.dispatchEvent('keydown', {key:'Enter', code:'Enter', isComposing:true, bubbles:true});
  await input.dispatchEvent('compositionend');
  assert.equal(await input.inputValue(), 'First line\nSecond line');
  assert.ok(!seen.some(c=>c.name==='native_conversation_send'));
  await page.waitForTimeout(100);
  await sendWithEnter('검증한 연구 결과로 논문 초안을 작성해 줘');
  await page.getByRole('button',{name:'Use evidence',exact:true}).click();
  await page.getByRole('heading',{name:'Manuscript Progress',exact:true}).waitFor();
  assert.ok(!seen.some(c=>c.name==='native_conversation_send'));
  await page.keyboard.press('Escape');
  for (const question of ['What is EMG research?', 'EMG 데이터 분석 방법을 알려주세요.', 'How do I write a paper from verified results?']) {
    await sendWithEnter(question);
    await page.waitForFunction(() => document.querySelector('#ac-prompt-input').value === '');
    assert.ok(seen.some(c=>c.name==='native_conversation_send' && c.args.prompt===question));
    const admitted = events.at(-1);
    assert.equal(admitted.kind,'run.started');
    assert.equal(admitted.payload.message.content,question);
    // The host acknowledges submission before the terminal journal entry is available.
    await waitForRun(admitted.run_id,'running','Stop response');
    events.push({...admitted,seq:events.length+1,kind:'run.completed',payload:{summary:'Fixture answer.'}});
    await waitForRun(admitted.run_id,'succeeded','Send message');
  }
  assert.ok(!seen.some(c=>c.name==='native_attachment_import'));
  await sendWithEnter('첨부 EMG 데이터를 분석하고 결과를 설명해 주세요. 관련 논문도 찾아주세요.');
  await page.getByText('Dataset provenance',{exact:false}).waitFor();
  assert.ok(seen.some(c=>c.name==='native_attachment_import'&&c.args.sessionId===session));
  await page.keyboard.press('Escape');
  for (const mode of ['single','team']) {
    await page.getByLabel('Delegation scope').selectOption(mode);
    await sendWithEnter(originalGoal);
    await page.getByLabel('Dataset provenance').selectOption('synthetic');
    await page.getByRole('button',{name:'Analyze',exact:true}).click();
    await page.getByRole('dialog',{name:'Analyze EMG data'}).waitFor({state:'hidden'});
    const analysis = seen.filter(c => c.name === 'native_emg_analyze').at(-1);
    assert.equal(analysis.args.userGoal,originalGoal);
    assert.ok(analysis.args.literatureQuery);
    assert.equal(analysis.args.scope.allowDelegation,mode === 'team');
    assert.equal(analysis.args.scope.costLimit,'local_only');
    assert.deepEqual(analysis.args.scope.members,mode === 'single' ? [] :
      ['paper-explorer','data-analyst','engineering-bot','research-verifier'].map(botId=>({botId,revision:1})));
  }
  await page.getByRole('button',{name:'Settings',exact:true}).click();
  await page.locator('[data-ast-theme=dark]').click();
  await page.keyboard.press('Escape');
  await page.reload();
  await page.waitForFunction(()=>document.querySelector('#athena-codex')?.dataset.theme==='dark');
  const append = (runId, kind, payload) => events.push({version:1,session_id:session,bot_id:'chief',
    run_id:runId,task_id:runId,seq:events.length+1,kind,payload});
  append('emg','run.started',{message:{role:'user',content:originalGoal}});
  append('emg','workflow.started',{stage:'emg_analysis',source:{name:source.name,version:source.version,sha256:source.sha256}});
  append('emg','run.completed',{summary:'Published measurements.',workflowReceipt:{editions:[metrics,literature],next:{kind:'register_hypothesis',receipt:metrics}}});
  append('trial','run.started',{message:{role:'user',content:'Research mission action'}});
  append('trial','run.completed',{summary:'Goal met.',workflowReceipt:{editions:[checkpoint,plan],
    next:{kind:'continue_manuscript',receipt:checkpoint,analysis:metrics}}});
  const unrelated = {...metrics,version:2};
  const otherCheck = {...checkpoint,name:checkpoint.name.replace('-1-checkpoint','-2-checkpoint')};
  append('other','run.started',{message:{role:'user',content:'EMG 기록을 분석하고 문헌을 검색해 주세요.'}});
  append('other','workflow.started',{stage:'emg_analysis',source:{name:source.name,version:source.version,sha256:source.sha256}});
  append('other','run.completed',{summary:'Published measurements.',workflowReceipt:{editions:[unrelated,{...literature,version:2}],next:{kind:'register_hypothesis',receipt:unrelated}}});
  append('other-trial','run.started',{message:{role:'user',content:'Second experiment'}});
  append('other-trial','run.completed',{summary:'Completed.',workflowReceipt:{editions:[otherCheck],
    next:{kind:'continue_manuscript',receipt:otherCheck,analysis:unrelated}}});
  await page.reload();
  await page.getByRole('button',{name:'Register a hypothesis',exact:true}).first().waitFor();
  assert.equal(await page.getByRole('button',{name:'Continue to manuscript',exact:true}).count(),1);
  await page.getByRole('button',{name:'Continue to manuscript',exact:true}).click();
  await page.getByRole('heading',{name:'Manuscript Progress',exact:true}).waitFor();
  assert.equal(await page.getByLabel('Planner',{exact:true}).inputValue(),'chief');
  assert.equal(await page.getByLabel('Writer',{exact:true}).inputValue(),'paper-explorer');
  assert.equal(await page.getByLabel('Reviewer',{exact:true}).inputValue(),'research-verifier');
  assert.equal(await page.getByLabel('Figure author',{exact:true}).inputValue(),'');
  assert.equal(await page.getByLabel('discovery-crossref.json · v1',{exact:true}).isChecked(),true);
  assert.equal(await page.getByLabel('discovery-crossref.json · v2',{exact:true}).count(),0);
  await page.getByLabel('Manuscript title',{exact:true}).fill('Verified EMG findings');
  await page.getByRole('button',{name:'Write and review manuscript',exact:true}).click();
  await page.getByRole('button',{name:'Open paper-'+trialId+'-receipt.json · v1',exact:true}).waitFor();
  const writing = seen.find(c=>c.name==='native_paper_write');
  assert.equal(writing.args.userGoal,originalGoal);
  assert.deepEqual(writing.args.plan,{name:plan.name,version:plan.version,sha256:plan.sha256});
  assert.deepEqual(writing.args.sources,[{name:literature.name,version:literature.version,sha256:literature.sha256}]);
  assert.deepEqual(writing.args.scope,seen.filter(c=>c.name==='native_emg_analyze').at(-1).args.scope);
  assert.deepEqual(failures,[]);
  console.log('Packaged chat restored the exact EMG writing request and verified checkpoint, selected scoped roles, and preserved the other experiment and theme.');
} finally {
  await browser.close();
}
