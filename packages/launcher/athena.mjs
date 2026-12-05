#!/usr/bin/env node
import { spawnSync } from 'node:child_process';
import { createHash } from 'node:crypto';
import { createReadStream, createWriteStream } from 'node:fs';
import { mkdir, mkdtemp, readFile, rename, rm, rmdir, stat, writeFile } from 'node:fs/promises';
import { dirname, join } from 'node:path';
import { createInterface } from 'node:readline/promises';
import { Readable, Transform } from 'node:stream';
import { pipeline } from 'node:stream/promises';
import { applicationExists, directories, existingApplication, exists, installMac, installWindows,
  launch, mac, platformKey, platformPrerequisite, releaseBase, sameLocation, supported, uninstallWindows,
  verifyMacBundle, windowsInstallerPending, windowsRegistrations } from './platform.mjs';

const { version } = JSON.parse(await readFile(new URL('./package.json', import.meta.url), 'utf8'));
const usage = 'Usage: athena [setup | doctor | update [--version X.Y.Z] | --version | plugins list --db PATH --project ID | uninstall]';
const numericVersion = /^(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)$/;
const validDigest = digest => typeof digest === 'string' && /^[a-f0-9]{64}$/.test(digest);
const windowsRecoveryRequired = 'ATHENA_RECOVERY_REQUIRED';
const target = platformKey();
const platform = supported[target];

async function confirm(prompt) {
  if (!process.stdin.isTTY || !process.stdout.isTTY) throw new Error('Run the launcher in an interactive terminal to confirm this action.');
  const terminal = createInterface({ input: process.stdin, output: process.stdout });
  try { return /^y(es)?$/i.test((await terminal.question(prompt + ' [y/N] ')).trim()); }
  finally { terminal.close(); }
}

function asset(manifest, requested) {
  const installer = manifest?.installers?.[platform.key];
  if (manifest?.schemaVersion !== 1 || manifest.version !== requested || manifest.tag !== 'v' + requested
    || !/^[a-f0-9]{40}$/.test(manifest.sourceCommit) || installer?.filename !== platform.filename
    || installer.target !== platform.target
    || !validDigest(installer.sha256) || !Number.isSafeInteger(installer.bytes)
    || installer.bytes <= 0 || installer.bytes > 2_000_000_000) {
    throw new Error('The release manifest cannot verify this platform and version.');
  }
  return installer;
}

async function fetchRelease(url, timeout) {
  const response = await fetch(url, { signal: AbortSignal.timeout(timeout) });
  if (!response.ok) throw new Error(`Release download returned HTTP ${response.status}. Check the current desktop release status.`);
  return response;
}

async function downloadVerified(url, destination, installer) {
  const response = await fetchRelease(url, 300_000);
  const hash = createHash('sha256');
  let bytes = 0;
  const check = new Transform({
    transform(chunk, _, callback) {
      bytes += chunk.length;
      if (bytes > installer.bytes) return callback(new Error('Installer exceeds its recorded size.'));
      hash.update(chunk);
      callback(null, chunk);
    },
  });
  await pipeline(Readable.fromWeb(response.body), check, createWriteStream(destination, { flags: 'wx', mode: 0o600 }));
  if (bytes !== installer.bytes || hash.digest('hex') !== installer.sha256) {
    throw new Error('Installer size or SHA-256 does not match the release manifest.');
  }
}

async function lock(paths, action) {
  await mkdir(paths.root, { recursive: true, mode: 0o700 });
  const lockPath = join(paths.root, 'operation.lock');
  try { await mkdir(lockPath); }
  catch (error) {
    if (error.code === 'EEXIST') throw new Error(`Another launcher operation may be active or require recovery: ${lockPath}`);
    throw error;
  }
  let releaseLock = true;
  try { return await action(); }
  catch (error) {
    if (error.code !== windowsInstallerPending && error.code !== windowsRecoveryRequired) throw error;
    releaseLock = false;
    throw new Error(`${error.message} Leave the operation lock in place at ${lockPath}. After all installer processes exit, repair Athena using a trusted installer before clearing the lock.`);
  } finally {
    if (releaseLock) await rmdir(lockPath);
  }
}

async function readState(paths) {
  try {
    const state = JSON.parse(await readFile(join(paths.root, 'installation.json'), 'utf8'));
    const versions = state?.knownVersions;
    if (typeof state?.version !== 'string' || !numericVersion.test(state.version) || !validDigest(state.sha256)
      || (state.cdhash !== undefined && (typeof state.cdhash !== 'string' || !/^[a-f0-9]{40}$/.test(state.cdhash)))
      || (versions !== undefined && (!versions || typeof versions !== 'object' || Array.isArray(versions)
        || Object.entries(versions).some(([key, digest]) => !numericVersion.test(key) || !validDigest(digest))
        || versions[state.version] !== state.sha256))) {
      throw new Error('Launcher installation record is invalid.');
    }
    return { ...state, knownVersions: versions ?? { [state.version]: state.sha256 } };
  } catch (error) {
    if (error.code !== 'ENOENT') throw error;
  }
}

const macBundle = (paths, selected) => join(paths.root, 'versions', selected, 'Athena.app');
const cachedInstaller = (paths, selected) => join(paths.root, 'versions', selected, platform.filename);
const managedPath = (paths, state) => mac ? macBundle(paths, state.version) : paths.application;

async function sha256(path) {
  const hash = createHash('sha256');
  for await (const chunk of createReadStream(path)) hash.update(chunk);
  return hash.digest('hex');
}

async function hasManaged(paths, state) {
  if (!state || !await applicationExists(managedPath(paths, state))) return false;
  if (mac) {
    const cdhash = await verifyMacBundle(managedPath(paths, state));
    return state.cdhash === undefined || cdhash === state.cdhash;
  }
  const entries = await windowsRegistrations(paths);
  return entries.length > 0 && entries.every(entry => entry.hive === 'CurrentUser'
    && sameLocation(entry.path, paths.application) && entry.version === state.version);
}

async function commitMacUpdate(staged, destination, commitState) {
  await mkdir(dirname(destination), { recursive: true });
  const backup = await exists(destination) ? await mkdtemp(join(dirname(destination), 'previous-')) : undefined;
  const prior = backup && join(backup, 'Athena.app');
  let installed = false;
  try {
    if (prior) await rename(destination, prior);
    await rename(staged, destination);
    installed = true;
    await commitState();
  } catch (error) {
    if (installed) await rename(destination, staged);
    if (prior && await exists(prior)) await rename(prior, destination);
    throw error;
  } finally {
    // Leave the backup available if restoring it also failed.
    if (backup && !await exists(prior)) await rm(backup, { recursive: true, force: true });
  }
  if (backup) await rm(backup, { recursive: true, force: true });
}

async function commitWindowsUpdate(paths, installer, selected, previous, commitState) {
  const cached = cachedInstaller(paths, selected);
  await mkdir(dirname(cached), { recursive: true });
  await rename(installer, cached);
  let started = false;
  try {
    await installWindows(paths, cached, selected, previous?.version, () => { started = true; });
    await commitState();
  } catch (error) {
    if (!started || error.code === windowsInstallerPending) throw error;
    try {
      if (previous) {
        const prior = cachedInstaller(paths, previous.version);
        if (await sha256(prior) !== previous.sha256) throw new Error('Cached rollback installer SHA-256 does not match.');
        await installWindows(paths, prior, previous.version, selected);
      } else {
        if ((await windowsRegistrations(paths)).length) await uninstallWindows(paths, selected);
        await rm(paths.application, { recursive: true, force: true });
      }
    } catch (rollbackError) {
      if (rollbackError.code === windowsInstallerPending) throw rollbackError;
      throw Object.assign(new Error(`Install failed (${error.message}). Rollback also failed (${rollbackError.message}).`),
        { code: windowsRecoveryRequired });
    }
    throw new Error(previous ? `Install failed and Athena ${previous.version} was restored: ${error.message}`
      : `Install failed and its files were removed: ${error.message}`);
  }
}

async function setup(paths, selected, updating) {
  const previous = await readState(paths);
  if (previous && !await hasManaged(paths, previous)) {
    throw new Error('The managed installation could not be verified. Use athena doctor and recover the installation before proceeding.');
  }
  if (!previous && await existingApplication(paths)) {
    throw new Error('An existing Athena app uses another installation channel. Use that channel to update or remove it.');
  }
  if (previous && !updating) return managedPath(paths, previous);
  if (updating && !previous) throw new Error('No launcher-managed installation. Run athena setup first.');
  if (previous?.version === selected) return managedPath(paths, previous);
  const prerequisite = await platformPrerequisite(paths);
  if (prerequisite) throw new Error(prerequisite);

  const base = `${releaseBase}/v${selected}`;
  const response = await fetchRelease(base + '/release-manifest.json', 20_000);
  const receipt = asset(await response.json(), selected);
  const knownVersions = previous?.knownVersions ?? {};
  if (knownVersions[selected] && knownVersions[selected] !== receipt.sha256) {
    throw new Error('The release manifest has a different SHA-256 for a previously installed version.');
  }
  if (!await confirm(`Install Athena ${selected} from GitHub Releases? Review the release signing details before proceeding.`)) return;

  const work = await mkdtemp(join(paths.root, 'install-'));
  try {
    const installer = join(work, receipt.filename);
    await downloadVerified(base + '/' + receipt.filename, installer, receipt);
    const state = { version: selected, sha256: receipt.sha256,
      knownVersions: { ...knownVersions, [selected]: receipt.sha256 } };
    const temporaryState = join(work, 'installation.json');
    const commitState = () => rename(temporaryState, join(paths.root, 'installation.json'));
    const staged = join(work, 'Athena.app');
    if (mac) state.cdhash = await installMac(installer, work, staged);
    await writeFile(temporaryState, JSON.stringify(state) + '\n', { mode: 0o600 });
    if (mac) await commitMacUpdate(staged, macBundle(paths, selected), commitState);
    else await commitWindowsUpdate(paths, installer, selected, previous, commitState);
    console.log(`Athena Desktop ${selected} installed.`);
    return managedPath(paths, state);
  } finally {
    // Never traverse an attached volume after an interrupted image detach.
    const volume = join(work, 'volume');
    if (mac && await exists(volume) && (await stat(volume)).dev !== (await stat(work)).dev) {
      console.error(`An installer image remains mounted at ${volume}. Eject it in Finder before cleaning up the temporary folder.`);
    } else {
      await rm(work, { recursive: true, force: true });
    }
  }
}

async function main([command, ...args]) {
  if (command === '--version' && !args.length) return console.log(version);
  if (['--help', '-h'].includes(command) && !args.length) return console.log(usage);
  if (command === 'plugins' && args[0] === 'list' && args.length === 5 && args[1] === '--db' && args[3] === '--project') {
    const result = spawnSync('athena-native', ['plugin', ...args], { stdio: 'inherit' });
    if (result.error?.code === 'ENOENT') throw new Error('athena-native is required on PATH for scoped Engineering SDK plugin queries.');
    if (result.error) throw result.error;
    process.exitCode = result.status ?? 1;
    return;
  }
  if (!platform) throw new Error('Desktop launcher supports Apple Silicon macOS and Windows x64. Linux supports the source browser host.');
  const paths = directories();
  if (command === 'setup' && !args.length) return lock(paths, () => setup(paths, version, false));
  if (command === 'update' && (!args.length || (args.length === 2 && args[0] === '--version' && numericVersion.test(args[1])))) {
    return lock(paths, () => setup(paths, args[1] ?? version, true));
  }
  if (command === 'doctor' && !args.length) {
    const lockPath = join(paths.root, 'operation.lock');
    if (await exists(lockPath)) {
      throw new Error(`Desktop health is unverified while the operation lock exists at ${lockPath}. Wait for any active operation. If it failed, repair Athena using a trusted installer before clearing the lock.`);
    }
    const prerequisite = await platformPrerequisite(paths);
    const state = await readState(paths);
    const managed = await hasManaged(paths, state);
    const external = managed ? undefined : await existingApplication(paths);
    console.log(`Launcher ${version} · ${target}`);
    console.log(managed ? `Managed desktop ${state.version}: ${managedPath(paths, state)}`
      : external ? `Existing desktop: ${external}` : 'No desktop app found.');
    if (state && !managed) console.log('The launcher record does not match the current desktop installation.');
    if (prerequisite) console.log(prerequisite);
    if (prerequisite || (state && !managed)) process.exitCode = 1;
    return;
  }
  if (command === 'uninstall' && !args.length) return lock(paths, async () => {
    const state = await readState(paths);
    if (!state || (mac ? !await applicationExists(managedPath(paths, state)) : !await hasManaged(paths, state))) {
      throw new Error('No verified launcher-managed desktop to remove.');
    }
    if (!await confirm(`Remove the launcher-managed Athena desktop? Research workspaces are kept.`)) return;
    try {
      if (!mac) await uninstallWindows(paths, state.version);
      await rm(join(paths.root, 'versions'), { recursive: true, force: true });
      await rm(join(paths.root, 'installation.json'));
    } catch (error) {
      if (mac || error.code === windowsInstallerPending) throw error;
      throw Object.assign(new Error(`Windows uninstall failed (${error.message}).`), { code: windowsRecoveryRequired });
    }
    console.log('Athena Desktop removed.');
  });
  if (command === undefined) return lock(paths, async () => {
    const state = await readState(paths);
    if (state && !await hasManaged(paths, state)) throw new Error('The launcher record needs attention. Run athena doctor.');
    const app = state ? managedPath(paths, state) : await existingApplication(paths) ?? await setup(paths, version, false);
    if (app) await launch(app, paths);
  });
  throw new Error(usage);
}

try { await main(process.argv.slice(2)); }
catch (error) { console.error('Athena: ' + error.message); process.exitCode = 1; }
