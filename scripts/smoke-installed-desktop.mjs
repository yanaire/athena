import assert from 'node:assert/strict';
import { execFile, spawn } from 'node:child_process';
import { existsSync } from 'node:fs';
import { mkdir, mkdtemp, realpath, rm } from 'node:fs/promises';
import { DatabaseSync } from 'node:sqlite';
import { tmpdir } from 'node:os';
import { basename, join, resolve } from 'node:path';
import { setTimeout as delay } from 'node:timers/promises';
import { promisify } from 'node:util';
import { captureInstalledWindow } from './capture-installed-window.mjs';
import { runNativeRestartPair, prepareRestartFixture, runWindowsNativeUi, verifyClosedDebugPort, webViewTestEnvironment } from './windows-native-ui-smoke.mjs';
import { isolatedRuntimeEnvironment, resolveDesktopPlatform } from './desktop-platform.mjs';

const exec = promisify(execFile);
const { platform, arch } = resolveDesktopPlatform();
const macOS = platform === 'darwin';
const [bundle, ...extra] = process.argv.slice(2);
const sampleIdle = extra.includes('--idle-rss') && macOS;
const nativeOnly = extra.includes('--native-only');
assert.ok(bundle && extra.length === Number(sampleIdle) + Number(nativeOnly),
  'Usage: node scripts/smoke-installed-desktop.mjs <installed bundle> [--native-only] [--idle-rss (macOS)]');
// Tauri rejects executable paths containing symlink components on macOS.
const installation = macOS ? await realpath(bundle) : bundle;
const application = resolve(installation, macOS ? 'Contents/MacOS/athena-desktop' : 'athena-desktop.exe');
assert.ok(existsSync(application), 'The installed desktop executable is missing.');

const powershell = command => exec('pwsh', ['-NoProfile', '-NonInteractive', '-Command', command], { timeout: 8000 });

async function verifyNativeProcessTree(pid) {
  let processes;
  if (macOS) {
    const { stdout } = await exec('/bin/ps', ['-axww', '-o', 'pid=,ppid=,comm='], { timeout: 8000 });
    processes = stdout.split('\n').map(line => line.trim().match(/^(\d+)\s+(\d+)\s+(.+)$/)).filter(Boolean)
      .map(([, id, parent, name]) => ({ id: Number(id), parent: Number(parent), name: basename(name) }));
  } else {
    const { stdout } = await powershell(`
      $processes = @(Get-CimInstance Win32_Process -Property ProcessId, ParentProcessId, Name -ErrorAction Stop |
        Select-Object @{n='id';e={$_.ProcessId}}, @{n='parent';e={$_.ParentProcessId}}, @{n='name';e={$_.Name}})
      ConvertTo-Json -InputObject $processes -Compress
    `);
    processes = JSON.parse(stdout);
  }
  const target = processes.find(process => process.id === pid);
  assert.equal(target?.name, macOS ? 'athena-desktop' : 'athena-desktop.exe', 'Expected the launched desktop process.');
  const subtree = [target];
  const seen = new Set([pid]);
  for (const parent of subtree) {
    for (const child of processes.filter(process => process.parent === parent.id && !seen.has(process.id))) {
      seen.add(child.id);
      subtree.push(child);
    }
  }
  for (const { name } of subtree) assert.doesNotMatch(name, /^(?:athena-node|node)(?:\.exe)?$/i);
  console.log(JSON.stringify({ nativeProcessTree: subtree }));
}

async function waitFor(check, milliseconds, description) {
  const deadline = performance.now() + milliseconds;
  do {
    const result = await check();
    if (result) return result;
    await delay(500);
  } while (performance.now() < deadline);
  throw new Error(`Timed out waiting for ${description}.`);
}

async function recordIdle(launch, pid) {
  if (!sampleIdle) return;
  await delay(8000);
  const samples = [];
  for (let index = 0; index < 5; index++) {
    const { stdout } = await exec('/bin/ps', ['-axo', 'pid=,ppid=,rss='], { timeout: 5000 });
    const rows = stdout.trim().split('\n').map(row => row.trim().split(/\s+/).map(Number));
    const byPid = new Map(rows.map(([child, parent, kib]) => [child, { parent, kib }]));
    assert.ok(byPid.has(pid), 'Installed app exited during the idle-memory sample.');
    let bytes = 0;
    let processes = 0;
    for (const [child, { kib }] of byPid) {
      let ancestor = child;
      while (ancestor !== pid && ancestor > 1) ancestor = byPid.get(ancestor)?.parent ?? 0;
      if (ancestor === pid) { bytes += kib * 1024; processes++; }
    }
    samples.push({ bytes, processes, root_bytes: byPid.get(pid).kib * 1024 });
    if (index < 4) await delay(500);
  }
  console.log(JSON.stringify({ metric: 'idle_process_tree_rss', engine: 'native', launch, samples }));
}

async function closeWindow(pid) {
  if (!macOS) {
    await powershell(`if (-not (Get-Process -Id ${pid} -ErrorAction Stop).CloseMainWindow()) { throw 'Could not close Athena desktop window.' }`);
    return;
  }
  await exec('/usr/bin/osascript', ['-l', 'JavaScript', '-e', `function run(args) {
    ObjC.import('AppKit');
    const app = $.NSRunningApplication.runningApplicationWithProcessIdentifier(Number(args[0]));
    if (!app.terminate) throw new Error('Could not quit Athena desktop.');
  }`, String(pid)], { timeout: 8000 });
}

async function verifyNativeLaunch(home, database, launch, endpoint, witness) {
  const profile = join(home, 'windows-native-webview-' + launch);
  let debugPort;
  let child;
  let stopped;
  let launchError;
  try {
    child = spawn(application, [], {
      cwd: home, stdio: ['ignore', 'ignore', 'inherit'],
      env: { ...isolatedRuntimeEnvironment(home), ...(!macOS && webViewTestEnvironment(profile)),
        ...(macOS && { TMPDIR: home, ATHENA_QA_VIEWPORT: '1340x900' }), ATHENA_NATIVE_DATA_DIR: database, ATHENA_OLLAMA_ENDPOINT: endpoint },
    });
    child.once('error', error => { launchError = error; });
    child.once('exit', (code, signal) => { stopped = { code, signal }; });
    await waitFor(() => {
      if (launchError) throw launchError;
      assert.ok(!stopped, 'Installed native host exited before model discovery.');
      return witness.models > 0;
    }, 45000, 'installed native WebView bootstrap and model catalog request');
    if (!macOS) {
      await runWindowsNativeUi({
        launch, profile, pid: child.pid, powershell, waitFor, provider: witness,
        evidence: process.env.ATHENA_RELEASE_EVIDENCE, onPort: port => { debugPort = port; },
      });
    }
    if (launch === 2 && process.env.ATHENA_RELEASE_EVIDENCE) {
      await captureInstalledWindow(child.pid, process.env.ATHENA_RELEASE_EVIDENCE);
    }
    await verifyNativeProcessTree(child.pid);
    await recordIdle(launch, child.pid);
    await closeWindow(child.pid);
    assert.deepEqual(await waitFor(() => stopped, 18000, 'native host shutdown'), { code: 0, signal: null });
    if (!macOS) {
      assert.equal(witness.chatRequests, launch === 1 ? 2 : 0, 'Unexpected inference requests during this native launch.');
      if (launch === 1) await prepareRestartFixture(database);
    }
    console.log(JSON.stringify({nativeLaunch:launch, providerOrigin:endpoint, providerRequests:witness}));
    const store = new DatabaseSync(join(database, 'athena-core.sqlite'), { readOnly: true });
    try {
      assert.equal(store.prepare('PRAGMA quick_check').get().quick_check, 'ok');
      assert.equal(store.prepare("SELECT count(*) AS n FROM sqlite_schema WHERE type='table' AND name IN ('desktop_projects','desktop_sessions')").get().n, 2);
    } finally { store.close(); }
  } finally {
    if (child?.pid && !stopped) {
      if (macOS) child.kill('SIGKILL');
      else await exec('taskkill.exe', ['/PID', String(child.pid), '/T', '/F'], { timeout: 8000 }).catch(error => {
        if (!stopped) throw error;
      });
      await waitFor(() => stopped, 10000, 'isolated native host termination');
    }
    if (debugPort) await verifyClosedDebugPort(debugPort);
  }
}

const home = await mkdtemp(join(await realpath(tmpdir()), 'athena-installed-smoke-'));

try {
  await mkdir(join(home, 'Downloads'));
  const nativeData = join(home, 'native workspace');
  if (macOS) await mkdir(nativeData, {mode:0o700});
  await runNativeRestartPair((launch, endpoint, witness) =>
    verifyNativeLaunch(home, nativeData, launch, endpoint, witness));
  console.log(`Installed native WebView negotiated its Rust host, queried a loopback catalog, reopened its private SQLite database and quit cleanly twice (${platform} ${arch}).`);
} finally {
  await rm(home, { recursive: true, force: true, maxRetries: 5, retryDelay: 200 });
}
