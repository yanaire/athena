import assert from 'node:assert/strict';
import { spawn } from 'node:child_process';
import { existsSync, mkdtempSync, readFileSync, realpathSync, rmSync, writeFileSync } from 'node:fs';
import { createRequire } from 'node:module';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { createInterface } from 'node:readline';
import { setTimeout as delay } from 'node:timers/promises';
import { test } from 'node:test';
import { fileURLToPath } from 'node:url';

const bridgeScript = fileURLToPath(new URL('../scripts/pty-terminal-bridge.py', import.meta.url));
const unix = { skip: process.platform === 'win32' && 'The Python PTY bridge requires Unix', timeout: 10_000 };
const ui = new URL('../athena-backend-handoff/athena-codex-ui/', import.meta.url);
const qaRequire = createRequire(new URL('qa/package.json', ui));
const csp = JSON.parse(readFileSync(new URL('../src-tauri/tauri.conf.json', import.meta.url), 'utf8')).app.security.csp;

function projectFolder(t) {
  const directory = realpathSync(mkdtempSync(join(tmpdir(), 'athena pty-')));
  t.after(() => rmSync(directory, { recursive: true, force: true }));
  return directory;
}

async function until(read, description) {
  const deadline = Date.now() + 4_000;
  do {
    const value = read();
    if (value) return value;
    await delay(15);
  } while (Date.now() < deadline);
  assert.fail(`Timed out waiting for ${description}`);
}

function launchBridge(t, cwd, cols = 83, rows = 25, onEvent = () => {}, shell = '/bin/bash') {
  const child = spawn('python3', [bridgeScript, '--cwd', cwd, '--cols', String(cols), '--rows', String(rows)], {
    env: { ...process.env, HOME: cwd, ZDOTDIR: cwd, SHELL: shell, PS1: 'fixture> ', PROMPT_COMMAND: '' },
  });
  const events = [];
  let output = '';
  let stderr = '';
  let failure;
  const finished = new Promise(resolve => child.once('close', (code, signal) => resolve({ code, signal })));

  child.stderr.setEncoding('utf8').on('data', chunk => { stderr += chunk; });
  child.on('error', error => { failure = error; });
  child.stdin.on('error', error => { failure = error; });
  createInterface({ input: child.stdout }).on('line', line => {
    const event = JSON.parse(line);
    events.push(event);
    if (event.type === 'output') output += event.data;
    onEvent(event);
  });
  t.after(async () => {
    child.stdin.end();
    const timer = setTimeout(() => child.kill('SIGKILL'), 1_000);
    await finished;
    clearTimeout(timer);
  });

  function check(read) {
    if (failure) throw failure;
    return read();
  }

  return {
    finished,
    send(command) { child.stdin.write(JSON.stringify(command) + '\n'); },
    write(data) { this.send({ type: 'write', data }); },
    event(type) { return until(() => check(() => events.find(event => event.type === type)), `PTY ${type} event`); },
    async expectOutput(pattern) {
      try {
        return await until(() => check(() => output.match(pattern)), pattern);
      } catch (error) {
        throw new Error(`${error.message}\nPTY output: ${JSON.stringify(output)}\nPTY stderr: ${stderr}`, { cause: error });
      }
    },
  };
}

function processExited(pid) {
  try {
    process.kill(pid, 0);
    return false;
  } catch (error) {
    if (error.code !== 'ESRCH') throw error;
    return true;
  }
}

async function startForeground(pty, ignoreHangup = false) {
  const handler = ignoreHangup ? 'import signal; signal.signal(signal.SIGHUP, signal.SIG_IGN); ' : '';
  pty.write(`python3 -c '${handler}import os,time; print("FOREGROUND=%d:%d" % (os.getpid(), os.getpgrp()), flush=True); time.sleep(60)'\r`);
  const [, pid, group] = await pty.expectOutput(/\nFOREGROUND=(\d+):(\d+)\r?\n/);
  return { pid: Number(pid), group: Number(group) };
}

test('bridge attaches all shell streams to a real TTY and advertises 256 colors', unix, async t => {
  const pty = launchBridge(t, projectFolder(t));
  pty.write('[ -t 0 ] && [ -t 1 ] && [ -t 2 ] && printf "TTY=%s\\n" "$TERM"\r');
  await pty.expectOutput(/\nTTY=xterm-256color\r?\n/);
});

test('bridge round-trips shell commands and Unicode output', unix, async t => {
  const pty = launchBridge(t, projectFolder(t));
  pty.write("printf 'ROUNDTRIP=%s\\n' '서울 Ω'\r");
  await pty.expectOutput(/\nROUNDTRIP=서울 Ω\r?\n/);
});

test('bridge starts in the requested project folder, including spaces', unix, async t => {
  const cwd = projectFolder(t);
  const pty = launchBridge(t, cwd);
  assert.equal((await pty.event('ready')).cwd, cwd);
  pty.write("printf 'CWD=%s\\n' \"$(pwd -P)\"\r");
  assert.equal((await pty.expectOutput(/\nCWD=(.+?)\r?\n/))[1], cwd);
});

test('bridge applies initial dimensions and reports the resized kernel window size', unix, async t => {
  const pty = launchBridge(t, projectFolder(t));
  pty.write('stty size\r');
  await pty.expectOutput(/\n25 83\r?\n/);
  pty.send({ type: 'resize', cols: 109, rows: 37 });
  pty.write('stty size\r');
  await pty.expectOutput(/\n37 109\r?\n/);
});

test('bridge rejects invalid window dimensions without stopping the shell', unix, async t => {
  const pty = launchBridge(t, projectFolder(t));
  await pty.event('ready');
  pty.send({ type: 'resize', cols: 0, rows: 30 });
  assert.match((await pty.event('error')).message, /dimensions/i);
  pty.write('stty size\r');
  await pty.expectOutput(/\n25 83\r?\n/);
});

test('bridge delivers SIGINT to a foreground program and leaves the shell interactive', unix, async t => {
  const pty = launchBridge(t, projectFolder(t));
  const { pid: foregroundPid } = await startForeground(pty);
  pty.send({ type: 'signal', sig: 'SIGINT' });
  await until(() => processExited(foregroundPid), 'foreground program to exit');
  pty.write('printf "INTERRUPTED=%s\\n" "$?"\r');
  await pty.expectOutput(/\nINTERRUPTED=130\r?\n/);
});

test('bridge drains the final shell output and reports its exit status', unix, async t => {
  const pty = launchBridge(t, projectFolder(t));
  pty.write('printf "FINAL=%s\\n" "finished"; exit 17\r');
  assert.equal((await pty.event('exit')).code, 17);
  await pty.expectOutput(/\nFINAL=finished\r?\n/);
  assert.deepEqual(await pty.finished, { code: 0, signal: null });
});

test('bridge close reaps the shell and terminates its foreground program', unix, async t => {
  const pty = launchBridge(t, projectFolder(t));
  pty.write('printf "SHELL_PID=%s\\n" "$$"\r');
  const shellPid = Number((await pty.expectOutput(/\nSHELL_PID=(\d+)\r?\n/))[1]);
  const { pid: foregroundPid } = await startForeground(pty);
  pty.send({ type: 'close' });
  await pty.event('exit');
  assert.deepEqual(await pty.finished, { code: 0, signal: null });
  await until(() => processExited(shellPid) && processExited(foregroundPid), 'shell and foreground program to exit');
});

test('bridge close terminates a separate foreground group that ignores SIGHUP', unix, async t => {
  const pty = launchBridge(t, projectFolder(t));
  pty.write('printf "SHELL_PID=%s\\n" "$$"\r');
  const shellPid = Number((await pty.expectOutput(/\nSHELL_PID=(\d+)\r?\n/))[1]);
  const { pid, group } = await startForeground(pty, true);
  let terminated = false;
  t.after(() => {
    if (!terminated && !processExited(pid)) process.kill(pid, 'SIGKILL');
  });
  assert.equal(pid, group);
  assert.notEqual(group, shellPid);
  pty.send({ type: 'close' });
  await pty.event('exit');
  assert.deepEqual(await pty.finished, { code: 0, signal: null });
  await until(() => processExited(pid), 'SIGHUP-ignoring foreground program to exit');
  terminated = true;
});

let chromium;
try {
  ({ chromium } = qaRequire('playwright'));
} catch (error) {
  if (error.code !== 'MODULE_NOT_FOUND') throw error;
}
const chromiumPath = process.env.ATHENA_TEST_CHROMIUM;
const browserTest = {
  skip: (!chromium || !existsSync(chromiumPath || chromium.executablePath())) && 'Install QA Playwright and Chromium',
  timeout: 15_000,
};

async function browserTerminal(t, { cwd = '/project with spaces', invoke, workbench = false } = {}) {
  const browser = await chromium.launch({
    executablePath: chromiumPath,
    args: process.platform === 'darwin' ? ['--single-process'] : [],
  });
  t.after(() => browser.close());
  const page = await browser.newPage();
  page.setDefaultTimeout(3_000);
  const errors = [];
  page.on('pageerror', error => errors.push(error.message));
  t.after(() => assert.deepEqual(errors, []));
  const emit = (event, payload) => page.evaluate(async ({ event, payload }) => {
    window.terminalFixture.emit(event, payload);
    await new Promise(requestAnimationFrame);
  }, { event, payload });
  if (invoke) await page.exposeFunction('invokePty', (command, args) => invoke(command, args, emit));
  await page.addInitScript(({ cwd, external, workbench }) => {
    let nextId = 0;
    const calls = [], listeners = new Map(), unsubscribed = [], violations = [];
    document.addEventListener('securitypolicyviolation', event => violations.push(event.blockedURI));
    const listen = async (event, receive) => {
      listeners.set(event, receive);
      return () => { listeners.delete(event); unsubscribed.push(event); };
    };
    const invoke = async (command, args) => {
      calls.push({ command, args });
      if (external) return window.invokePty(command, args);
      if (command === 'pty_spawn') return { sessionId: `fixture-${++nextId}`, cwd: args.cwd || cwd, shell: '/bin/zsh' };
    };
    window.terminalFixture = {
      calls, unsubscribed, violations,
      emit(event, payload) { listeners.get(event)?.({ payload }); },
    };
    window.__TAURI__ = { core: { invoke }, event: { listen } };
    window.fixtureWorkspace = {
      cwd: workbench ? null : cwd, projectId: 'project-a', sessionId: 'chat-a',
      projects: [{ id: 'project-b', folder: { path: '/project b' } }, { id: 'project-a', folder: { path: cwd } }],
    };
    window.AthenaApp = { getState: () => ({ workspace: window.fixtureWorkspace }) };
  }, { cwd, external: Boolean(invoke), workbench });
  const origin = 'http://tauri.localhost';
  const assets = new Map();
  for (const module of workbench ? ['side-view-workbench', 'real-pty-terminal'] : ['real-pty-terminal']) {
    assets.set(`/${module}.css`, ['text/css', readFileSync(new URL(`ui/${module}.css`, ui), 'utf8')]);
    assets.set(`/${module}.js`, ['text/javascript', readFileSync(new URL(`ui/${module}.js`, ui), 'utf8')]);
  }
  const assetTags = [...assets].map(([path, [type]]) => type === 'text/css' ? `<link rel="stylesheet" href="${path}">` : `<script src="${path}" defer></script>`);
  assets.set('/native.html', ['text/html', `<!doctype html>${assetTags.join('')}<main id="${workbench ? 'athena-codex' : 'terminal'}" style="width: 760px; height: 430px"></main>`]);
  await page.route(`${origin}/**`, route => {
    const asset = assets.get(new URL(route.request().url()).pathname);
    return asset ? route.fulfill({ contentType: asset[0], body: asset[1], headers: { 'content-security-policy': csp } }) : route.abort();
  });
  await page.goto(`${origin}/native.html`);
  await page.evaluate(({ cwd, workbench }) => {
    window.terminal = window.AthenaPtyTerminal;
    if (workbench) window.dispatchEvent(new CustomEvent('athena:open-side-view', { detail: { tab: 'terminal' } }));
    else window.terminal.mount(document.querySelector('#terminal'), { cwd });
  }, { cwd, workbench });
  const input = page.getByRole('textbox', { name: 'Terminal input' });
  const screen = page.locator('.apt-screen');
  const calls = (command) => page.evaluate(command => window.terminalFixture.calls.filter(call => call.command === command).map(call => call.args), command);
  const output = (data, sessionId = 'fixture-1') => emit('athena:pty-output', { sessionId, data });
  await page.waitForFunction(() => document.querySelector('textarea[aria-label="Terminal input"]:enabled'));
  return { page, input, screen, calls, emit, output };
}

test('terminal renders basic and 256-color ANSI escapes across native event chunks', browserTest, async t => {
  const { screen, output } = await browserTerminal(t);
  await output('\x1b[31mBASIC\x1b[0m \x1b[');
  await output('38;5;');
  await output('196mINDEXED\x1b[0m NORMAL');
  const foreground = (text) => screen.getByText(text, { exact: true }).evaluate(el => getComputedStyle(el).color);
  assert.equal(await foreground('BASIC'), 'rgb(205, 49, 49)');
  assert.equal(await foreground('INDEXED'), 'rgb(255, 0, 0)');
  assert.equal(await foreground('NORMAL'), await screen.evaluate(el => getComputedStyle(el).color));
  assert.match(await screen.textContent(), /^BASIC INDEXED NORMAL\s*$/);
});

test('terminal output renders markup literally and discards OSC control strings', browserTest, async t => {
  const { page, screen, output } = await browserTerminal(t);
  const literal = '<img src=x onerror="window.testInjected=true">';
  await output('\x1b]0;hidden title\x07' + literal);
  assert.equal((await screen.textContent()).trim(), literal);
  assert.equal(await screen.locator('img, script, a').count(), 0);
  assert.equal(await page.evaluate(() => window.testInjected), undefined);
});

test('bright colors and text attributes reset independently under desktop CSP', browserTest, async t => {
  const { page, screen, output } = await browserTerminal(t);
  await output('\x1b[1;2;4;94;48;5;240mStyled\x1b[22;24;39;49mPlain');
  const style = text => screen.getByText(text, { exact: true }).evaluate(el => {
    const s = getComputedStyle(el);
    return [s.color, s.backgroundColor, s.fontWeight, s.opacity, s.textDecorationLine];
  });
  assert.deepEqual(await style('Styled'), ['rgb(118, 168, 255)', 'rgb(88, 88, 88)', '700', '0.67', 'underline']);
  assert.deepEqual(await style('Plain'), ['rgb(229, 229, 229)', 'rgba(0, 0, 0, 0)', '400', '1', 'none']);
  assert.deepEqual(await page.evaluate(() => window.terminalFixture.violations), []);
});

test('cursor movement and erase update existing lines and cursor visibility', browserTest, async t => {
  const { screen, output } = await browserTerminal(t);
  const lines = screen.locator('.apt-line');
  await output('alpha\r\nsecond\x1b[1A\x1b[3GZ\x1b[K');
  assert.deepEqual((await lines.allTextContents()).map(line => line.trimEnd()), ['alZ', 'second']);
  assert.equal(await lines.nth(0).locator('.apt-cursor').count(), 1);
  assert.equal(await lines.nth(1).locator('.apt-cursor').count(), 0);
  await output('\x1b[?25l');
  assert.equal(await screen.locator('.apt-cursor').count(), 0);
  await output('\x1b[?25h');
  assert.equal(await lines.nth(0).locator('.apt-cursor').count(), 1);
});

test('keyboard and interrupt button forward terminal bytes without local echo', browserTest, async t => {
  const { page, input, screen, calls } = await browserTerminal(t);
  await input.focus();
  await page.keyboard.insertText('서울');
  await input.press('ArrowLeft');
  await input.press('Backspace');
  await input.press('Tab');
  await input.press('Enter');
  await input.press('Control+c');
  await page.getByRole('button', { name: 'Ctrl+C', exact: true }).click();
  assert.deepEqual(await calls('pty_write'), ['서울', '\x1b[D', '\x7f', '\t', '\r', '\x03', '\x03']
    .map(data => ({ sessionId: 'fixture-1', data })));
  assert.equal((await screen.textContent()).trim(), '');
});

test('terminal accepts multiline paste and honors bracketed-paste mode', browserTest, async t => {
  const { input, calls, output } = await browserTerminal(t);
  const paste = (text) => input.evaluate((el, text) => {
    const clipboardData = new DataTransfer();
    clipboardData.setData('text/plain', text);
    el.dispatchEvent(new ClipboardEvent('paste', { clipboardData, bubbles: true, cancelable: true }));
  }, text);
  await paste('one\r\ntwo');
  await output('\x1b[?2004h');
  await paste('three\r\nfour');
  assert.deepEqual((await calls('pty_write')).map(call => call.data), ['one\rtwo', '\x1b[200~three\nfour\x1b[201~']);
});

test('new tabs route input and native output independently', browserTest, async t => {
  const { page, input, screen, calls, output } = await browserTerminal(t);
  const first = page.getByRole('tab', { name: 'zsh 1' });
  const secondId = await page.evaluate(() => window.terminal.createTab('/other project'));
  assert.equal(secondId, 'fixture-2');
  assert.equal((await calls('pty_spawn'))[1].cwd, '/other project');
  await output('ORIGINAL SESSION', 'fixture-1');
  await output('SECOND SESSION', secondId);
  assert.equal((await screen.textContent()).trim(), 'SECOND SESSION');
  await input.press('Enter');
  await first.click();
  assert.equal((await screen.textContent()).trim(), 'ORIGINAL SESSION');
  await input.press('Enter');
  assert.deepEqual((await calls('pty_write')).map(call => call.sessionId), [secondId, 'fixture-1']);
});

test('viewport changes send new terminal columns and rows to the active session', browserTest, async t => {
  const { page, calls } = await browserTerminal(t);
  const [initial] = await calls('pty_spawn');
  assert.ok(initial.cols > 0 && initial.rows > 0);
  await page.locator('#terminal').evaluate(el => { el.style.width = '400px'; el.style.height = '280px'; });
  const afterResize = await page.waitForFunction(({ cols, rows }) => window.terminalFixture.calls.find(({ command, args }) =>
    command === 'pty_resize' && args.cols < cols && args.rows < rows), initial);
  const { args } = await afterResize.jsonValue();
  assert.equal(args.sessionId, 'fixture-1');
  assert.ok(args.cols > 0 && args.rows > 0);
});

test('closing a tab kills its session and late events cannot alter the remaining tab', browserTest, async t => {
  const { page, screen, calls, output, emit } = await browserTerminal(t);
  const secondId = await page.evaluate(() => window.terminal.createTab());
  await output('SECOND STAYS', secondId);
  await page.evaluate(() => window.terminal.closeTab('fixture-1'));
  assert.deepEqual(await calls('pty_kill'), [{ sessionId: 'fixture-1' }]);
  await output('STALE OUTPUT', 'fixture-1');
  await emit('athena:pty-exit', { sessionId: 'fixture-1', code: 35 });
  assert.equal(await page.getByRole('tab').count(), 1);
  assert.equal((await screen.textContent()).trim(), 'SECOND STAYS');
});

test('native exit freezes its transcript and page teardown closes live sessions and unlistens', browserTest, async t => {
  const { page, input, screen, calls, output, emit } = await browserTerminal(t);
  await output('FINAL TRANSCRIPT');
  await emit('athena:pty-exit', { sessionId: 'fixture-1', code: 17 });
  assert.equal(await input.isDisabled(), true);
  assert.match(await page.locator('.apt-status').textContent(), /exited.*17/i);
  await output('LATE OUTPUT');
  assert.equal((await screen.textContent()).trim(), 'FINAL TRANSCRIPT');

  const secondId = await page.evaluate(() => window.terminal.createTab());
  await page.evaluate(() => window.dispatchEvent(new PageTransitionEvent('pagehide', { persisted: false })));
  assert.deepEqual(await calls('pty_kill'), [{ sessionId: secondId }]);
  assert.deepEqual(await page.evaluate(() => window.terminalFixture.unsubscribed), ['athena:pty-output', 'athena:pty-exit']);
  assert.equal(await screen.count(), 0);
});

test('read-only agent entries stay separate from shell output and input', browserTest, async t => {
  const { page, screen, calls, output } = await browserTerminal(t);
  await output('PTY STREAM');
  await page.evaluate(() => window.terminal.appendAgentOutput({ text: '<strong>AGENT STREAM</strong>', command: 'fixture tool' }));
  const agent = page.locator('.apt-agent');
  assert.match(await agent.textContent(), /AGENT STREAM/);
  assert.equal(await agent.locator('strong, textarea, input, [contenteditable="true"]').count(), 0);
  assert.equal((await screen.textContent()).trim(), 'PTY STREAM');
  assert.deepEqual(await calls('pty_write'), []);
});

test('workbench Terminal opens the PTY under the desktop CSP and keeps workspace scopes separate', browserTest, async t => {
  const { page, screen, calls, output } = await browserTerminal(t, { workbench: true });
  assert.equal((await calls('pty_spawn'))[0].cwd, '/project with spaces');
  await output('PROJECT A TERMINAL');
  await page.evaluate(() => {
    window.terminal.appendAgentOutput({ projectId: 'project-a', sessionId: 'chat-a', text: 'PROJECT A AGENT' });
  });
  await page.locator('#sv-log').getByText('PROJECT A AGENT').waitFor();
  assert.equal((await screen.textContent()).trim(), 'PROJECT A TERMINAL');
  await page.evaluate(() => {
    Object.assign(window.fixtureWorkspace, { projectId: 'project-b', sessionId: 'chat-b' });
    document.querySelector('#athena-codex').dataset.projectId = 'project-b';
  });
  await page.getByRole('tab', { name: 'zsh 2' }).waitFor();
  assert.equal((await calls('pty_spawn'))[1].cwd, '/project b');
  await output('PROJECT B TERMINAL', 'fixture-2');
  await output('OLD TERMINAL', 'fixture-1');
  assert.equal((await screen.textContent()).trim(), 'PROJECT B TERMINAL');
  assert.doesNotMatch(await page.locator('#sv-log').textContent(), /PROJECT A AGENT/);
  assert.deepEqual(await page.evaluate(() => window.terminalFixture.violations), []);
});

test('open workbench updates a streamed agent tool snapshot in place during same-scope renders', browserTest, async t => {
  const { page, screen, calls, output } = await browserTerminal(t, { workbench: true });
  await output('SHELL STREAM');
  const agent = page.getByRole('log', { name: 'Agent output', exact: true });
  const stream = (output) => page.evaluate(output => {
    window.fixtureWorkspace.tools = [
      { id: 'tool-a', projectId: 'project-a', sessionId: 'chat-a', name: 'bash', command: 'fixture command', output },
      { id: 'tool-b', projectId: 'project-a', sessionId: 'chat-b', name: 'bash', output: 'OTHER CHAT' },
    ];
    document.querySelector('#athena-codex').dataset.sessionBound = 'true';
  }, output);
  await stream('FIRST SNAPSHOT');
  await agent.getByText(/FIRST SNAPSHOT/).waitFor();
  await stream('SECOND SNAPSHOT');
  await agent.getByText(/SECOND SNAPSHOT/).waitFor();
  assert.doesNotMatch(await agent.textContent(), /FIRST SNAPSHOT|OTHER CHAT/);
  assert.equal((await screen.textContent()).trim(), 'SHELL STREAM');
  assert.equal((await calls('pty_spawn')).length, 1);
});

test('Escape reaches the shell editor and Clear leaves paste mode intact', browserTest, async t => {
  const { page, input, screen, calls, output } = await browserTerminal(t, { workbench: true });
  await input.press('Escape');
  assert.equal(await page.locator('#athena-side-view').getAttribute('data-open'), 'true');
  await output('\x1b[?2004hprior output');
  await page.getByRole('button', { name: 'Clear', exact: true }).click();
  await page.waitForFunction(() => !document.querySelector('.apt-screen').textContent.trim());
  await input.evaluate(el => {
    const clipboardData = new DataTransfer();
    clipboardData.setData('text/plain', 'draft');
    el.dispatchEvent(new ClipboardEvent('paste', { clipboardData, bubbles: true, cancelable: true }));
  });
  assert.deepEqual((await calls('pty_write')).map(call => call.data), ['\x1b', '\x1b[200~draft\x1b[201~']);
  assert.equal((await screen.textContent()).trim(), '');
});

for (const shell of ['/bin/bash', '/bin/zsh']) {
  test(`browser edits, executes and clears a command, then sends EOF to real ${shell}`, {
    ...browserTest, skip: browserTest.skip || unix.skip || !existsSync(shell),
  }, async t => {
    const cwd = projectFolder(t);
    if (shell === '/bin/zsh') writeFileSync(join(cwd, '.zshrc'), "PS1='fixture> '\nbindkey -e\n");
    let pty;
    let forwarding = Promise.resolve();
    const { page, input, screen } = await browserTerminal(t, {
      cwd,
      async invoke(command, args, emit) {
        switch (command) {
          case 'pty_spawn': {
            pty = launchBridge(t, args.cwd, args.cols, args.rows, ({ type, ...fields }) => {
              if (type === 'output' || type === 'exit') {
                forwarding = forwarding.then(() => emit(`athena:pty-${type}`, { sessionId: 'real-session', ...fields }));
              }
            }, shell);
            const ready = await pty.event('ready');
            await pty.expectOutput(/fixture> /);
            await forwarding;
            return { sessionId: 'real-session', cwd: ready.cwd, shell: ready.shell };
          }
          case 'pty_write': pty.write(args.data); break;
          case 'pty_resize': pty.send({ type: 'resize', cols: args.cols, rows: args.rows }); break;
          case 'pty_kill': pty.send({ type: 'close' }); break;
        }
      },
    });
    await screen.getByText('fixture>', { exact: true }).waitFor();
    await input.focus();
    await page.keyboard.insertText("printf 'BROWXER_%s\\n' \"$(pwd -P)\"");
    // Use the actual line editor to repair X to S before executing.
    await input.press('Control+a');
    for (const _ of "printf 'BROWX") await input.press('ArrowRight');
    await input.press('Backspace');
    await page.keyboard.insertText('S');
    await input.press('Enter');
    await screen.getByText('BROWSER_' + cwd, { exact: true }).waitFor();
    await input.press('Control+l');
    await page.waitForFunction(() => !document.querySelector('.apt-screen').textContent.includes('BROWSER_'));
    await input.press('Control+d');
    await page.getByText('Shell exited (0).', { exact: true }).waitFor();
    assert.deepEqual(await pty.finished, { code: 0, signal: null });
    await forwarding;
  });
}
