// Acceptance driver for the Windows NSIS-installed native process and its private WebView2 profile.
import assert from 'node:assert/strict';
import { createHash } from 'node:crypto';
import { mkdir, readFile, writeFile } from 'node:fs/promises';
import { createRequire } from 'node:module';
import { createServer } from 'node:http';
import { join } from 'node:path';
import { DatabaseSync } from 'node:sqlite';
import { setTimeout as delay } from 'node:timers/promises';

const model = 'installed-smoke:synthetic';
const answer = 'The installed host received the deterministic test reply.';
const pending = 'The cancellation test is streaming.';
const completePrompt = 'Reply with the installed acceptance phrase.';
const cancelPrompt = 'Start the installed cancellation check.';
const projectName = 'Installed Windows research';
const conversationName = 'Windows native acceptance';
const qa = createRequire(new URL('../athena-backend-handoff/athena-codex-ui/qa/package.json',import.meta.url));
const expectedRoster = ['chief','paper-explorer','data-analyst','engineering-bot','research-verifier'];
const bytesDir = new URL('../docs/native-engine/evidence/synthetic-emg/',import.meta.url);

export function webViewTestEnvironment(profile) {
  return { WEBVIEW2_USER_DATA_FOLDER:profile,
    WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS:'--remote-debugging-port=0 --remote-debugging-address=127.0.0.1' };
}

export function controlledOllama() {
  const witness = {models:0,shows:0,chatRequests:0,completed:0,held:0,disconnected:0};
  const frame = (content,done) => JSON.stringify({model,created_at:new Date().toISOString(),message:{role:'assistant',content},done,
    ...(done ? {done_reason:'stop',prompt_eval_count:10,eval_count:8} : {})})+'\n';
  async function handle(request,response) {
    if (request.method==='POST' && request.url==='/api/chat') witness.chatRequests++;
    if (request.method==='GET' && request.url==='/api/tags') {
      witness.models++;
      response.writeHead(200,{'Content-Type':'application/json'}).end(JSON.stringify({models:[{name:model,model}]}));
      return;
    }
    const chunks = []; let length=0;
    for await (const chunk of request) {
      length += chunk.length;
      if (length > 1024*1024) {response.writeHead(413).end(); return;}
      chunks.push(chunk);
    }
    let body;
    try { body=JSON.parse(Buffer.concat(chunks).toString()); } catch (_) {response.writeHead(400).end(); return;}
    if (request.method!=='POST' || body?.model!==model) {response.writeHead(400).end(); return;}
    if (request.url==='/api/show') {
      witness.shows++;
      response.writeHead(200,{'Content-Type':'application/json'}).end(JSON.stringify({capabilities:['completion','tools']}));
      return;
    }
    const question = body.messages?.filter(message=>message.role==='user').at(-1)?.content;
    if (request.url!=='/api/chat' || body.stream!==true || typeof question!=='string') {response.writeHead(400).end(); return;}
    if (question.includes(completePrompt)) {
      witness.completed++;
      response.writeHead(200,{'Content-Type':'application/x-ndjson'}).end(frame(answer,false)+frame('',true));
    } else if (question.includes(cancelPrompt)) {
      witness.held++;
      response.once('close',()=>{witness.disconnected++;});
      response.writeHead(200,{'Content-Type':'application/x-ndjson'}); response.write(frame(pending,false));
    } else response.writeHead(422).end();
  }
  return {handle:(request,response)=>void handle(request,response).catch(()=>response.destroy()),witness};
}

// A selected model belongs to this provider origin. Keep its listener alive
// across process restarts while capturing each launch's HTTP requests separately.
export async function runNativeRestartPair(verifyLaunch) {
  let provider = controlledOllama();
  const server = createServer((request, response) => provider.handle(request, response));
  await new Promise((ready, reject) => server.once('error', reject).listen(0, '127.0.0.1', ready));
  try {
    const endpoint = `http://127.0.0.1:${server.address().port}`;
    await verifyLaunch(1, endpoint, provider.witness);
    provider = controlledOllama();
    await verifyLaunch(2, endpoint, provider.witness);
  } finally {
    const closed = new Promise(resolve => server.close(resolve));
    server.closeAllConnections();
    await closed;
  }
}

async function debuggerAddress(profile, appPid, powershell, waitFor) {
  assert.ok(Number.isSafeInteger(appPid) && appPid>0);
  const value = await waitFor(async ()=>{
    for (const base of [join(profile,'EBWebView'),profile]) {
      let file;
      try { file=await readFile(join(base,'DevToolsActivePort'),'utf8'); } catch (err) {if (err.code==='ENOENT') continue; throw err;}
      const match=/^(\d+)\r?\n(\/devtools\/browser\/[a-f0-9-]{36})\s*$/i.exec(file);
      if (match && Number(match[1])>0 && Number(match[1])<=65535) return {port:Number(match[1]),path:match[2]};
    }
  },30000,'the installed WebView2 profile to publish its ephemeral debugging socket');
  const ownerInfo = await powershell(`
    $listeners = @(Get-NetTCPConnection -State Listen -LocalPort ${value.port} -ErrorAction Stop)
    if (-not $listeners -or @($listeners | Where-Object { $_.LocalAddress -notin @('127.0.0.1','::1') }).Count) { throw 'Non-loopback WebView2 debugging listener' }
    foreach ($entry in $listeners) {
      $processId = [int]$entry.OwningProcess
      $browser = Get-CimInstance Win32_Process -Filter "ProcessId = $processId" -ErrorAction Stop
      if ($browser.Name -ne 'msedgewebview2.exe') { throw 'Unexpected debugging socket owner' }
      for ($depth=0; $depth -lt 12 -and $processId -gt 0 -and $processId -ne ${appPid}; $depth++) {
        $parent = Get-CimInstance Win32_Process -Filter "ProcessId = $processId" -ErrorAction Stop
        $processId = [int]$parent.ParentProcessId
      }
      if ($processId -ne ${appPid}) { throw 'WebView2 socket is outside the installed Athena process tree' }
    }
    'verified'
  `);
  assert.equal(ownerInfo.stdout.trim(),'verified');
  return {url:'ws://127.0.0.1:'+value.port+value.path,port:value.port};
}

export async function runWindowsNativeUi({launch,profile,pid,powershell,waitFor,provider,evidence,onPort}) {
  const {url,port} = await debuggerAddress(profile,pid,powershell,waitFor);
  onPort(port);
  const {chromium} = qa('playwright');
  const browser = await chromium.connectOverCDP(url,{timeout:20000,noDefaults:true});
  let page;
  try {
    page = await waitFor(()=>{
      const candidates=browser.contexts().flatMap(context=>context.pages()).filter(p=>p.url()==='http://tauri.localhost/native.html');
      assert.ok(candidates.length<=1,'Ambiguous installed Athena WebView');
      return candidates[0];
    },20000,'the installed Athena native.html page');
    page.setDefaultTimeout(20000);
    if (evidence) await mkdir(evidence,{recursive:true});
    const record = {launch,webview2:browser.version(),transport:'Installed WebView2, native Tauri IPC, Rust host, controlled loopback Ollama provider',debugger:'ephemeral loopback, process ownership verified'};
    const sidebar = page.getByRole('complementary',{name:'Projects and conversations'});
    const prompt = page.getByRole('textbox',{name:'Research question or task',exact:true});
    const results = page.locator('#ac-workbench-slot');
    const transcript = page.locator('#ac-pi-transcript');
    const runState = state => page.waitForFunction(state=>document.querySelector('#athena-codex')?.dataset.runStatus===state,state);
    const waitForSelectedModel = () => page.waitForFunction(tag => {
      const select = document.querySelector('#ac-native-model');
      return select && !select.disabled && [...select.options].some(option => option.value === tag) && select.value === tag;
    }, model);
    const screenshot = async key => evidence && page.screenshot({path:join(evidence,'windows-native-'+key+'.png'),animations:'disabled'});
    async function openResults() {
      if (await results.isVisible()) return;
      await sidebar.getByRole('button',{name:'Settings',exact:true}).click();
      const settingsDialog = page.getByRole('dialog',{name:'Settings'});
      await settingsDialog.locator('#ast-tab-files').click();
      await settingsDialog.getByRole('button',{name:'Research publications',exact:true}).click();
      await results.waitFor({state:'visible'});
    }
    await page.locator('#athena-codex[data-desktop-view="conversation"]').waitFor();
    if (launch===1) {
      await sidebar.getByRole('button',{name:'Add project',exact:true}).click();
      const projectDialog = page.getByRole('dialog',{name:'New project',exact:true});
      await projectDialog.getByRole('textbox',{name:'Project name',exact:true}).fill(projectName);
      await projectDialog.getByRole('button',{name:'Create',exact:true}).click();
      await projectDialog.waitFor({state:'hidden'});
    }
    const projectsToggle = sidebar.getByRole('button',{name:'Research projects',exact:true});
    if ((await projectsToggle.getAttribute('aria-expanded')) !== 'true') await projectsToggle.click();
    await sidebar.getByRole('button',{name:projectName,exact:true}).and(page.locator('[aria-current="true"]')).waitFor();
    await prompt.waitFor();
    for (const bot of expectedRoster) await sidebar.locator('[data-agr-bot="'+bot+'"]').first().waitFor();
    await page.getByRole('button',{name:'Open side view',exact:true}).click();
    await page.locator('#athena-side-view[data-open="true"]').waitFor();
    await page.getByRole('button',{name:'Close side view',exact:true}).click();
    if (launch===1) {
      await sidebar.getByRole('button',{name:'New chat',exact:true}).click();
      const activeSessionRow = sidebar.locator('.ac-recent-row:has([aria-current="page"])');
      await activeSessionRow.waitFor();
      await activeSessionRow.hover();
      await activeSessionRow.getByRole('button',{name:'Rename conversation',exact:true}).click({ force: true });
      const dialog = page.getByRole('dialog',{name:'Rename conversation',exact:true});
      await dialog.getByRole('textbox',{name:'Conversation name',exact:true}).fill(conversationName);
      await dialog.getByRole('button',{name:'Save',exact:true}).click();
      await dialog.waitFor({state:'hidden'});
    }
    await sidebar.getByRole('button',{name:conversationName,exact:true}).and(page.locator('[aria-current="page"]')).waitFor();
    const chooser=page.locator('#ac-native-model');
    if (launch===1) {
      await page.getByRole('button',{name:'Select model',exact:true}).click();
      await page.getByRole('button',{name:model,exact:true}).click();
      await waitForSelectedModel();
      const mode = page.locator('#ac-mode-select');
      if (await mode.isVisible() && await mode.isEnabled()) await mode.selectOption('single');
      await page.waitForFunction(() => document.querySelector('#athena-codex')?.dataset.researchMode === 'single' &&
        (document.querySelector('#ac-mode-select')?.value ?? 'single') === 'single');
      const send=page.getByRole('button',{name:'Send message'});
      await prompt.fill(completePrompt); await send.click();
      await runState('succeeded');
      await transcript.getByText(answer,{exact:false}).first().waitFor();
      await screenshot('completed');
      await prompt.fill(cancelPrompt); await send.click();
      await runState('running');
      await transcript.getByText(pending,{exact:false}).first().waitFor();
      await page.getByRole('button',{name:'Stop response'}).click();
      await runState('cancelled');
      await waitFor(()=>provider.disconnected>0,10000,'the Rust cancellation to close the pending provider stream');
      assert.equal(provider.completed,1); assert.equal(provider.held,1); assert.ok(provider.shows>0);
      await screenshot('cancelled');
      await openResults();
      await results.getByText('No published artifacts in this project.',{exact:true}).waitFor();
      record.roster=expectedRoster; record.provider={...provider}; record.completed=true; record.cancelled=true;
    } else {
      await runState('cancelled');
      await transcript.getByText(answer,{exact:false}).first().waitFor();
      await waitForSelectedModel();
      assert.equal(await chooser.inputValue(),model);
      await openResults();
      await results.getByRole('button',{name:'Read manuscript.pdf · v1',exact:true}).click();
      await results.getByText('PDF page 1 of 3',{exact:true}).waitFor();
      await results.getByRole('button',{name:'Next PDF page'}).click();
      await results.getByText('PDF page 2 of 3',{exact:true}).waitFor();
      const ink=await results.locator('canvas[aria-label="Rendered manuscript page"]').evaluate(node=>{
        const data=node.getContext('2d').getImageData(0,0,node.width,node.height).data;
        let pixels=0; for(let i=0;i<data.length;i+=4) if(data[i+3] && data[i]<128 && data[i+1]<128 && data[i+2]<128) pixels++;
        return pixels;
      });
      assert.ok(ink>1000,'The installed WebView must paint manuscript text');
      await results.getByRole('button',{name:'Previous PDF page'}).click();
      await results.getByText('PDF page 1 of 3',{exact:true}).waitFor();
      await page.getByRole('button',{name:'Expand inspector'}).click();
      await results.getByText('PDF page 1 of 3',{exact:true}).scrollIntoViewIfNeeded();
      await screenshot('restored-pdf');
      const provenance=JSON.parse(await readFile(new URL('provenance.json',bytesDir),'utf8'));
      record.replayed=true; record.pdf={sha256:provenance.files['manuscript.pdf'].sha256,pages:3,secondPageInkPixels:ink,
        source:'Checked-in synthetic EMG report seeded as an immutable QA edition between launches'};
      assert.ok(provider.models > 0, 'Restart must discover the model catalog again');
      assert.equal(provider.chatRequests,0,'Replay must reopen stored messages without a new inference request');
      record.provider = {...provider};
    }
    if(evidence) await writeFile(join(evidence,'windows-native-ui-'+launch+'.json'),JSON.stringify(record,null,2)+'\n');
    console.log(JSON.stringify(record));
  } catch(e) {
    if(evidence && page) await page.screenshot({path:join(evidence,'windows-native-failure-'+launch+'.png')}).catch(()=>{});
    throw e;
  } finally { await browser.close(); }
}

export async function prepareRestartFixture(database) {
  const bytes=await readFile(new URL('manuscript.pdf',bytesDir));
  const digest=createHash('sha256').update(bytes).digest('hex');
  const provenance=JSON.parse(await readFile(new URL('provenance.json',bytesDir),'utf8'));
  assert.equal(digest,provenance.files['manuscript.pdf'].sha256);
  const store=new DatabaseSync(join(database,'athena-core.sqlite'));
  try {
    const selected=store.prepare('SELECT project FROM desktop_selection WHERE singleton=1').get().project;
    assert.equal(store.prepare('SELECT name FROM desktop_projects WHERE id=?').get(selected).name,projectName);
    const profiles = store.prepare('SELECT id FROM bots WHERE project=? ORDER BY id').all(selected).map(row => row.id);
    assert.deepEqual(profiles, [...expectedRoster].sort());
    assert.equal(store.prepare("SELECT count(*) AS n FROM events WHERE kind='run.completed'").get().n,1);
    assert.equal(store.prepare("SELECT count(*) AS n FROM events WHERE kind='run.cancelled'").get().n,1);
    store.prepare("INSERT INTO native_publications(project,name,version,media_type,digest,bytes) VALUES (?,'manuscript.pdf',1,'application/pdf',?,?)").run(selected,digest,bytes);
  } finally {store.close();}
}

export async function verifyClosedDebugPort(port) {
  // Probe only the port allocated by the isolated WebView. A closed socket must refuse.
  for (let attempt=0;attempt<20;attempt++) {
    let response;
    try { response=await fetch('http://127.0.0.1:'+port+'/json/version',{signal:AbortSignal.timeout(1000)}); }
    catch(error) {if(error.cause?.code==='ECONNREFUSED') return; throw error;}
    await response.body?.cancel();
    await delay(250);
  }
  throw new Error('The QA WebView2 debugging endpoint survived its host process.');
}
