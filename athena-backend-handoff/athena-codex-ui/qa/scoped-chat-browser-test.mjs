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
      case 'native_attachment_import': return {...receipt('attachment-measurements.csv'),media_type:'text/csv'};
      case 'native_publication_read': {
        assert.deepEqual(args,{projectId:project,name:verification.name,version:1,sha256:verification.sha256});
        return {receipt:verification,truncated:false,text:JSON.stringify({reproduced:true,input:plan,worker:{bot:'data-analyst',result:{mean:4}},
          reviewer:{bot:'research-verifier',run:verification.run,session:verification.session,result:{mean:4}}})};
      }
      default: throw Error('Unexpected native invocation '+name);
    }
  });
  await page.addInitScript(()=>{
    window.__TAURI__ = {core:{invoke:(name,args={})=>window.chatCommand(name,args)},event:{listen:async()=>()=>{}}};
  });
  await page.goto(base+'/native.html');
  const input=page.locator('#ac-prompt-input');
  await page.waitForFunction(()=>window.AthenaApp?.getState().artifacts?.length===1);
  await input.fill('검증한 연구 결과로 논문 초안을 작성해 줘');
  await input.press('Enter');
  await page.getByRole('button',{name:'Use evidence',exact:true}).click();
  await page.getByRole('heading',{name:'Manuscript Progress',exact:true}).waitFor();
  assert.ok(!seen.some(c=>c.name==='native_conversation_send'));
  await page.keyboard.press('Escape');
  await input.fill('첨부 EMG 데이터를 분석하고 논문을 검색해 주세요.');
  await input.press('Enter');
  await page.getByText('Dataset provenance',{exact:false}).waitFor();
  assert.ok(seen.some(c=>c.name==='native_attachment_import'&&c.args.sessionId===session));
  await page.keyboard.press('Escape');
  await page.getByRole('button',{name:'Settings',exact:true}).click();
  await page.locator('[data-ast-theme=dark]').click();
  await page.keyboard.press('Escape');
  await page.reload();
  await page.waitForFunction(()=>document.querySelector('#athena-codex')?.dataset.theme==='dark');
  assert.deepEqual(failures,[]);
  console.log('Packaged shell passed verified-paper routing, EMG attachment consent and restart theme restoration.');
} finally {
  await browser.close();
}
