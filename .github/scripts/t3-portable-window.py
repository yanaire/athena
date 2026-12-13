"""Hosted-only first-window check. No model, user input, screenshot or installation."""

import contextlib
import os
from pathlib import Path
import plistlib
import sqlite3
import subprocess
import sys
import time
import threading


def preflight(windows):
    # Discovery looks beyond PATH on macOS. Don't use a managed machine or
    # a runner with a provider binary in any of the fresh profile's search roots.
    if windows:
        import winreg
        try:
            with winreg.OpenKey(winreg.HKEY_LOCAL_MACHINE, r"SOFTWARE\Policies\T3Tools\T3Code",
                                0, winreg.KEY_READ | winreg.KEY_WOW64_64KEY):
                raise SystemExit("Requires an unmanaged hosted runner")
        except FileNotFoundError:
            pass
        blocked = [Path(r"C:\Program Files\T3Code\policy.json")]
        search = [Path(r"C:\Program Files\Git\cmd")]
    else:
        blocked = [Path("/Library/Managed Preferences/com.t3tools.t3code.plist"),
                   Path("/Library/Application Support/T3Code/policy.json")]
        search = [Path("/usr/bin"), Path("/opt/homebrew/bin"), Path("/usr/local/bin")]
    suffix = ".exe" if windows else ""
    providers = "codex claude agent cursor-agent opencode agy kiro-cli pi muse fx".split()
    blocked.extend(folder / (name + suffix) for folder in search for name in providers)
    for entry in blocked:
        try:
            entry.lstat()
        except FileNotFoundError:
            continue
        raise SystemExit("Requires a clean runner with no policy or provider installed")
    if not (search[0] / ("git" + suffix)).is_file():
        raise SystemExit("Missing host Git")
    return str(search[0])


def mac_probe(directory, app, version, env):
    bundle = app.parent / "T3 Fixture.app"
    contents = bundle / "Contents"
    executable = contents / "MacOS" / app.name
    executable.parent.mkdir(parents=True)
    app.rename(executable)  # the same extracted bytes, no signing or OS policy changes
    info = contents / "Info.plist"
    with info.open("xb") as stream:
        plistlib.dump(dict(CFBundleExecutable=app.name, CFBundlePackageType="APPL",
                           CFBundleIdentifier="local.t3code.rust.fixture",
                           CFBundleName="T3 Fixture", CFBundleVersion="1",
                           CFBundleShortVersionString=version, NSHighResolutionCapable=True), stream)
    helper = directory / "observe"
    subprocess.run(["/usr/bin/plutil", "-lint", str(info)], check=True, timeout=10,
                   cwd=directory, env=env, capture_output=True)
    subprocess.run(["/usr/bin/clang", "-fobjc-arc", "-framework", "Foundation",
                    "-framework", "AppKit", "-framework",
                    "CoreGraphics", str(Path(__file__).with_suffix(".m")), "-o", str(helper)],
                   check=True, timeout=45, cwd=directory, env=env, capture_output=True)

    def observe(child, close=0):
        result = subprocess.run([str(helper), str(child.pid), str(bundle), str(close)],
                                cwd=directory, env=env, timeout=4, capture_output=True)
        if not close and result.returncode == 3:
            return 0
        if result.returncode or not result.stdout.strip().isdigit():
            raise SystemExit("Unable to verify or close the hosted Mac bundle")
        window = int(result.stdout)
        if window <= 0 or (close and close != window):
            raise SystemExit("Unexpected Mac window")
        return window

    return executable, observe


def windows_probe():
    # learn.microsoft.com/windows/win32/api/winuser/nf-winuser-enumwindows
    # learn.microsoft.com/windows/win32/winmsg/wm-close
    import ctypes as c
    from ctypes import wintypes as w

    ui = c.WinDLL("user32")
    callback = c.WINFUNCTYPE(w.BOOL, w.HWND, w.LPARAM)
    ui.EnumWindows.argtypes = (callback, w.LPARAM)
    ui.GetWindowThreadProcessId.restype = w.DWORD
    ui.GetWindowThreadProcessId.argtypes = (w.HWND, c.POINTER(w.DWORD))
    ui.IsWindowVisible.argtypes = ui.IsIconic.argtypes = (w.HWND,)
    ui.GetClientRect.argtypes = (w.HWND, c.POINTER(w.RECT))
    ui.GetWindowTextW.argtypes = (w.HWND, w.LPWSTR, c.c_int)
    ui.PostMessageW.argtypes = (w.HWND, w.UINT, w.WPARAM, w.LPARAM)
    kernel = c.WinDLL("kernel32")
    kernel.ProcessIdToSessionId.argtypes = (w.DWORD, c.POINTER(w.DWORD))
    session = w.DWORD()
    if not kernel.ProcessIdToSessionId(os.getpid(), c.byref(session)) or not session.value:
        raise SystemExit("No interactive Windows host session")

    def observe(child, close=0):
        def owned(hwnd):
            pid = w.DWORD()
            return ui.GetWindowThreadProcessId(hwnd, c.byref(pid)) and pid.value == child.pid

        matches = []

        @callback
        def visit(hwnd, unused):
            if owned(hwnd) and ui.IsWindowVisible(hwnd) and not ui.IsIconic(hwnd):
                rect, title = w.RECT(), c.create_unicode_buffer(100)
                if (ui.GetClientRect(hwnd, c.byref(rect)) and rect.right >= 640 and rect.bottom >= 400
                        and ui.GetWindowTextW(hwnd, title, len(title))
                        and title.value == "Athena  |  Unofficial T3 Code fork"):
                    matches.append(hwnd)
            return True

        if not ui.EnumWindows(visit, 0) or len(matches) > 1:
            raise SystemExit("Ambiguous Windows desktop")
        if close and (matches != [close] or child.poll() is not None or not owned(close)
                      or not ui.PostMessageW(close, 0x0010, 0, 0)):
            raise SystemExit("Unable to close the verified Windows application")
        return matches[0] if matches else 0

    return observe


def windows_category(data):
    # src/main.rs wraps eframe's Display error. Never report the rest of
    # these messages (it may include system paths, environment or app data).
    prefix = b"Error: Native window failed: "
    kinds = set()
    for line in data.splitlines():
        if line.startswith(prefix):
            detail = line[len(prefix):]
            if detail.strip() == b"egui_glow: OpenGL: egui_glow requires opengl 2.0+.":
                kinds.add("gl-too-old")
            elif detail.startswith(b"egui_glow: "):
                kinds.add("gl-painter")
            elif detail.startswith(b"Found no glutin configs matching the template:"):
                kinds.add("glutin-config")
            elif detail.startswith(b"glutin error:"):
                kinds.add("glutin")
            elif detail.startswith((b"winit error:", b"winit EventLoopError:")):
                kinds.add("winit")
            else:
                kinds.add("window")
        elif line.startswith(b"thread 'main'") and b" panicked at " in line:
            kinds.add("panic")
    return kinds.pop() if len(kinds) == 1 else "unknown"


class WindowsExit:
    """Drain just this hosted child's pipe while the existing window checks run."""

    def __init__(self, pipe):
        self.marker_seen = False
        self.category = "unknown"
        self.reader = threading.Thread(target=self.drain, args=(pipe,), daemon=True)
        self.reader.start()

    def drain(self, pipe):
        # Keep at most 16 KiB. Always keep draining so a full Windows pipe
        # cannot block the app. Truncated, unreadable or mixed output is unknown.
        try:
            data = bytearray()
            limit = 16384
            with pipe:
                while chunk := pipe.read(4096):
                    if len(chunk) > limit - len(data):
                        data.clear()
                        limit = -1
                    else:
                        data.extend(chunk)
            if limit > 0:
                self.category = windows_category(data)
        except Exception:
            self.category = "unknown"

    def failed(self, code, state, project, closing):
        self.reader.join(timeout=.5)
        category = "unknown" if self.reader.is_alive() else self.category
        if code == 77:  # server/src/policy/tools.rs
            category = "policy"
        elif code & 0xffffffff in (0xc000007b, 0xc0000135, 0xc0000139, 0xc0000142):
            category = "loader"  # Microsoft MS-ERREF: image, DLL, export or DLL init
        if state.is_symlink() or state.resolve() != state:
            raise SystemExit("Unexpected hosted profile path")
        phases = {}
        saved = ready(state, project, phases)
        self.marker_seen |= (state / 'local-control.json').is_file()
        # A clean host may already have removed its marker between polls.
        raise SystemExit(
            f"Windows release GUI failed: exit={int(code)} kind={category} closing={closing} "
            f"profile={state.is_dir()} database={(state / 't3-code.sqlite').is_file()} "
            f"workspace_verified={phases.get('workspace', False)} marker_seen={self.marker_seen} "
            f"window_saved={saved}"
        )


class MacShutdown:
    """Read only a fixed receipt from the isolated child; never publish stderr."""

    def __init__(self, pipe):
        self.verdict = "unknown"
        self.reader = threading.Thread(target=self.drain, args=(pipe,), daemon=True)
        self.reader.start()

    def drain(self, pipe):
        try:
            data = bytearray()
            overflow = False
            with pipe:
                while chunk := pipe.read(4096):
                    # Fail closed on truncation but keep draining to avoid a blocked writer.
                    if len(chunk) > 16384 - len(data):
                        overflow = True
                        data.clear()
                    elif not overflow:
                        data.extend(chunk)
            if not overflow:
                flags = [line for line in data.splitlines(keepends=True)
                         if line.startswith(b"T3_NATIVE_SHUTDOWN=")]
                if len(flags) == 1:
                    for name in ("ok", "failed", "timeout", "disconnected"):
                        if flags[0] == b"T3_NATIVE_SHUTDOWN=" + name.encode("ascii") + b"\n":
                            self.verdict = name
        except Exception:
            self.verdict = "unknown"

    def verify(self, removed):
        self.reader.join(timeout=.5)
        verdict = "unknown" if self.reader.is_alive() else self.verdict
        if not removed or verdict != "ok":
            raise SystemExit(f"macOS Quit unverified: stop={verdict} marker_removed={removed}")


def ready(state, project, phases=None):
    # Only aggregate counts from this synthetic profile. Do not read local-control.json.
    db = state / "t3-code.sqlite"
    if not db.exists():
        return False
    for name in ("t3-code.sqlite", "t3-code.sqlite-wal", "t3-code.sqlite-shm",
                 "t3-code.sqlite-journal", "local-control.json"):
        path = state / name
        if path.resolve() != path or path.is_symlink() or (path.exists() and (
                not path.is_file() or path.stat().st_nlink != 1)):
            raise SystemExit("Unexpected synthetic profile layout")
    cwd = str(project)
    # Rust canonicalizes Windows drive paths as extended-length paths.
    extended = "\\\\?\\" + cwd if sys.platform == "win32" else cwd
    try:
        with contextlib.closing(sqlite3.connect(db.as_uri() + "?mode=ro", uri=True, timeout=.2)) as conn:
            counts = conn.execute("""
                SELECT (SELECT count(*) FROM projects), (SELECT count(*) FROM threads),
                       (SELECT count(*) FROM outbox), (SELECT count(*) FROM native_sessions),
                       count(*)
                FROM records r
                JOIN threads t ON t.id = json_extract(r.value,'$.thread')
                JOIN projects p ON p.id = t.project
                WHERE r.namespace='desktop' AND r.key='window'
                  AND json_extract(r.value,'$.cwd') = json_extract(p.data,'$.workspaceRoot')
                  AND json_extract(p.data,'$.workspaceRoot') IN (?, ?)
                  AND json_extract(p.data,'$.deletedAt') IS NULL
                  AND json_extract(t.summary,'$.deletedAt') IS NULL
                  AND json_extract(t.summary,'$.archivedAt') IS NULL
            """, (cwd, extended)).fetchone()
    except sqlite3.OperationalError:
        return False  # not initialized yet; never treat a DB error as success
    if counts[2:4] != (0, 0):
        raise SystemExit("Unexpected work in the empty hosted profile")
    if phases is not None:
        phases["workspace"] = counts[:4] == (1, 1, 0, 0)
    return counts == (1, 1, 0, 0, 1)


def verify(root, app, version, expected, digest):
    runner = Path(os.environ["RUNNER_TEMP"]).resolve()
    windows = sys.platform == "win32"
    if (os.environ.get("RUNNER_ENVIRONMENT") != "github-hosted"
            or os.environ.get("GITHUB_ACTIONS") != "true"
            or os.environ.get("GITHUB_REF") != "refs/heads/rust/t3-code-parity"
            or sys.platform not in ("win32", "darwin")
            or root.is_symlink() or root.resolve().parent != runner or not root.name.startswith("t3-portable-")
            or app.parent != root / "한글 경로" or app.parent.is_symlink()
            or app.parent.resolve().parent != root.resolve()
            or app.name != ("t3-code.exe" if windows else "t3-code")
            or app.is_symlink() or not app.is_file() or app.stat().st_nlink != 1 or digest(app) != expected):
        raise SystemExit("This probe only runs in an isolated hosted package check")
    env = dict(PATH=preflight(windows), GIT_CONFIG_NOSYSTEM="1", GIT_TERMINAL_PROMPT="0",
               GIT_ALLOW_PROTOCOL="none", LANG="en_US.UTF-8")
    directory = root / "gui"
    home, tmp, project, state = [directory / name for name in ("home", "tmp", "Empty project", "profile")]
    for folder in (directory, home, tmp, project):
        folder.mkdir(mode=0o700)
    env.update(HOME=str(home), USERPROFILE=str(home), APPDATA=str(home), LOCALAPPDATA=str(home),
               TMP=str(tmp), TEMP=str(tmp), TMPDIR=str(tmp), GIT_CEILING_DIRECTORIES=str(directory))
    if windows:
        env.update(SystemRoot=os.environ["SystemRoot"], WINDIR=os.environ["WINDIR"])
        observe = windows_probe()
    else:
        app, observe = mac_probe(directory, app, version, env)
    if app.is_symlink() or digest(app) != expected or state.is_symlink() or state.exists():
        raise SystemExit("Unexpected GUI input")
    marker = state / "local-control.json"
    diagnostics = None
    receipt = None
    if not windows:
        env["T3_NATIVE_SHUTDOWN_REPORT"] = "1"
    capture = dict(stderr=subprocess.PIPE, bufsize=0)
    child = subprocess.Popen([str(app), str(project), "--base-dir", str(state)],
                             cwd=project, env=env, stdin=subprocess.DEVNULL,
                             stdout=subprocess.DEVNULL, **capture)
    try:
        if windows:
            diagnostics = WindowsExit(child.stderr)
        else:
            receipt = MacShutdown(child.stderr)
        deadline, previous = time.monotonic() + 30, 0
        while time.monotonic() < deadline:
            code = child.poll()
            if code is not None:
                if diagnostics:
                    diagnostics.failed(code, state, project, closing=False)
                raise SystemExit("Native app stopped before window verification")
            host_marker = marker.is_file()
            if diagnostics and host_marker:
                diagnostics.marker_seen = True
            window = observe(child) if host_marker and ready(state, project) else 0
            if window and window == previous and child.poll() is None:
                observe(child, window)  # revalidate the same process and window before closing
                break
            previous = window
            time.sleep(.3)
        else:
            raise SystemExit("No persistent native window with a saved synthetic workspace")
        code = child.wait(timeout=10)
        if diagnostics and code:
            diagnostics.failed(code, state, project, closing=True)
        if code != 0 or not ready(state, project) or digest(app) != expected:
            raise SystemExit("Unexpected application exit, profile state or executable")
        # The macOS application Quit path is distinct from a window-close event.
        removed = not marker.exists()
        if windows and not removed:
            raise SystemExit("Host did not stop after WM_CLOSE")
        if not windows:
            receipt.verify(removed)
        report = dict(form="portable-exe" if windows else "direct-app-bundle",
                      matched_window_samples=2, exit_code=0, host_marker_removed=removed,
                      matching_window_records=1, pending_runs=0, native_sessions=0)
        if not windows:
            report["host_stop_acknowledged"] = True
        return report
    finally:
        if child.poll() is None:  # error cleanup only; never count this as a normal exit
            child.kill()
            child.wait(timeout=5)
        if diagnostics:
            diagnostics.reader.join(timeout=.5)
        elif receipt:
            receipt.reader.join(timeout=.5)
