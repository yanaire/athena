// Exercise the bundled native shell and PDF.js worker. The Tauri IPC boundary is controlled.
import assert from 'node:assert/strict';
import { createHash } from 'node:crypto';
import { readFile } from 'node:fs/promises';
import { createServer } from 'node:http';
import { join } from 'node:path';
import { fileURLToPath } from 'node:url';
import { chromium } from 'playwright';

const root = fileURLToPath(new URL('../../../',import.meta.url));
const frontend = process.env.ATHENA_NATIVE_FRONTEND || join(root,'src-tauri/frontend');
const evidence = join(root,'docs/native-engine/evidence/synthetic-emg');
const bytes = await readFile(join(evidence,'manuscript.pdf'));
const provenance = JSON.parse(await readFile(join(evidence,'provenance.json'),'utf8'));
const hash = value => createHash('sha256').update(value).digest('hex');
assert.equal(hash(bytes),provenance.files['manuscript.pdf'].sha256);
assert.equal(bytes.length,provenance.files['manuscript.pdf'].bytes);
const {app} = JSON.parse(await readFile(join(root,'src-tauri/tauri.conf.json'),'utf8'));
const assets = new Map([
  ['/native.html','text/html'],['/native-assets/workspace.css','text/css'],['/native-assets/workspace.js','text/javascript'],
  ...['pdf-viewer.mjs','pdfjs/pdf.min.mjs','pdfjs/pdf.worker.min.mjs'].map(name => ['/native-assets/'+name,'text/javascript'])
]);
const requests = [];
const server = createServer(async (request, response) => {
  const name = new URL(request.url,'http://localhost').pathname;
  requests.push(name);
  if (!assets.has(name)) { response.writeHead(404).end(); return; }
  response.writeHead(200,{'Content-Type':assets.get(name),'Content-Security-Policy':app.security.csp});
  response.end(await readFile(join(frontend,name)));
});
await new Promise(resolve => server.listen(0,'127.0.0.1',resolve));
const origin = 'http://127.0.0.1:' + server.address().port;
let browser;
try {
  browser = await chromium.launch(process.env.ATHENA_TEST_CHROMIUM ? {executablePath:process.env.ATHENA_TEST_CHROMIUM} : {});
  const page = await browser.newPage({viewport:{width:1440,height:1000}, reducedMotion:'reduce'});
  const errors = [], calls = [];
  page.on('pageerror',e => errors.push(e.message));
  page.on('console',msg => {if (msg.type()==='error' && /Content Security Policy/.test(msg.text())) errors.push(msg.text());});
  page.on('request',request => {if (!request.url().startsWith(origin + '/')) errors.push('Unexpected network request '+request.url());});
  const selectedProjectId = provenance.project, selectedSessionId = 'pdf-browser-check';
  const makeReceipt = (name,media_type,content) => ({project:selectedProjectId,session:null,run:null,name,version:1,media_type,sha256:hash(content),size:content.length});
  const manuscript = makeReceipt('manuscript.pdf','application/pdf',bytes);
  const noteText = 'Synthetic EMG calibration, independent manuscript review.';
  const note = makeReceipt('method.txt','text/plain',Buffer.from(noteText));
  let mode = 'valid', release, started;
  await page.exposeFunction('pdfTestInvoke',async (cmd,args) => {
    calls.push([cmd,args]);
    switch(cmd) {
      case 'native_bootstrap': return {
        engineKind:'native',capabilities:{projects:true,sessions:true,publications:true,pdfPreview:true,replay:true},
        selectedProjectId,selectedSessionId,projects:[{id:selectedProjectId,name:'Synthetic EMG',model:'',modelTools:false}],
        sessions:[{projectId:selectedProjectId,id:selectedSessionId,name:'Synthetic EMG calibration'}]
      };
      case 'native_replay': return {events:[],highWater:0};
      case 'native_list_models': return [];
      case 'native_publication_list': return {editions:[manuscript,note],nextAfter:null};
      case 'native_publication_read': {
        const receipt = args.name === note.name ? note : manuscript;
        assert.equal(args.projectId,selectedProjectId);
        assert.equal(args.sha256,receipt.sha256);
        if (args.name === manuscript.name && mode === 'wrong-project') return {receipt:{...receipt,project:'wrong-project'},text:null,truncated:false};
        if (args.name === manuscript.name && mode === 'wrong-digest') return {receipt:{...receipt,sha256:'0'.repeat(64)},text:null,truncated:false};
        return {receipt,text:receipt === note ? noteText : null,truncated:false};
      }
      case 'native_publication_pdf': {
        assert.deepEqual(args,{projectId:selectedProjectId,name:manuscript.name,version:1,sha256:manuscript.sha256});
        if (mode === 'pending') {
          started(); await new Promise(resolve => {release=resolve;});
        }
        if (mode === 'rejected') throw new Error('publication_digest_changed');
        if (mode === 'corrupt') { const copy = Buffer.from(bytes); copy[32] ^= 1; return [...copy]; }
        return [...bytes];
      }
      default: throw new Error('Unexpected IPC '+cmd);
    }
  });
  await page.addInitScript(() => {
    window.__TAURI__ = {core:{invoke:window.pdfTestInvoke},event:{listen:async()=>()=>{}}};
  });
  await page.goto(origin+'/native.html');
  await page.waitForFunction(project=>window.AthenaApp?.getState().projectId === project,selectedProjectId);
  await page.getByRole('button',{name:'Open side view'}).click();
  const inspector = page.getByRole('navigation',{name:'Research inspector tabs'});
  await inspector.getByRole('button',{name:'Results',exact:true}).click();
  const results = page.locator('#ac-workbench-slot');
  const read = r => results.getByRole('button',{name:'Read '+r.name+' · v1',exact:true}).click();
  const fallback = results.getByText('PDF preview unavailable. Save this edition to open the original file.', {exact:true});
  const rendered = results.locator('canvas[aria-label="Rendered manuscript page"]');
  const pdfCalls = () => calls.filter(([command])=>command==='native_publication_pdf').length;
  for (const invalid of ['wrong-project','wrong-digest']) {
    mode=invalid; await read(manuscript);
    await results.getByRole('alert').filter({hasText:'invalid edition receipt'}).waitFor();
    assert.equal(pdfCalls(),0);
  }
  for (const invalid of ['corrupt','rejected']) {
    mode=invalid; await read(manuscript); await fallback.waitFor();
    assert.equal(await rendered.count(),0);
  }
  mode='pending';
  const blocked = new Promise(resolve => {started=resolve;});
  await read(manuscript); await blocked;
  await read(note); release();
  await results.getByText(noteText,{exact:true}).waitFor();
  assert.equal(await rendered.count(),0);
  mode='valid'; await read(manuscript);
  await results.getByText('PDF page 1 of 3',{exact:true}).waitFor();
  assert.ok(requests.includes('/native-assets/pdfjs/pdf.worker.min.mjs'),'Loaded the actual PDF.js worker');
  const pixels = () => rendered.evaluate(canvas => {
    const pixels=canvas.getContext('2d').getImageData(0,0,canvas.width,canvas.height).data;
    let ink=0;
    for (let i=0; i<pixels.length; i+=4) if (pixels[i+3] && pixels[i]<128 && pixels[i+1]<128 && pixels[i+2]<128) ink++;
    return ink;
  });
  const first = await pixels(); assert.ok(first>1000,'Page one contains visible ink');
  const textCalls = calls.length;
  await results.getByRole('button',{name:'Read page text'}).click();
  const textPage = number => results.getByRole('region',{name:'Embedded text for PDF page '+number});
  await textPage(1).getByText('Page 1 text',{exact:true}).waitFor();
  assert.match(await textPage(1).locator('pre').textContent(), /Synthetic EMG calibration/);
  assert.match(await textPage(1).locator('pre').textContent(), /REJECTED/);
  if (process.env.ATHENA_PDF_TEXT_SCREENSHOT) {
    await page.getByRole('button',{name:'Expand inspector'}).click();
    await textPage(1).evaluate(node=>node.scrollIntoView({block:'center'}));
    await page.screenshot({path:process.env.ATHENA_PDF_TEXT_SCREENSHOT,animations:'disabled'});
    await page.getByRole('button',{name:'Restore inspector width'}).click();
  }
  assert.equal(calls.length, textCalls, 'Reading the displayed page reuses the verified local PDF bytes');
  await results.getByRole('button',{name:'Hide page text'}).click();
  assert.equal(await textPage(1).count(),0);
  // Start extraction and change the page before getPage's promise resumes.
  await results.getByRole('button',{name:'Read page text'}).evaluate(button => {
    button.click();
    [...button.parentElement.querySelectorAll('button')].find(next => next.textContent === 'Next PDF page').click();
  });
  await results.getByText('PDF page 2 of 3',{exact:true}).waitFor();
  assert.equal(await textPage(1).count(),0);
  const second = await pixels(); assert.ok(second>1000 && second!==first,'Page two has distinct rendered content');
  await results.getByRole('button',{name:'Read page text'}).click();
  await textPage(2).getByText('Page 2 text',{exact:true}).waitFor();
  assert.equal(await textPage(1).count(),0);
  await results.getByRole('button',{name:'Next PDF page'}).click();
  await results.getByText('PDF page 3 of 3',{exact:true}).waitFor();
  const third = await pixels(); assert.ok(third>1000 && third!==second);
  assert.equal(await textPage(2).count(),0);
  assert.equal(await results.getByRole('button',{name:'Read page text'}).getAttribute('aria-expanded'),'false');
  assert.equal(await results.getByRole('button',{name:'Next PDF page'}).isDisabled(),true);
  await results.getByRole('button',{name:'Previous PDF page'}).click();
  await results.getByText('PDF page 2 of 3',{exact:true}).waitFor();
  await results.getByRole('button',{name:'Previous PDF page'}).click();
  await results.getByText('PDF page 1 of 3',{exact:true}).waitFor();
  assert.equal(await pixels(),first);
  if (process.env.ATHENA_PDF_SCREENSHOT) {
    await page.getByRole('button',{name:'Expand inspector'}).click();
    await results.getByText('PDF page 1 of 3',{exact:true}).evaluate(node=>node.scrollIntoView({block:'start'}));
    await page.screenshot({path:process.env.ATHENA_PDF_SCREENSHOT,animations:'disabled'});
  }
  mode='pending';
  const pending = new Promise(resolve => {started=resolve;});
  await read(manuscript); await pending;
  await inspector.getByRole('button',{name:'Flow',exact:true}).click();
  release();
  await results.getByRole('heading',{name:'Run history'}).waitFor();
  assert.equal(await rendered.count(),0);
  assert.deepEqual(errors,[]);
  console.log(JSON.stringify({source:manuscript.name,sha256:manuscript.sha256,pages:3,pageInkPixels:[first,second,third],
    chromium:browser.version(),transport:'Controlled Tauri IPC; actual packaged PDF.js renderer and worker',checks:['pinned IPC','project/digest rejection','corrupt bytes','save fallback','selection cancellation','tab cancellation','three-page navigation','local page-scoped text and stale-text removal']}));
} finally {
  await browser?.close(); await new Promise(resolve => server.close(resolve));
}
