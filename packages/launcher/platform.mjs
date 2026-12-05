import { execFile, spawnSync } from 'node:child_process';
import { access, mkdir, writeFile } from 'node:fs/promises';
import { homedir } from 'node:os';
import { isAbsolute, join, normalize } from 'node:path';
import { setTimeout as delay } from 'node:timers/promises';
import { promisify } from 'node:util';

const exec = promisify(execFile);
export const releaseBase = 'https://github.com/yanaire/athena/releases/download';
export const supported = Object.freeze({
  'darwin-arm64': { key: 'mac-arm64', target: 'aarch64-apple-darwin', filename: 'Athena-aarch64-apple-darwin.dmg' },
  'win32-x64': { key: 'windows-x64', target: 'x86_64-pc-windows-msvc', filename: 'Athena-windows-x64-setup.exe' },
});
export const mac = process.platform === 'darwin';
export const windowsInstallerPending = 'ATHENA_INSTALLER_PENDING';
const uninstallKey = 'Software\\Microsoft\\Windows\\CurrentVersion\\Uninstall\\Athena';

function macHasArm64() {
  const { stdout } = spawnSync('/usr/sbin/sysctl', ['-n', 'hw.optional.arm64'], { encoding: 'utf8' });
  return stdout?.trim() === '1';
}

export function platformKey({ platform = process.platform, arch = process.arch,
  hasArm64 = macHasArm64, windowsNativeArch = process.env.PROCESSOR_ARCHITEW6432 } = {}) {
  if (platform === 'darwin' && arch === 'x64' && hasArm64()) return 'darwin-arm64';
  if (platform === 'win32' && windowsNativeArch?.toUpperCase() === 'ARM64') {
    return 'win32-arm64';
  }
  return `${platform}-${arch}`;
}

export async function exists(path) {
  try { await access(path); return true; }
  catch (error) {
    if (error.code === 'ENOENT') return false;
    throw error;
  }
}

export function directories() {
  if (mac) {
    return { root: join(homedir(), 'Library', 'Application Support', 'Athena Launcher') };
  }
  const { LOCALAPPDATA, SystemRoot } = process.env;
  if (!LOCALAPPDATA || !SystemRoot || !isAbsolute(LOCALAPPDATA) || !isAbsolute(SystemRoot)) {
    throw new Error('Windows LocalAppData and SystemRoot must be absolute paths.');
  }
  const root = join(LOCALAPPDATA, 'Yanaire', 'Athena Launcher');
  return { root, application: join(root, 'app'), system: join(SystemRoot, 'System32') };
}

const identity = path => normalize(path).toLowerCase();
export const sameLocation = (left, right) => left && right && identity(left) === identity(right);

export async function windowsRegistrations({ system }) {
  const powershell = join(system, 'WindowsPowerShell', 'v1.0', 'powershell.exe');
  const command = `
$ErrorActionPreference = 'Stop'
$items = foreach ($hive in 'CurrentUser','LocalMachine') {
  foreach ($view in 'Registry64','Registry32') {
    $base = [Microsoft.Win32.RegistryKey]::OpenBaseKey($hive, $view)
    try {
      $key = $base.OpenSubKey('${uninstallKey}')
      if ($key) {
        try {
          @{ path = ([string]$key.GetValue('InstallLocation')).Trim('"'); version = $key.GetValue('DisplayVersion'); hive = $hive }
        } finally { $key.Dispose() }
      }
    } finally { $base.Dispose() }
  }
}
ConvertTo-Json -InputObject @($items) -Compress`;
  const { stdout } = await exec(powershell, ['-NoProfile', '-NonInteractive', '-Command', command], { timeout: 15_000 });
  return JSON.parse(stdout);
}

export async function existingApplication(paths) {
  const candidates = mac
    ? [join(homedir(), 'Applications', 'Athena.app'), '/Applications/Athena.app']
    : (await windowsRegistrations(paths)).filter(entry => entry.path && isAbsolute(entry.path)).map(entry => entry.path);
  for (const path of candidates) if (await applicationExists(path)) return path;
}

export const applicationExists = path => exists(join(path, mac ? 'Contents/MacOS/athena-desktop' : 'athena-desktop.exe'));

export async function platformPrerequisite({ system }) {
  if (mac) {
    const { stdout } = await exec('/usr/bin/sw_vers', ['-productVersion']);
    const [major, minor] = stdout.trim().split('.').map(Number);
    return major > 13 || (major === 13 && minor >= 5) ? undefined : 'Athena requires macOS 13.5 or later.';
  }
  try {
    const { stdout } = await exec(join(system, 'reg.exe'), ['query',
      'HKLM\\SOFTWARE\\Microsoft\\NET Framework Setup\\NDP\\v4\\Full', '/v', 'Release', '/reg:64']);
    if (Number(/\bREG_DWORD\s+(0x[0-9a-f]+)\b/i.exec(stdout)?.[1]) >= 528040) return;
  } catch (error) {
    if (error.code !== 1) throw error;
  }
  return 'Athena requires Microsoft .NET Framework 4.8 or later.';
}

export async function launch(path, paths) {
  if (mac) return exec('/usr/bin/open', ['-a', path]);
  // Use the Windows shell so GUI launches use the normal system trust path.
  return windowsProgram(paths, join(path, 'athena-desktop.exe'));
}

async function windowsProgram({ system }, filename, args = '', wait = false) {
  const powershell = join(system, 'WindowsPowerShell', 'v1.0', 'powershell.exe');
  const command = `$ErrorActionPreference = 'Stop';
$p = Start-Process -FilePath $env:ATHENA_LAUNCHER_PROGRAM -PassThru ${args ? '-ArgumentList $env:ATHENA_LAUNCHER_ARGS' : ''} ${wait ? '-Wait' : ''}
${wait ? 'exit $p.ExitCode' : ''}`;
  try {
    return await exec(powershell, ['-NoProfile', '-NonInteractive', '-Command', command], {
      env: { ...process.env, ATHENA_LAUNCHER_PROGRAM: filename, ATHENA_LAUNCHER_ARGS: args },
      timeout: wait ? 600_000 : 30_000,
    });
  } catch (error) {
    if (!wait || (!error.killed && !error.signal && error.code !== 'ERR_CHILD_PROCESS_STDIO_MAXBUFFER')) throw error;
    // Terminating PowerShell does not establish that the NSIS process has stopped.
    throw Object.assign(new Error('The Windows installer or uninstaller may still be running.', { cause: error }),
      { code: windowsInstallerPending });
  }
}

export async function installMac(image, work, destination) {
  const mount = join(work, 'volume');
  await mkdir(mount);
  await exec('/usr/bin/hdiutil', ['attach', '-readonly', '-nobrowse', '-noautoopen', '-mountpoint', mount, image],
    { timeout: 120_000 });
  try {
    await exec('/usr/bin/ditto', [join(mount, 'Athena.app'), destination], { timeout: 300_000 });
    const cdhash = await verifyMacBundle(destination);
    // Node downloads do not receive browser download metadata automatically.
    const time = Math.floor(Date.now() / 1000).toString(16).padStart(8, '0');
    await exec('/usr/bin/xattr', ['-w', 'com.apple.quarantine', `0081;${time};Athena Launcher;`, destination]);
    return cdhash;
  } finally {
    await exec('/usr/bin/hdiutil', ['detach', mount], { timeout: 30_000 });
  }
}

export async function verifyMacBundle(path) {
  await exec('/usr/bin/codesign', ['--verify', '--deep', '--strict', path], { timeout: 60_000 });
  const { stderr } = await exec('/usr/bin/codesign', ['--display', '--verbose=4', path], { timeout: 10_000 });
  const cdhash = /^CDHash=([a-f0-9]{40})$/m.exec(stderr)?.[1];
  if (!cdhash) throw new Error('The Mac bundle has no usable code signature hash.');
  return cdhash;
}

export async function installWindows(paths, installer, version, previous, onStart) {
  const entries = await windowsRegistrations(paths);
  if (entries.some(entry => entry.hive !== 'CurrentUser' || !sameLocation(entry.path, paths.application)
    || !previous || ![previous, version].includes(entry.version))) {
    throw new Error('Athena is managed by another Windows installation. Use its original installation channel.');
  }
  if (!previous && (entries.length || await exists(paths.application))) {
    throw new Error('Existing Windows installation files require recovery before setup.');
  }
  await writeFile(installer + ':Zone.Identifier', '[ZoneTransfer]\r\nZoneId=3\r\n');
  // NSIS requires /D to be last, with the full destination as the rest of the command line.
  onStart?.();
  await windowsProgram(paths, installer, '/S /D=' + paths.application, true);
  const installed = await windowsRegistrations(paths);
  if (!installed.some(entry => sameLocation(entry.path, paths.application) && entry.version === version)
    || !await applicationExists(paths.application)) throw new Error('NSIS did not register the expected desktop build.');
}

export async function uninstallWindows(paths, version) {
  const entries = await windowsRegistrations(paths);
  if (!entries.length || entries.some(entry => entry.hive !== 'CurrentUser' || !sameLocation(entry.path, paths.application)
    || entry.version !== version)) throw new Error('Could not verify ownership of the Windows installation.');
  const uninstaller = join(paths.application, 'uninstall.exe');
  await windowsProgram(paths, uninstaller, '/S', true);
  for (let second = 0; second < 60; second++) {
    if (!await applicationExists(paths.application) && !await exists(uninstaller)) return;
    await delay(1000);
  }
  throw new Error('Athena uninstall did not finish.');
}
