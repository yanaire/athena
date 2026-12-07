#!/usr/bin/env python3
"""Run an interactive Unix shell over a PTY with a JSON-lines control pipe."""

import argparse
import codecs
from contextlib import suppress
import errno
import fcntl
import json
import os
import pty
import select
import shutil
import signal
import struct
import sys
import termios
import time


MAX_BUFFER_BYTES = 1024 * 1024


def emit(event_type, **fields):
    print(json.dumps({"type": event_type, **fields}), flush=True)


def resize(fd, cols, rows):
    if any(type(size) is not int or not 1 <= size <= 65535 for size in (cols, rows)):
        raise ValueError("Terminal dimensions must be integers from 1 to 65535")
    fcntl.ioctl(fd, termios.TIOCSWINSZ, struct.pack("HHHH", rows, cols, 0, 0))


def run_shell(shell, cols, rows):
    try:
        resize(0, cols, rows)
        signal.signal(signal.SIGPIPE, signal.SIG_DFL)
        os.environ["TERM"] = "xterm-256color"
        os.environ["SHELL"] = shell
        os.execv(shell, [shell, "-i"])
    except (OSError, ValueError) as error:
        os.write(2, f"{error}\n".encode("utf-8", errors="replace"))
    finally:
        os._exit(127)


def foreground_group(master):
    try:
        group = os.tcgetpgrp(master)
    except OSError as error:
        if error.errno not in (errno.EIO, errno.ENOTTY, errno.ESRCH):
            raise
        return None
    return group if group > 0 else None


def send_foreground_signal(master, sig):
    group = foreground_group(master)
    if group is not None:
        with suppress(ProcessLookupError):
            os.killpg(group, sig)


def read_output(master, decoder):
    try:
        data = os.read(master, 65536)
    except BlockingIOError:
        return None
    except OSError as error:
        if error.errno != errno.EIO:
            raise
        data = b""
    output = decoder.decode(data)
    if output:
        emit("output", data=output)
    return bool(data)


def relay(pid, master, decoder):
    stdin = sys.stdin.fileno()
    messages = bytearray()
    pending = bytearray()
    pty_open = True
    while True:
        readable, writable, _ = select.select(
            [stdin, master] if pty_open else [stdin],
            [master] if pty_open and pending else [],
            [],
            0.1,
        )
        if master in readable:
            pty_open = read_output(master, decoder) is not False
        if master in writable:
            try:
                del pending[:os.write(master, pending)]
            except BlockingIOError:
                pass
            except OSError as error:
                if error.errno != errno.EIO:
                    raise
                pending.clear()
        if stdin in readable:
            chunk = os.read(stdin, 65536)
            if not chunk:
                return None
            messages.extend(chunk)
            lines = messages.split(b"\n")
            messages = lines.pop()
            for line in lines:
                if len(line) > MAX_BUFFER_BYTES:
                    emit("error", message="Terminal command exceeds the input limit")
                    return None
                try:
                    command = json.loads(line)
                    if not isinstance(command, dict):
                        raise ValueError("Terminal command must be an object")
                    kind = command.get("type")
                    if kind == "close":
                        return None
                    if kind == "write" and isinstance(command.get("data"), str):
                        data = command["data"].encode("utf-8")
                        if len(pending) + len(data) > MAX_BUFFER_BYTES:
                            emit("error", message="Terminal input queue is full; closing session")
                            return None
                        pending.extend(data)
                    elif kind == "resize":
                        resize(master, command.get("cols"), command.get("rows"))
                    elif kind == "signal" and command.get("sig") == "SIGINT":
                        send_foreground_signal(master, signal.SIGINT)
                    else:
                        raise ValueError("Invalid terminal command")
                except ValueError as error:
                    emit("error", message=str(error))
            if len(messages) > MAX_BUFFER_BYTES:
                emit("error", message="Terminal command exceeds the input limit")
                return None
        done, status = os.waitpid(pid, os.WNOHANG)
        if done:
            return status


def close_shell(pid, master):
    with suppress(OSError):
        group = foreground_group(master)
        if group is not None:
            with suppress(ProcessLookupError):
                os.killpg(group, signal.SIGHUP)
            if group != pid:
                # Keep the PTY open to verify the foreground group before escalating.
                deadline = time.monotonic() + 0.2
                while foreground_group(master) == group:
                    if time.monotonic() >= deadline:
                        os.killpg(group, signal.SIGKILL)
                        break
                    time.sleep(0.01)
    os.close(master)
    with suppress(ProcessLookupError):
        os.kill(pid, signal.SIGHUP)
    deadline = time.monotonic() + 0.5
    while time.monotonic() < deadline:
        done, status = os.waitpid(pid, os.WNOHANG)
        if done:
            return status
        time.sleep(0.01)
    try:
        os.killpg(pid, signal.SIGKILL)
    except ProcessLookupError:
        with suppress(ProcessLookupError):
            os.kill(pid, signal.SIGKILL)
    return os.waitpid(pid, 0)[1]


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--cwd")
    parser.add_argument("--cols", type=int, required=True)
    parser.add_argument("--rows", type=int, required=True)
    args = parser.parse_args()
    if not 1 <= args.cols <= 65535 or not 1 <= args.rows <= 65535:
        parser.error("Terminal dimensions must be from 1 to 65535")
    if args.cwd is not None:
        os.chdir(args.cwd)
    cwd = os.getcwd()
    shell = (shutil.which(os.environ.get("SHELL") or "/bin/zsh")
             or shutil.which("/bin/zsh") or shutil.which("zsh") or shutil.which("bash"))
    if not shell:
        raise OSError("No interactive shell found")
    ready_read, ready_write = os.pipe()
    try:
        pid, master = pty.fork()
    except OSError:
        os.close(ready_read)
        os.close(ready_write)
        raise
    if pid == 0:
        os.close(ready_read)
        run_shell(shell, args.cols, args.rows)

    status = None
    os.close(ready_write)
    try:
        try:
            # Close-on-exec ensures the initial size is set before accepting resize.
            os.read(ready_read, 1)
        finally:
            os.close(ready_read)
        os.set_blocking(master, False)
        emit("ready", cwd=cwd, shell=shell)
        decoder = codecs.getincrementaldecoder("utf-8")(errors="replace")
        status = relay(pid, master, decoder)
        if status is not None:
            # Descendants may keep the slave open after the shell exits.
            deadline = time.monotonic() + 0.1
            while time.monotonic() < deadline and read_output(master, decoder):
                pass
            output = decoder.decode(b"", final=True)
            if output:
                emit("output", data=output)
    finally:
        if status is None:
            status = close_shell(pid, master)
        else:
            os.close(master)
    code = 128 + os.WTERMSIG(status) if os.WIFSIGNALED(status) else os.WEXITSTATUS(status)
    emit("exit", code=code)


if __name__ == "__main__":
    try:
        main()
    except BrokenPipeError:
        with open(os.devnull, "wb") as devnull:
            os.dup2(devnull.fileno(), sys.stdout.fileno())
    except OSError as error:
        emit("error", message=str(error))
        sys.exit(1)
