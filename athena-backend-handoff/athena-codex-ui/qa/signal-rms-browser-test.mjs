// Real packaged WebView UI with a controlled Tauri boundary. Rust tests own arithmetic and approval.
import assert from 'node:assert/strict';
import { readFile } from 'node:fs/promises';
import { chromium } from 'playwright';

const browser = await chromium.launch(process.env.ATHENA_TEST_CHROMIUM ?
  {executablePath:process.env.ATHENA_TEST_CHROMIUM} : {});
const base = 'https://signal-rms.test';
const frontend = new URL('../../../src-tauri/frontend/', import.meta.url);
const project = 'signal-project', session = 'signal-chat', run = 'rms-run';
const sha256 = 'a'.repeat(64), nextSha = 'b'.repeat(64);
const format = {kind:'signal',modality:'EMG',samplingHz:1000,channels:['CH1','CH2'],unit:'µV',fileName:'trial.bin'};
const edition = {dataset_id:'trial', version:1, format,
  blob:{project_id:project,sha256,size_bytes:48000,media_type:'application/octet-stream',version:1}};
const editions = [edition], events = [], sends = [], sourceReads = [];
let approve = false, executions = 0;
const errors = [];
const prompt = '선택 구간의 RMS를 CH1의 [0, 3)초와 비교해줘';
const rows = [
  {interval:'selection',range:[3,6],channel:'CH1',samples:3000,unit:'µV',rms:10},
  {interval:'comparison',range:[0,3],channel:'CH1',samples:3000,unit:'µV',rms:5}
];
const source = {projectId:project,artifactId:edition.dataset_id,artifactVersion:1,sha256};
const receipt = {name:'signal-rms-comparison.json',project,session,run,version:1,sha256:'c'.repeat(64),
  size:512,media_type:'application/json'};
const event = (kind,payload) => events.push({version:1,session_id:session,bot_id:'chief',run_id:run,task_id:run,
  seq:events.length+1,kind,payload});

try {
  const page = await browser.newPage({viewport:{width:1440,height:900}});
  page.setDefaultTimeout(10000);
  page.on('pageerror', error => errors.push(error.message));
  await page.route(base+'/**', async route => {
    const file = new URL(route.request().url()).pathname.slice(1);
    const types = {'native.html':'text/html','native-assets/workspace.js':'text/javascript','native-assets/workspace.css':'text/css'};
    if (!types[file]) return route.fulfill({status:404,body:''});
    return route.fulfill({contentType:types[file],body:await readFile(new URL(file,frontend))});
  });
  await page.exposeFunction('command', (name,args) => {
    switch (name) {
      case 'native_bootstrap': return {engineKind:'native',providerId:'ollama',
        capabilities:{projects:true,sessions:true,streaming:true,replay:true,publications:true,scientificBlobs:true,
          workspaceShell:true},
        selectedProjectId:project,selectedSessionId:session,projects:[{id:project,name:'Study',model:'local',modelTools:false}],
        sessions:[{id:session,name:'Signal chat',projectId:project}]};
      case 'native_list_models': return ['local'];
      case 'native_notebook_list':
      case 'native_bot_list':
      case 'native_list_reminders': return [];
      case 'native_publication_list': return {editions:[],nextAfter:null};
      case 'native_workspace_state_load':
      case 'native_workspace_state_save': return null;
      case 'native_blob_list': assert.equal(args.projectId,project); return editions;
      case 'native_blob_signal_viewport': throw Error('unknown command');
      case 'native_blob_read_range':
        assert.equal(args.projectId,project);
        assert.equal(args.sha256,sha256);
        sourceReads.push(args);
        return new Array(args.length).fill(0);
      case 'native_replay': return {events:events.filter(item=>item.seq>args.after),highWater:events.length};
      case 'native_signal_rms_send': {
        sends.push(args);
        if (!approve) return {declined:true};
        executions++;
        event('run.started',{message:{role:'user',content:args.prompt}});
        event('tool.started',{round:1,id:'rms',name:'signal_rms_compare'});
        event('tool.completed',{round:1,id:'rms',name:'signal_rms_compare',result:{receipt,source,rows}});
        event('run.completed',{workflowReceipt:{editions:[receipt]}});
        return {runId:run};
      }
      default: throw Error('Unexpected native invocation '+name);
    }
  });
  await page.addInitScript(() => {
    window.__TAURI__ = {core:{invoke:async (name,args={}) => {
      const result = await window.command(name,args);
      if (name === 'native_blob_read_range') return Uint8Array.from(result);
      if (result?.declined) throw Error('Research action was cancelled.');
      return result;
    }},event:{listen:async()=>()=>{}}};
  });
  await page.goto(base+'/native.html');
  await page.getByRole('button',{name:'Workspace',exact:true}).click();
  await page.getByRole('button',{name:'Datasets',exact:true}).click();
  await page.locator('[data-athena-action=open-resource][data-athena-kind=biomedical_signal]').click();
  const graph = page.locator('[data-athena-slot=workspace-center] .signal-traces').locator('..');
  await graph.getByRole('checkbox',{name:'CH2',exact:true}).uncheck();
  await graph.getByLabel('Interval start (s)').fill('3');
  await graph.getByRole('button',{name:'Use interval in chat'}).click();
  const draft = page.locator('.ac-signal-draft');
  await draft.getByText('trial.bin · v1 · CH1 · [3, 6) s').waitFor();
  const input = page.locator('#ac-prompt-input');
  assert.equal(await input.inputValue(),'');
  assert.equal(sends.length,0);

  const parsed = await page.evaluate(() => window.AthenaNativeSignalRms
    .comparisonFromPrompt('Compare RMS with CH2 [3, 6)', [3,6], ['CH1','CH2'], ['CH1']));
  assert.deepEqual(parsed,{channel:'CH2',range:[3,6]});
  await input.fill('이 구간 RMS를 이전 구간과 비교해서 설명해줘');
  await input.press('Enter');
  await draft.getByText('비교할 구간의 시작과 끝을 초 단위로 입력해 주세요.').waitFor();
  assert.equal(sends.length,0);
  await draft.getByLabel('Selection start (s)').fill('2');
  await draft.getByText('trial.bin · v1 · CH1 · [2, 6) s').waitFor();
  await draft.getByLabel('Selection start (s)').fill('3');
  await input.fill(prompt);
  await input.press('Enter');
  await page.getByText('Research action was cancelled.',{exact:true}).waitFor();
  assert.equal(executions,0);

  approve = true;
  await input.press('Enter');
  const card = page.locator('.ac-signal-rms-card');
  await card.getByText('Signal RMS comparison',{exact:true}).waitFor();
  assert.deepEqual(sends.at(-1).selection,{artifactId:'trial',artifactVersion:1,sha256,channels:['CH1'],range:[3,6]});
  assert.deepEqual(sends.at(-1).comparison,{channel:'CH1',range:[0,3]});
  assert.deepEqual(await card.locator('tbody tr').allTextContents(),
    ['SelectedCH1[3, 6) s3000µV10','ComparisonCH1[0, 3) s3000µV5']);

  async function reopen() {
    await card.getByText('Source edition and intervals',{exact:true}).click();
    await card.getByText('SHA-256 '+sha256,{exact:true}).waitFor();
    await card.getByRole('button',{name:'Open CH1 [3, 6) s',exact:true}).click();
    await card.getByText('View 3–6 s',{exact:true}).waitFor();
    await card.locator('svg[aria-label=CH1]').waitFor();
    assert.equal(sourceReads.at(-1).offset,24000);
    assert.equal(await card.locator('svg[aria-label=CH2]').count(),0);
  }
  await reopen();
  editions.unshift({...edition,version:2,blob:{...edition.blob,sha256:nextSha}});
  await page.reload();
  await reopen();
  assert.equal(executions,1);
  assert.deepEqual(errors,[]);
  console.log('Signal RMS browser flow passed with a controlled host, including clarification, denial and pinned replay.');
} finally {
  await browser.close();
}
