import { execFile } from 'node:child_process';
import { createHash, randomUUID } from 'node:crypto';
import { constants } from 'node:fs';
import { access, lstat, mkdir, mkdtemp, open, readdir, realpath, rm, stat } from 'node:fs/promises';
import { homedir, tmpdir } from 'node:os';
import { join, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';
import { promisify } from 'node:util';
import { crc32 } from 'node:zlib';

const run = promisify(execFile);
const maxRequestBytes = 16 * 1024;
const maxImageBytes = 12 * 1024 * 1024;
const tokenPattern = /^[a-f0-9]{64}$/;
const staleWindow = Symbol();
const apps = new Map([
  ['MATLAB', { bundleId: 'com.mathworks.matlab', processNames: ['MATLAB.exe'] }],
  ['FreeCAD', { bundleId: 'org.freecad.FreeCAD', legacyBundleId: 'org.freecadweb.FreeCAD', processNames: ['FreeCAD.exe'] }],
  ['KiCad', { bundleId: 'org.kicad.kicad', processNames: ['kicad.exe'] }],
  ['LTspice', { bundleId: 'com.analog.LTspice.App', processNames: ['LTspice.exe', 'XVIIx64.exe'] }],
  ['COMSOL', { processNames: ['comsol.exe'] }],
  ['SolidWorks', { processNames: ['SLDWORKS.exe'] }],
  ['ANSYS', { processNames: ['RunWB2.exe'] }],
]);
for (const app of apps.values()) Object.freeze(app.processNames);
const appTools = new Map([
  ['matlab_rc_low_pass', 'MATLAB'],
  ['freecad_create_bracket', 'FreeCAD'],
  ['freecad_create_model', 'FreeCAD'],
  ['kicad-cli', 'KiCad'],
  ['pcb_drc', 'KiCad'],
  ['schematic_erc', 'KiCad'],
  ['comsol multiphysics', 'COMSOL'],
  ['ansys workbench', 'ANSYS'],
]);
const pluginTools = new Map([
  ...['benchmark', 'matrix_multiply', 'solve_decay', 'polynomial_calculus', 'summarize_csv',
    'signal_spectrum', 'plot_csv', 'numpy', 'scipy'].map((name) => [name, 'scientific-python']),
  ...['ecg_benchmark', 'emg_features', 'eeg_psd', 'wfdb_benchmark', 'nifti_slice',
    'neurokit2', 'mne', 'wfdb'].map((name) => [name, 'biomedical-python']),
  ['rc_analysis', 'ngspice'],
  ['kicad-cli', 'kicad'],
  ['pcb_drc', 'kicad'],
  ['schematic_erc', 'kicad'],
  ['drilled_block', 'cadquery'],
  ...['mesh_step', 'steady_heat_rod', 'uniaxial_elasticity', 'gmsh',
    'scikit-fem'].map((name) => [name, 'gmsh-scipy']),
  ['iris_baseline', 'scikit-learn'],
  ['iris_neural_network', 'pytorch-cpu'],
  ['pytorch cpu', 'pytorch-cpu'],
]);

const actions = new Set(['focus_app', 'click', 'type', 'hotkey', 'wait', 'capture']);
const navigationCodes = new Map([
  ['left', 123], ['right', 124], ['down', 125], ['up', 126], ['home', 115],
  ['end', 119], ['pageup', 116], ['pagedown', 121], ['backspace', 51],
  ['delete', 117], ['escape', 53],
]);
const commandCodes = new Map([['a', 0], ['c', 8], ['f', 3], ['s', 1], ['z', 6]]);
const keyAliases = new Map([
  ['cmd', 'command'], ['meta', 'command'], ['esc', 'escape'],
  ['arrowleft', 'left'], ['arrowright', 'right'], ['arrowup', 'up'], ['arrowdown', 'down'],
]);

function object(value) {
  return value !== null && typeof value === 'object' && !Array.isArray(value);
}

function sha256(bytes) {
  return createHash('sha256').update(bytes).digest('hex');
}

function orderedJson(value) {
  if (Array.isArray(value)) return value.map(orderedJson);
  if (!object(value)) return value;
  return Object.fromEntries(Object.keys(value).sort().map((key) => [key, orderedJson(value[key])]));
}

export function receiptSha256(receipt) {
  return sha256(JSON.stringify(orderedJson(receipt)));
}

function resolveFallback(toolName, installedPlugins) {
  if (typeof toolName !== 'string' || toolName.length > 128 || !Array.isArray(installedPlugins)) {
    const message = 'A tool name and installed plugin IDs are required.';
    return { ok: false, mode: 'unsupported', runtimeKind: 'unsupported', targetApp: null,
      reason: message, message };
  }
  const name = toolName.trim().toLowerCase();
  const targetApp = [...apps.keys()].find((app) => app.toLowerCase() === name) ?? appTools.get(name) ?? null;
  const pluginId = pluginTools.get(name) ?? targetApp?.toLowerCase() ??
    (/^[a-z0-9]+(?:[-_.][a-z0-9]+)*$/.test(name) ? name : null);
  if (pluginId && installedPlugins.includes(pluginId)) {
    return { ok: true, mode: 'plugin', runtimeKind: 'local_process', targetApp, pluginId,
      reason: 'An installed engineering plugin is available.' };
  }
  if (targetApp) {
    return { ok: true, mode: 'computer_use', runtimeKind: 'computer_use', targetApp, ...apps.get(targetApp),
      reason: 'No matching installed plugin was reported. Computer use requires approval and a supported backend.' };
  }
  const message = 'The tool has no matching installed plugin or approved desktop application.';
  return { ok: false, mode: 'unsupported', runtimeKind: 'unsupported', targetApp, reason: message, message };
}

function hotkey(keys) {
  if (!Array.isArray(keys) || keys.length < 1 || keys.length > 3 ||
      !keys.every((key) => typeof key === 'string' && key.length <= 12)) return null;
  const normalized = keys.map((key) => key.toLowerCase());
  const chord = normalized.map((key) => keyAliases.get(key) ?? key);
  const key = chord.at(-1);
  const modifiers = chord.slice(0, -1).sort().join('+');
  if (modifiers === '' && navigationCodes.has(key)) return { code: navigationCodes.get(key) };
  if (modifiers === 'shift' && ['left', 'right', 'up', 'down'].includes(key)) {
    return { code: navigationCodes.get(key), shift: true };
  }
  if ((modifiers === 'command' && commandCodes.has(key)) || (modifiers === 'command+shift' && key === 'z')) {
    return { code: commandCodes.get(key), command: true, shift: modifiers === 'command+shift' };
  }
  return null;
}

function stepParams(action, params) {
  if (!object(params)) return null;
  const count = Object.keys(params).length;
  switch (action) {
    case 'click':
      return count === 2 && [params.x, params.y].every((n) => Number.isFinite(n) && n >= 0 && n < 32768)
        ? { x: params.x, y: params.y } : null;
    case 'type':
      return count === 1 && typeof params.text === 'string' && params.text.length >= 1 &&
        params.text.length <= 1000 && params.text.isWellFormed() && !/[\u0000-\u001f\u007f-\u009f\u2028\u2029]/u.test(params.text)
        ? { text: params.text } : null;
    case 'hotkey':
      return count === 1 && hotkey(params.keys) ? { keys: [...params.keys] } : null;
    case 'wait':
      return count === 1 && Number.isInteger(params.ms) && params.ms >= 0 && params.ms <= 3000
        ? { ms: params.ms } : null;
    default:
      return count === 0 ? {} : null;
  }
}

function screenshotBytes(base64) {
  if (typeof base64 !== 'string' || base64.length > 4 * Math.ceil(maxImageBytes / 3)) throw new Error();
  const bytes = Buffer.from(base64, 'base64');
  if (bytes.length < 57 || bytes.length > maxImageBytes || bytes.toString('base64') !== base64 ||
      bytes.readBigUInt64BE(0) !== 0x89504e470d0a1a0an || bytes.readUInt32BE(8) !== 13 ||
      bytes.toString('latin1', 12, 16) !== 'IHDR') throw new Error();
  const width = bytes.readUInt32BE(16);
  const height = bytes.readUInt32BE(20);
  if (!width || !height || width > 32768 || height > 32768 || width * height > 64 * 1024 * 1024) throw new Error();
  let data = false;
  for (let offset = 8; offset + 12 <= bytes.length;) {
    const length = bytes.readUInt32BE(offset);
    const type = bytes.toString('latin1', offset + 4, offset + 8);
    const end = offset + 12 + length;
    if (end > bytes.length || crc32(bytes.subarray(offset + 4, end - 4)) !== bytes.readUInt32BE(end - 4)) break;
    if (type === 'IDAT' && length > 0) data = true;
    if (type === 'IEND') {
      if (length === 0 && data && end === bytes.length) return bytes;
      break;
    }
    offset = end;
  }
  throw new Error();
}

function unavailablePermissions() {
  return { available: false, os: process.platform, backends: [], screenRecordingReady: false,
    accessibilityReady: false };
}

export async function handleRequest(request, backend = systemBackend) {
  if (!object(request)) return { ok: false, message: 'A JSON request object is required.' };
  const { command, approved, emergencyStop } = request;
  if (command === 'check_permissions') {
    let permissions;
    try {
      permissions = await backend.checkPermissions();
    } catch {
      permissions = unavailablePermissions();
    }
    return { ok: true, ...permissions, approvedApps: [...apps.keys()] };
  }
  if (command === 'resolve_fallback') return resolveFallback(request.toolName, request.installedPlugins);
  const observe = command === 'observe_window';
  if (!observe && command !== 'execute_step') return { ok: false, message: 'The command is unsupported.' };

  const appName = apps.has(request.appName) ? request.appName : null;
  const action = observe ? 'capture' : actions.has(request.action) ? request.action : null;
  const attemptId = randomUUID();
  let paramsSha256;
  let expectedWindow;
  function result(status, message, screenshotBase64, screenshotSha256, windowToken) {
    const timestamp = new Date().toISOString();
    const ok = status === 'succeeded';
    const window = windowToken ? { windowToken } : {};
    if (observe) {
      return ok ? { ok, appName, screenshotBase64, timestamp, sha256: screenshotSha256, ...window } : { ok, message };
    }
    const receipt = { attemptId, timestamp, action, appName, status, message,
      approved: approved === true, emergencyStop: emergencyStop === true, ...window };
    if (paramsSha256) receipt.paramsSha256 = paramsSha256;
    if (screenshotSha256) receipt.screenshotSha256 = screenshotSha256;
    if (expectedWindow) receipt.expectedWindow = expectedWindow;
    return { ok, action, appName, ...(screenshotBase64 ? { screenshotBase64 } : {}),
      ...window, receiptSha256: receiptSha256(receipt), message, receipt };
  }

  if (emergencyStop === true) return result('denied', 'Emergency stop is active.');
  if (emergencyStop !== undefined && emergencyStop !== false) return result('denied', 'Invalid emergency stop flag.');
  if (approved !== true) return result('denied', 'Explicit approval is required.');
  if (!appName) return result('denied', 'The target application is not approved for computer use.');
  if (!action) return result('denied', 'The action is unsupported.');
  const params = observe ? {} : stepParams(action, request.params === undefined ? {} : request.params);
  if (!params) return result('denied', 'The action parameters are invalid.');
  if (request.expectedWindow !== undefined) {
    if (action === 'capture' || typeof request.expectedWindow !== 'string' || !tokenPattern.test(request.expectedWindow)) {
      return result('denied', 'The expected window token is invalid.');
    }
    expectedWindow = request.expectedWindow;
  }
  if (!observe) paramsSha256 = sha256(JSON.stringify(orderedJson(params)));
  try {
    const output = await backend.perform({ appName, ...apps.get(appName), action, params,
      ...(expectedWindow ? { expectedWindow } : {}) });
    if (action === 'capture') {
      const { screenshotBase64, windowToken } = output ?? {};
      if (windowToken !== undefined && (typeof windowToken !== 'string' || !tokenPattern.test(windowToken))) throw new Error();
      const bytes = screenshotBytes(screenshotBase64);
      return result('succeeded', 'Captured the approved application window.', screenshotBase64, sha256(bytes), windowToken);
    }
    const message = {
      focus_app: 'Verified the approved application is frontmost.',
      click: 'Dispatched the click to the approved window.',
      type: 'Sent the text to the approved field.',
      hotkey: 'Dispatched the shortcut to the approved window.',
      wait: 'Completed the wait for the approved window.',
    };
    return result('succeeded', message[action]);
  } catch (error) {
    if (error === staleWindow) return result('denied', 'The approved window changed. Capture the window again.');
    return result('failed', 'The scoped operation could not be completed. Check the backend, permissions, and target window.');
  }
}

const swiftSource = String.raw`
import AppKit
import ApplicationServices
import CryptoKit
import Foundation

func stop() -> Never { exit(1) }

let screenReady = CGPreflightScreenCaptureAccess()
let inputReady = AXIsProcessTrusted() && CGPreflightPostEventAccess()
if CommandLine.arguments.last == "permissions" {
    print("{\"screenRecordingReady\":\(screenReady),\"accessibilityReady\":\(inputReady)}")
    exit(0)
}

let data = FileHandle.standardInput.readDataToEndOfFile()
guard let request = (try? JSONSerialization.jsonObject(with: data)) as? [String: Any],
      let bundles = request["bundleIds"] as? [String],
      let action = request["action"] as? String,
      let params = request["params"] as? [String: Any] else { stop() }
guard action == "capture" ? screenReady : inputReady else { stop() }

let matches = bundles.flatMap { NSRunningApplication.runningApplications(withBundleIdentifier: $0) }
guard matches.count == 1, let target = matches.first, !target.isTerminated,
      let bundle = target.bundleIdentifier, bundles.contains(bundle),
      let launched = target.launchDate, let executable = target.executableURL,
      let directory = target.bundleURL?.resolvingSymlinksInPath(),
      ["Applications", "System/Applications"].contains(where: { directory.path.hasPrefix("/" + $0 + "/") }),
      executable.resolvingSymlinksInPath().path.hasPrefix(directory.path + "/") else { stop() }
let pid = target.processIdentifier
let app = AXUIElementCreateApplication(pid)
AXUIElementSetMessagingTimeout(app, 1)

struct Window {
    let id: CGWindowID
    let pid: pid_t
    let frame: CGRect
}

func visibleWindows() -> [Window] {
    let options: CGWindowListOption = [.optionOnScreenOnly, .excludeDesktopElements]
    let list = CGWindowListCopyWindowInfo(options, kCGNullWindowID) as? [[String: Any]] ?? []
    return list.compactMap { row in
        guard row[kCGWindowLayer as String] as? Int == 0,
              let id = row[kCGWindowNumber as String] as? CGWindowID,
              let pid = row[kCGWindowOwnerPID as String] as? pid_t,
              let bounds = row[kCGWindowBounds as String] as? [String: Any],
              let frame = CGRect(dictionaryRepresentation: bounds as CFDictionary),
              !frame.isEmpty, !frame.isInfinite else { return nil }
        return Window(id: id, pid: pid, frame: frame)
    }
}

guard let window = visibleWindows().first(where: { $0.pid == pid }) else { stop() }

func token(_ window: Window) -> String {
    let rect = window.frame
    let fields = [bundle, String(window.pid), String(launched.timeIntervalSinceReferenceDate.bitPattern),
                  String(window.id), String(Double(rect.minX).bitPattern), String(Double(rect.minY).bitPattern),
                  String(Double(rect.width).bitPattern), String(Double(rect.height).bitPattern)]
    return SHA256.hash(data: Data(fields.joined(separator: "|").utf8))
        .map { String(format: "%02x", $0) }.joined()
}

let windowToken = token(window)
if let expected = request["expectedWindow"] as? String, expected != windowToken {
    print("stale-window")
    exit(0)
}

func current() -> Bool {
    guard let running = NSRunningApplication(processIdentifier: pid), !running.isTerminated,
          running.bundleIdentifier == bundle, running.launchDate == launched,
          running.executableURL == executable,
          let latest = visibleWindows().first(where: { $0.pid == pid }),
          token(latest) == windowToken else { return false }
    return true
}

func attribute(_ element: AXUIElement, _ key: String) -> CFTypeRef? {
    var value: CFTypeRef?
    guard AXUIElementCopyAttributeValue(element, key as CFString, &value) == .success else { return nil }
    return value
}

func frame(_ element: AXUIElement) -> CGRect? {
    guard let position = attribute(element, kAXPositionAttribute), CFGetTypeID(position) == AXValueGetTypeID(),
          let size = attribute(element, kAXSizeAttribute), CFGetTypeID(size) == AXValueGetTypeID() else { return nil }
    var point = CGPoint.zero
    var dimensions = CGSize.zero
    guard AXValueGetValue(position as! AXValue, .cgPoint, &point),
          AXValueGetValue(size as! AXValue, .cgSize, &dimensions) else { return nil }
    return CGRect(origin: point, size: dimensions)
}

func frontmost() -> Bool {
    NSWorkspace.shared.frontmostApplication?.processIdentifier == pid
}

func activate() -> Bool {
    guard current() else { return false }
    if !frontmost() {
        if #available(macOS 14, *) {
            let raised = AXUIElementSetAttributeValue(app, kAXFrontmostAttribute as CFString, kCFBooleanTrue)
            guard raised == .success || (current() && target.activate()) else { return false }
        } else {
            guard target.activate(options: .activateIgnoringOtherApps) else { return false }
        }
        for _ in 0..<20 where !frontmost() {
            RunLoop.current.run(until: Date(timeIntervalSinceNow: 0.025))
        }
    }
    return current() && frontmost()
}

func focusedWindow() -> AXUIElement? {
    guard frontmost(), let value = attribute(app, kAXFocusedWindowAttribute),
          CFGetTypeID(value) == AXUIElementGetTypeID(),
          let candidates = attribute(app, kAXWindowsAttribute) as? [AXUIElement],
          candidates.filter({ frame($0) == window.frame }).count == 1 else { return nil }
    let focused = value as! AXUIElement
    guard frame(focused) == window.frame else { return nil }
    return focused
}

func belongsTo(_ element: AXUIElement, _ focused: AXUIElement) -> Bool {
    var owner: pid_t = 0
    guard AXUIElementGetPid(element, &owner) == .success, owner == pid else { return false }
    return CFEqual(focused, element) ||
        (attribute(element, kAXWindowAttribute).map { CFEqual($0, focused) } ?? false)
}

func stillFocused(_ focused: AXUIElement) -> Bool {
    current() && (focusedWindow().map { CFEqual($0, focused) } ?? false)
}

switch action {
case "capture":
    guard let path = request["capturePath"] as? String, current() else { stop() }
    let process = Process()
    process.executableURL = URL(fileURLWithPath: "/usr/sbin/screencapture")
    process.arguments = ["-x", "-o", "-t", "png", "-l", String(window.id), path]
    process.standardOutput = FileHandle.nullDevice
    process.standardError = FileHandle.nullDevice
    let ended = DispatchSemaphore(value: 0)
    process.terminationHandler = { _ in ended.signal() }
    do { try process.run() } catch { stop() }
    if ended.wait(timeout: .now() + 4) == .timedOut {
        kill(process.processIdentifier, SIGKILL)
        stop()
    }
    guard process.terminationStatus == 0, current() else { stop() }
case "focus_app":
    guard activate() else { stop() }
case "click":
    guard let x = params["x"] as? Double, let y = params["y"] as? Double,
          x >= 0, y >= 0, x < window.frame.width, y < window.frame.height,
          activate(), let focused = focusedWindow() else { stop() }
    let point = CGPoint(x: window.frame.minX + x, y: window.frame.minY + y)
    var hit: AXUIElement?
    guard AXUIElementCopyElementAtPosition(app, Float(point.x), Float(point.y), &hit) == .success,
          let hit, belongsTo(hit, focused),
          let down = CGEvent(mouseEventSource: nil, mouseType: .leftMouseDown, mouseCursorPosition: point, mouseButton: .left),
          let up = CGEvent(mouseEventSource: nil, mouseType: .leftMouseUp, mouseCursorPosition: point, mouseButton: .left),
          stillFocused(focused), visibleWindows().first(where: { $0.frame.contains(point) })?.id == window.id else { stop() }
    down.flags = []
    up.flags = []
    down.postToPid(pid)
    up.postToPid(pid)
case "type":
    guard let text = params["text"] as? String, activate(), let focused = focusedWindow(),
          let value = attribute(app, kAXFocusedUIElementAttribute), CFGetTypeID(value) == AXUIElementGetTypeID()
    else { stop() }
    let field = value as! AXUIElement
    var writable = DarwinBoolean(false)
    guard belongsTo(field, focused),
          AXUIElementIsAttributeSettable(field, kAXSelectedTextAttribute as CFString, &writable) == .success,
          writable.boolValue, stillFocused(focused),
          attribute(app, kAXFocusedUIElementAttribute).map({ CFEqual($0, field) }) == true,
          AXUIElementSetAttributeValue(field, kAXSelectedTextAttribute as CFString, text as CFString) == .success
    else { stop() }
case "hotkey":
    guard let code = params["code"] as? CGKeyCode, activate(), let focused = focusedWindow(),
          let down = CGEvent(keyboardEventSource: nil, virtualKey: code, keyDown: true),
          let up = CGEvent(keyboardEventSource: nil, virtualKey: code, keyDown: false),
          stillFocused(focused) else { stop() }
    var modifiers: CGEventFlags = []
    if params["shift"] as? Bool == true { modifiers.insert(.maskShift) }
    if params["command"] as? Bool == true { modifiers.insert(.maskCommand) }
    down.flags = modifiers
    up.flags = modifiers
    down.postToPid(pid)
    up.postToPid(pid)
case "wait":
    guard let ms = params["ms"] as? Int, (0...3000).contains(ms) else { stop() }
    Thread.sleep(forTimeInterval: TimeInterval(ms) / 1000)
    guard current() else { stop() }
default:
    stop()
}
print(action == "capture" ? windowToken : "ok")
`;

const capture = '/usr/sbin/screencapture';
const appleScript = '/usr/bin/osascript';
const processOptions = { maxBuffer: 16 * 1024, killSignal: 'SIGKILL' };
const macPermissionProbe = `
ObjC.import('CoreGraphics');
ObjC.import('ApplicationServices');
ObjC.bindFunction('CGPreflightScreenCaptureAccess', ['bool', []]);
ObjC.bindFunction('CGPreflightPostEventAccess', ['bool', []]);
ObjC.bindFunction('AXIsProcessTrusted', ['bool', []]);
const screenRecordingReady = $.CGPreflightScreenCaptureAccess();
const canPost = $.CGPreflightPostEventAccess();
const accessibilityReady = $.AXIsProcessTrusted() && canPost;
JSON.stringify({screenRecordingReady, accessibilityReady});
`;

async function executable(path) {
  return access(path, constants.X_OK).then(() => true, () => false);
}

async function swiftExecutable() {
  const { stdout } = await run('/usr/bin/xcode-select', ['-p'], { ...processOptions, timeout: 1500 });
  const directory = stdout.trim();
  const path = directory === '/Library/Developer/CommandLineTools' ? join(directory, 'usr/bin/swift') :
    /^\/Applications\/[^/]+\.app\/Contents\/Developer$/.test(directory)
      ? join(directory, 'Toolchains/XcodeDefault.xctoolchain/usr/bin/swift') : null;
  return path && await executable(path) ? path : null;
}

async function privateTemp() {
  const root = await realpath(tmpdir());
  const info = await stat(root);
  if (!info.isDirectory() || (root !== '/private/tmp' &&
      (info.uid !== process.getuid() || (info.mode & 0o077) !== 0))) throw new Error();
  return mkdtemp(join(root, 'athena-computer-use-'));
}

async function macCompilerCache(fallback) {
  try {
    const root = '/private/tmp';
    const info = await lstat(root);
    if (!info.isDirectory() || info.uid !== 0 || (info.mode & 0o1000) === 0) return fallback;
    const uid = process.getuid();
    const cache = join(root, `athena-computer-use-swift-cache-${uid}`);
    try {
      await mkdir(cache, { mode: 0o700 });
    } catch (error) {
      if (error.code !== 'EEXIST') throw error;
    }
    const cacheInfo = await lstat(cache);
    if (!cacheInfo.isDirectory() || cacheInfo.uid !== uid || (cacheInfo.mode & 0o077) !== 0) return fallback;
    return cache;
  } catch {
    return fallback;
  }
}

async function runSwift(swift, directory, operation, payload) {
  const cache = await macCompilerCache(join(directory, 'cache'));
  const child = run(swift, ['-module-cache-path', cache, '-e', swiftSource, operation],
    { ...processOptions, timeout: 60_000 });
  child.child.stdin.on('error', () => {});
  child.child.stdin.end(payload === undefined ? undefined : JSON.stringify(payload));
  return (await child).stdout.trim();
}

async function pyautoguiInstalled() {
  const home = homedir();
  if (process.platform === 'win32') {
    const base = join(home, 'AppData', 'Local', 'Programs', 'Python');
    const roaming = join(home, 'AppData', 'Roaming', 'Python');
    for (const parent of [base, roaming]) {
      const versions = await readdir(parent).catch(() => []);
      for (const version of versions.filter((name) => /^Python\d+$/.test(name))) {
        const lib = parent === base ? join(parent, version, 'Lib') : join(parent, version);
        if (await access(join(lib, 'site-packages', 'pyautogui', '__init__.py')).then(() => true, () => false)) return true;
      }
    }
    return false;
  }
  const probe = "import site; from importlib.machinery import PathFinder; print(int(PathFinder.find_spec('pyautogui', site.getsitepackages() + [site.getusersitepackages()]) is not None))";
  const binaries = process.platform === 'darwin'
    ? ['/opt/homebrew/bin/python3', '/usr/local/bin/python3', '/Library/Developer/CommandLineTools/usr/bin/python3']
    : ['/usr/bin/python3', '/usr/local/bin/python3'];
  const results = await Promise.all(binaries.map(async (python) => {
    if (!await executable(python)) return false;
    return run(python, ['-I', '-S', '-c', probe], { ...processOptions, timeout: 1500 })
      .then(({ stdout }) => stdout.trim() === '1', () => false);
  }));
  return results.some(Boolean);
}

async function readCapture(path) {
  const file = await open(path, constants.O_RDONLY | constants.O_NOFOLLOW | constants.O_NONBLOCK);
  try {
    const info = await file.stat();
    if (!info.isFile() || info.nlink !== 1 || info.size > maxImageBytes) throw new Error();
    const bytes = Buffer.alloc(info.size + 1);
    const read = await file.read(bytes, 0, bytes.length, 0);
    if (read.bytesRead !== info.size) throw new Error();
    return bytes.subarray(0, read.bytesRead).toString('base64');
  } finally {
    await file.close();
  }
}

const windowsSource = String.raw`
$ErrorActionPreference = 'Stop'
$ProgressPreference = 'SilentlyContinue'
try {
  [Console]::InputEncoding = [Text.UTF8Encoding]::new($false, $true)
  [Console]::OutputEncoding = [Text.UTF8Encoding]::new($false)
  $request = ConvertFrom-Json -InputObject ([Console]::In.ReadToEnd())
  Add-Type -TypeDefinition @'
using System;
using System.Collections.Generic;
using System.Drawing;
using System.Drawing.Imaging;
using System.Globalization;
using System.IO;
using System.Runtime.InteropServices;
using System.Security.Cryptography;
using System.Text;
using System.Threading;

public static class AthenaScopedWindow {
  [StructLayout(LayoutKind.Sequential)]
  private struct Point { public int X, Y; }
  [StructLayout(LayoutKind.Sequential)]
  private struct Rect { public int Left, Top, Right, Bottom; }
  [StructLayout(LayoutKind.Sequential)]
  private struct GuiThread {
    public uint Size, Flags;
    public IntPtr Active, Focus, Capture, MenuOwner, MoveSize, Caret;
    public Rect CaretRect;
  }
  private delegate bool WindowCallback(IntPtr window, IntPtr state);

  [DllImport("user32.dll")] private static extern IntPtr SetThreadDpiAwarenessContext(IntPtr value);
  [DllImport("user32.dll")] private static extern IntPtr OpenInputDesktop(uint flags, bool inherit, uint access);
  [DllImport("user32.dll")] private static extern bool CloseDesktop(IntPtr desktop);
  [DllImport("user32.dll")] private static extern IntPtr GetThreadDesktop(uint thread);
  [DllImport("user32.dll", CharSet = CharSet.Unicode)]
  private static extern bool GetUserObjectInformation(IntPtr handle, int index, StringBuilder result,
    int bytes, out int needed);
  [DllImport("kernel32.dll")] private static extern uint GetCurrentThreadId();
  [DllImport("kernel32.dll")] private static extern IntPtr OpenProcess(uint access, bool inherit, uint process);
  [DllImport("kernel32.dll")] private static extern bool CloseHandle(IntPtr handle);
  [DllImport("kernel32.dll")] private static extern uint WaitForSingleObject(IntPtr handle, uint milliseconds);
  [DllImport("kernel32.dll")] private static extern bool GetProcessTimes(IntPtr handle,
    out long created, out long exited, out long kernel, out long user);
  [DllImport("kernel32.dll", CharSet = CharSet.Unicode)]
  private static extern bool QueryFullProcessImageName(IntPtr process, uint flags, StringBuilder name, ref int length);
  [DllImport("user32.dll")] private static extern bool EnumWindows(WindowCallback callback, IntPtr state);
  [DllImport("user32.dll")] private static extern uint GetWindowThreadProcessId(IntPtr window, out uint process);
  [DllImport("user32.dll")] private static extern bool IsWindowVisible(IntPtr window);
  [DllImport("user32.dll")] private static extern bool IsWindowEnabled(IntPtr window);
  [DllImport("user32.dll")] private static extern bool IsWindowUnicode(IntPtr window);
  [DllImport("user32.dll")] private static extern bool IsIconic(IntPtr window);
  [DllImport("user32.dll")] private static extern IntPtr GetAncestor(IntPtr window, uint flags);
  [DllImport("user32.dll")] private static extern bool GetWindowRect(IntPtr window, out Rect rect);
  [DllImport("user32.dll")] private static extern bool GetClientRect(IntPtr window, out Rect rect);
  [DllImport("user32.dll")] private static extern IntPtr WindowFromPoint(Point point);
  [DllImport("user32.dll")] private static extern IntPtr ChildWindowFromPointEx(IntPtr window, Point point, uint flags);
  [DllImport("user32.dll")] private static extern bool ScreenToClient(IntPtr window, ref Point point);
  [DllImport("user32.dll")] private static extern IntPtr GetForegroundWindow();
  [DllImport("user32.dll")] private static extern bool SetForegroundWindow(IntPtr window);
  [DllImport("user32.dll")] private static extern bool GetGUIThreadInfo(uint thread, ref GuiThread info);
  [DllImport("user32.dll", CharSet = CharSet.Unicode)]
  private static extern int GetClassName(IntPtr window, StringBuilder name, int size);
  [DllImport("user32.dll", CharSet = CharSet.Unicode)]
  private static extern uint GetWindowLong(IntPtr window, int index);
  [DllImport("user32.dll")] private static extern short GetAsyncKeyState(int key);
  [DllImport("user32.dll", CharSet = CharSet.Unicode)]
  private static extern uint MapVirtualKey(uint code, uint mode);
  [DllImport("user32.dll", EntryPoint = "SendMessageTimeoutW", CharSet = CharSet.Unicode, ExactSpelling = true)]
  private static extern IntPtr SendNumber(IntPtr window, uint message, IntPtr wParam, IntPtr lParam,
    uint flags, uint timeout, out UIntPtr result);
  [DllImport("user32.dll", EntryPoint = "SendMessageTimeoutW", CharSet = CharSet.Unicode, ExactSpelling = true)]
  private static extern IntPtr SendText(IntPtr window, uint message, IntPtr wParam, string lParam,
    uint flags, uint timeout, out UIntPtr result);
  [DllImport("user32.dll")] private static extern bool PrintWindow(IntPtr window, IntPtr dc, uint flags);
  [DllImport("dwmapi.dll")] private static extern int DwmGetWindowAttribute(IntPtr window, uint attribute,
    out uint value, uint size);

  private sealed class Target {
    public IntPtr Window;
    public uint Process, Thread;
    public long Created;
    public Rect Bounds;
    public string Token {
      get {
        string identity = String.Format(CultureInfo.InvariantCulture, "{0}:{1}:{2}:{3}:{4}:{5}:{6}:{7}",
          Process, Created, Window.ToInt64(), Thread, Bounds.Left, Bounds.Top, Bounds.Right, Bounds.Bottom);
        using (SHA256 hash = SHA256.Create())
          return BitConverter.ToString(hash.ComputeHash(Encoding.ASCII.GetBytes(identity)))
            .Replace("-", "").ToLowerInvariant();
      }
    }
  }

  private static void Need(bool valid) {
    if (!valid) throw new InvalidOperationException();
  }

  private static bool DefaultDesktop(IntPtr desktop) {
    var name = new StringBuilder(64);
    int needed;
    return desktop != IntPtr.Zero && GetUserObjectInformation(desktop, 2, name, name.Capacity * 2, out needed) &&
      String.Equals(name.ToString(), "Default", StringComparison.OrdinalIgnoreCase);
  }

  private static bool OnInputDesktop() {
    if (!Environment.UserInteractive || !DefaultDesktop(GetThreadDesktop(GetCurrentThreadId()))) return false;
    IntPtr desktop = OpenInputDesktop(0, false, 1); // DESKTOP_READOBJECTS
    if (desktop == IntPtr.Zero) return false;
    try { return DefaultDesktop(desktop); }
    finally { CloseDesktop(desktop); }
  }

  public static bool Ready() {
    return OnInputDesktop() && SetThreadDpiAwarenessContext(new IntPtr(-4)) != IntPtr.Zero;
  }

  private static bool TrustedPath(string path, string[] names) {
    string file = Path.GetFileName(path);
    if (!Array.Exists(names, name => String.Equals(name, file, StringComparison.OrdinalIgnoreCase))) return false;
    foreach (string root in new[] { @"C:\Program Files", @"C:\Program Files (x86)" }) {
      if (!path.StartsWith(root + "\\", StringComparison.OrdinalIgnoreCase)) continue;
      try {
        if (!String.Equals(path, Path.GetFullPath(path), StringComparison.OrdinalIgnoreCase)) return false;
        for (string current = path;; current = Path.GetDirectoryName(current)) {
          if ((File.GetAttributes(current) & FileAttributes.ReparsePoint) != 0) return false;
          if (String.Equals(current, root, StringComparison.OrdinalIgnoreCase)) return true;
        }
      } catch (IOException) { return false; }
      catch (UnauthorizedAccessException) { return false; }
    }
    return false;
  }

  private static long InstalledProcess(uint pid, string[] names) {
    IntPtr process = OpenProcess(0x101000, false, pid); // SYNCHRONIZE | PROCESS_QUERY_LIMITED_INFORMATION
    if (process == IntPtr.Zero) return 0;
    try {
      var path = new StringBuilder(32768);
      int length = path.Capacity;
      long created, exited, kernel, user;
      return QueryFullProcessImageName(process, 0, path, ref length) && TrustedPath(path.ToString(), names) &&
        GetProcessTimes(process, out created, out exited, out kernel, out user) &&
        WaitForSingleObject(process, 0) == 258 ? created : 0;
    } finally { CloseHandle(process); }
  }

  private static Target UniqueWindow(string[] names) {
    Need(OnInputDesktop());
    var processes = new Dictionary<uint, long>();
    var windows = new List<Target>();
    Need(EnumWindows(delegate(IntPtr window, IntPtr state) {
      if (!IsWindowVisible(window) || IsIconic(window)) return true;
      uint process, cloak;
      uint thread = GetWindowThreadProcessId(window, out process);
      if (thread == 0 || DwmGetWindowAttribute(window, 14, out cloak, 4) != 0 || cloak != 0) return true;
      long created;
      if (!processes.TryGetValue(process, out created)) {
        created = InstalledProcess(process, names);
        processes.Add(process, created);
      }
      Rect bounds;
      if (created != 0 && GetWindowRect(window, out bounds) && bounds.Right > bounds.Left && bounds.Bottom > bounds.Top)
        windows.Add(new Target { Window = window, Process = process, Thread = thread, Created = created, Bounds = bounds });
      return true;
    }, IntPtr.Zero));
    Need(windows.Count == 1);
    return windows[0];
  }

  private static void Current(Target target, string[] names) {
    Need(UniqueWindow(names).Token == target.Token);
  }

  private static bool Owns(Target target, IntPtr window) {
    uint process;
    return window != IntPtr.Zero && GetWindowThreadProcessId(window, out process) != 0 &&
      process == target.Process && GetAncestor(window, 2) == target.Window &&
      IsWindowVisible(window) && IsWindowEnabled(window);
  }

  private static void Activate(Target target, string[] names) {
    Current(target, names);
    Need(Owns(target, target.Window));
    if (GetForegroundWindow() != target.Window) {
      SetForegroundWindow(target.Window);
      for (int retry = 0; retry < 15 && GetForegroundWindow() != target.Window; retry++) Thread.Sleep(20);
    }
    Current(target, names);
    Need(GetForegroundWindow() == target.Window);
  }

  private static IntPtr Editor(Target target) {
    var info = new GuiThread { Size = (uint)Marshal.SizeOf(typeof(GuiThread)) };
    Need(GetForegroundWindow() == target.Window && GetGUIThreadInfo(target.Thread, ref info) &&
      info.Active == target.Window && Owns(target, info.Focus) && IsWindowUnicode(info.Focus));
    var name = new StringBuilder(64);
    uint style = GetWindowLong(info.Focus, -16);
    Need(GetClassName(info.Focus, name, name.Capacity) != 0 && (style & 0x40000820) == 0x40000000);
    // shortcut: native Edit and RichEdit only, add a tested control provider for custom editors.
    string editor = name.ToString().ToUpperInvariant();
    Need(editor == "EDIT" || editor == "RICHEDIT20W" || editor == "RICHEDIT50W");
    return info.Focus;
  }

  private static UIntPtr Message(IntPtr window, uint message, int wParam, int lParam) {
    UIntPtr result;
    Need(SendNumber(window, message, new IntPtr(wParam), new IntPtr(lParam), 0x23, 300, out result) != IntPtr.Zero);
    return result;
  }

  private static int Packed(Point point) {
    Need(point.X >= Int16.MinValue && point.X <= Int16.MaxValue &&
      point.Y >= Int16.MinValue && point.Y <= Int16.MaxValue);
    return (point.X & 0xffff) | ((point.Y & 0xffff) << 16);
  }

  private static IntPtr Hit(Target target, Point screen) {
    IntPtr hit = WindowFromPoint(screen);
    Need(Owns(target, hit));
    IntPtr child = target.Window;
    for (int depth = 0; depth < 32; depth++) {
      Point local = screen;
      Need(ScreenToClient(child, ref local));
      IntPtr next = ChildWindowFromPointEx(child, local, 1); // CWP_SKIPINVISIBLE
      Need(Owns(target, next));
      if (next == child) {
        Need(child == hit);
        return hit;
      }
      child = next;
    }
    throw new InvalidOperationException();
  }

  private static void Click(Target target, string[] names, double x, double y) {
    Rect bounds = target.Bounds;
    Need(x >= 0 && y >= 0 && x < bounds.Right - bounds.Left && y < bounds.Bottom - bounds.Top);
    var point = new Point { X = bounds.Left + (int)x, Y = bounds.Top + (int)y };
    Need(NoModifiers());
    IntPtr hit = Hit(target, point);
    Point local = point;
    Rect client;
    Need(ScreenToClient(hit, ref local) && GetClientRect(hit, out client) &&
      local.X >= 0 && local.Y >= 0 && local.X < client.Right && local.Y < client.Bottom);
    int position = Packed(local);
    Need(Message(hit, 0x84, 0, Packed(point)).ToUInt64() == 1); // WM_NCHITTEST / HTCLIENT
    Current(target, names);
    Need(GetForegroundWindow() == target.Window && Hit(target, point) == hit);
    Point latest = point;
    Need(ScreenToClient(hit, ref latest) && Packed(latest) == position && NoModifiers());
    Message(hit, 0x201, 1, position); // WM_LBUTTONDOWN
    Current(target, names);
    Need(GetForegroundWindow() == target.Window && Hit(target, point) == hit);
    latest = point;
    Need(ScreenToClient(hit, ref latest) && Packed(latest) == position);
    Message(hit, 0x202, 0, position); // WM_LBUTTONUP
  }

  private static bool NoModifiers() {
    return GetAsyncKeyState(0x10) >= 0 && GetAsyncKeyState(0x11) >= 0 && GetAsyncKeyState(0x12) >= 0 &&
      GetAsyncKeyState(0x5b) >= 0 && GetAsyncKeyState(0x5c) >= 0;
  }

  private static string Capture(Target target, string[] names) {
    long width = (long)target.Bounds.Right - target.Bounds.Left;
    long height = (long)target.Bounds.Bottom - target.Bounds.Top;
    Need(width > 0 && height > 0 && width <= 8192 && height <= 8192 && width * height <= 16 * 1024 * 1024);
    using (var image = new Bitmap((int)width, (int)height, PixelFormat.Format24bppRgb)) {
      using (Graphics graphics = Graphics.FromImage(image)) {
        IntPtr dc = graphics.GetHdc();
        try {
          Current(target, names);
          Need(PrintWindow(target.Window, dc, 2));
        } finally { graphics.ReleaseHdc(dc); }
      }
      int first = image.GetPixel(0, 0).ToArgb();
      bool painted = false;
      for (int y = 0; y < height && !painted; y += Math.Max(1, (int)height / 32))
        for (int x = 0; x < width && !painted; x += Math.Max(1, (int)width / 32))
          painted = image.GetPixel(x, y).ToArgb() != first;
      Need(painted);
      using (var stream = new MemoryStream()) {
        image.Save(stream, ImageFormat.Png);
        Need(stream.Length <= 12 * 1024 * 1024);
        Current(target, names);
        return Convert.ToBase64String(stream.ToArray());
      }
    }
  }

  public static string Run(string[] names, string action, string expectedWindow,
    double x, double y, string text, int key, int waitMs) {
    Need(Ready());
    Target target = UniqueWindow(names);
    string token = target.Token;
    if (!String.IsNullOrEmpty(expectedWindow) && expectedWindow != token) return "stale-window";
    if (action == "capture") return token + "\n" + Capture(target, names);
    if (action == "wait") {
      Need(waitMs >= 0 && waitMs <= 3000);
      Thread.Sleep(waitMs);
      Current(target, names);
      return token;
    }
    Activate(target, names);
    if (action == "click") Click(target, names, x, y);
    else if (action == "type") {
      Need(!String.IsNullOrEmpty(text) && text.Length <= 1000);
      Current(target, names);
      IntPtr field = Editor(target);
      UIntPtr result;
      Need(SendText(field, 0xc2, new IntPtr(1), text, 0x23, 300, out result) != IntPtr.Zero); // EM_REPLACESEL
    } else if (action == "hotkey") {
      Need(key >= 0x21 && key <= 0x28 && NoModifiers());
      uint code = MapVirtualKey((uint)key, 4);
      Need(code != 0);
      int packed = 1 | ((int)(code & 0xff) << 16) | ((code & 0xff00) == 0xe000 ? 1 << 24 : 0);
      Current(target, names);
      IntPtr field = Editor(target);
      Message(field, 0x100, key, packed); // WM_KEYDOWN
      Current(target, names);
      Need(Editor(target) == field && NoModifiers());
      Message(field, 0x101, key, packed | unchecked((int)0xc0000000)); // WM_KEYUP
    } else Need(action == "focus_app");
    return token;
  }
}
'@ -ReferencedAssemblies 'System.Drawing.dll'
  if ($request.action -eq 'permissions') {
    if (![AthenaScopedWindow]::Ready()) { exit 1 }
    [Console]::Write('ready')
  } else {
    [Console]::Write([AthenaScopedWindow]::Run([string[]]$request.processNames, [string]$request.action,
      [string]$request.expectedWindow, [double]$request.x, [double]$request.y, [string]$request.text,
      [int]$request.key, [int]$request.waitMs))
  }
} catch { exit 1 }
`;

const windowsKeys = new Map([['pageup', 0x21], ['pagedown', 0x22], ['end', 0x23], ['home', 0x24],
  ['left', 0x25], ['up', 0x26], ['right', 0x27], ['down', 0x28]]);

async function runWindows(payload) {
  if (process.platform !== 'win32') throw new Error();
  const request = JSON.stringify(payload);
  if (Buffer.byteLength(request) > maxRequestBytes) throw new Error();
  const systemRoot = 'C:\\Windows';
  const systemDirectory = join(systemRoot, 'System32');
  const powerShellHome = join(systemDirectory, 'WindowsPowerShell', 'v1.0');
  const powershell = join(powerShellHome, 'powershell.exe');
  const tempRoot = join(homedir(), 'AppData', 'Local', 'Temp');
  if ((await realpath(powershell)).toLowerCase() !== powershell.toLowerCase() ||
      (await realpath(tempRoot)).toLowerCase() !== tempRoot.toLowerCase()) throw new Error();
  const inheritedTemp = await realpath(tmpdir()).catch(() => null);
  // The native launcher removes its own temp directory if emergency stop kills this worker.
  const nested = inheritedTemp?.toLowerCase().startsWith(tempRoot.toLowerCase() + '\\') &&
    (await realpath(process.cwd())).toLowerCase() === inheritedTemp.toLowerCase();
  const directory = await mkdtemp(join(nested ? inheritedTemp : tempRoot, 'athena-window-'));
  try {
    const script = join(directory, 'window.ps1');
    const file = await open(script, 'wx', 0o600);
    try { await file.writeFile(windowsSource); }
    finally { await file.close(); }
    const child = run(powershell, ['-NoLogo', '-NoProfile', '-NonInteractive', '-File', script], {
      windowsHide: true, cwd: systemDirectory, timeout: 15_000, killSignal: 'SIGKILL',
      maxBuffer: payload.action === 'capture' ? 4 * Math.ceil(maxImageBytes / 3) + 128 : 16 * 1024,
      env: { SystemRoot: systemRoot, WINDIR: systemRoot, Path: systemDirectory,
        PSModulePath: join(powerShellHome, 'Modules'), TMP: directory, TEMP: directory },
    });
    child.child.stdin.on('error', () => {});
    child.child.stdin.end(request, 'utf8');
    return (await child).stdout;
  } finally {
    await rm(directory, { recursive: true, force: true });
  }
}

async function windowsPermissions() {
  const ready = await runWindows({ action: 'permissions' }).then((value) => value === 'ready', () => false);
  return { available: ready, os: 'win32', backends: ready ? ['windows-win32'] : [],
    screenRecordingReady: ready, accessibilityReady: ready };
}

export function windowsActionPayload({ appName, action, params, expectedWindow }) {
  const processNames = apps.get(appName)?.processNames;
  if (!processNames?.length || !actions.has(action) ||
      (expectedWindow !== undefined && (typeof expectedWindow !== 'string' || !tokenPattern.test(expectedWindow)))) {
    throw new Error();
  }
  const valid = stepParams(action, params);
  if (!valid) throw new Error();
  const payload = { processNames: [...processNames], action, expectedWindow };
  if (action === 'click') Object.assign(payload, valid);
  if (action === 'type') payload.text = valid.text;
  if (action === 'wait') payload.waitMs = valid.ms;
  if (action === 'hotkey') {
    const [key] = valid.keys;
    const normalized = key.toLowerCase();
    payload.key = windowsKeys.get(keyAliases.get(normalized) ?? normalized);
    if (valid.keys.length !== 1 || payload.key === undefined) throw new Error();
  }
  return payload;
}

async function windowsPerform(step) {
  const { action, expectedWindow } = step;
  const response = await runWindows(windowsActionPayload(step));
  if (response === 'stale-window') throw staleWindow;
  const output = response.split('\n');
  const [windowToken, screenshotBase64] = output;
  if (!tokenPattern.test(windowToken) || (expectedWindow !== undefined && expectedWindow !== windowToken) ||
      output.length !== (action === 'capture' ? 2 : 1)) throw new Error();
  return action === 'capture' ? { windowToken, screenshotBase64 } : { windowToken };
}


const systemBackend = {
  async checkPermissions() {
    const result = process.platform === 'win32' ? await windowsPermissions() : unavailablePermissions();
    const pyautogui = pyautoguiInstalled().catch(() => false);
    if (process.platform !== 'darwin') {
      if (await pyautogui) result.backends.push('pyautogui');
      return result;
    }
    const [swift, canCapture, hasAppleScript, hasPyautogui] = await Promise.all([
      swiftExecutable().catch(() => null), executable(capture), executable(appleScript), pyautogui,
    ]);
    if (swift) result.backends.push('macos-accessibility');
    if (canCapture) result.backends.push('screencapture');
    if (hasAppleScript) result.backends.push('osascript');
    if (hasPyautogui) result.backends.push('pyautogui');
    if (!hasAppleScript) return result;
    try {
      const { stdout } = await run(appleScript, ['-l', 'JavaScript', '-e', macPermissionProbe],
        { ...processOptions, timeout: 2500 });
      const probe = JSON.parse(stdout);
      result.screenRecordingReady = probe.screenRecordingReady === true;
      result.accessibilityReady = probe.accessibilityReady === true;
      result.available = Boolean(swift && canCapture && result.screenRecordingReady && result.accessibilityReady);
    } catch {
      // Detected executables remain visible when their permission probe is unavailable.
    }
    return result;
  },
  async perform(step) {
    if (process.platform === 'win32') return windowsPerform(step);
    const { bundleId, legacyBundleId, action, params, expectedWindow } = step;
    if (process.platform !== 'darwin' || !bundleId) throw new Error();
    const swift = await swiftExecutable();
    if (!swift) throw new Error();
    const bundleIds = legacyBundleId ? [bundleId, legacyBundleId] : [bundleId];
    const payload = { bundleIds, action, expectedWindow, params: action === 'hotkey' ? hotkey(params.keys) : params };
    const directory = await privateTemp();
    try {
      if (action !== 'capture') {
        const result = await runSwift(swift, directory, 'perform', payload);
        if (result === 'stale-window') throw staleWindow;
        if (result !== 'ok') throw new Error();
        return {};
      }
      const capturePath = join(directory, 'window.png');
      const windowToken = await runSwift(swift, directory, 'perform', { ...payload, capturePath });
      if (!tokenPattern.test(windowToken)) throw new Error();
      return { screenshotBase64: await readCapture(capturePath), windowToken };
    } finally {
      await rm(directory, { recursive: true, force: true });
    }
  },
};

async function main() {
  let response;
  try {
    let length = 0;
    const chunks = [];
    for await (const chunk of process.stdin) {
      length += chunk.length;
      if (length > maxRequestBytes) throw new Error();
      chunks.push(chunk);
    }
    const input = new TextDecoder('utf-8', { fatal: true }).decode(Buffer.concat(chunks));
    response = await handleRequest(JSON.parse(input));
  } catch {
    response = { ok: false, message: 'A single valid JSON request of at most 16 KiB is required.' };
  }
  process.stdout.write(JSON.stringify(response) + '\n');
}

const entry = fileURLToPath(import.meta.url);
const invokedDirectly = process.argv[1] ? resolve(process.argv[1]) === entry : /[\\/]\[eval\d*\]$/.test(entry);
if (import.meta.main ?? invokedDirectly) await main();
