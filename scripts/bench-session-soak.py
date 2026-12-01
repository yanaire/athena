#!/usr/bin/env python3
"""Bounded resident-engine soak with a shared loopback fixture and fresh restores."""
import argparse
from collections import Counter
from contextlib import ExitStack
from datetime import datetime, timezone
from hashlib import sha256
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
import json
import os
from pathlib import Path
import platform
from queue import Empty, Queue
import subprocess
import sys
from tempfile import TemporaryDirectory, TemporaryFile
from threading import Lock, Thread
from time import monotonic, sleep

MODEL = "athena-soak"
SESSION = "resident-soak"

NATIVE_DRIVER = r'''
use std::{io::{self, BufRead, Write}, path::Path, time::Duration};
use athena_providers::Ollama;
use athena_runtime::{run, CancellationToken, Limits, RunInput};
use athena_storage::Store;
use serde_json::{json, Value};

fn emit(value: &impl serde::Serialize) {
    let mut out = io::stdout().lock();
    serde_json::to_writer(&mut out, value).unwrap();
    out.write_all(b"\n").unwrap();
    out.flush().unwrap();
}

#[tokio::main(flavor = "current_thread")]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let args: Vec<_> = std::env::args().collect();
    let provider = Ollama::new(&args[1])?;
    let store = Store::open(Path::new(&args[2]))?;
    let limits = Limits { max_rounds: 1, tools_enabled: false,
        timeout: Duration::from_secs(20), ..Limits::default() };
    emit(&json!({"driver":"ready"}));
    for line in io::stdin().lock().lines() {
        let request: Value = serde_json::from_str(&line?)?;
        let turn = request["turn"].as_u64().ok_or("missing turn")?;
        let prompt = request["prompt"].as_str().ok_or("missing prompt")?;
        run(&store, &provider, RunInput { session: "resident-soak", run: &format!("soak-{turn:04}"),
            model: "athena-soak", prompt }, &limits, CancellationToken::new(), |event| emit(event)).await?;
        emit(&json!({"driver":"done","turn":turn}));
    }
    Ok(())
}
'''

PI_DRIVER = r'''
import { createPiSession } from './runtime/pi.ts';
import { readFileSync, writeFileSync } from 'node:fs';
import { join } from 'node:path';
import { createInterface } from 'node:readline';

const [phase, data] = process.argv.slice(1);
const marker = join(data, 'session-path');
const setup = { projectDir:data, sessionDir:join(data,'pi') };
if (phase === 'replay') setup.sessionFile = readFileSync(marker,'utf8');
const pi = await createPiSession(setup);
const emit = record => console.log(JSON.stringify(record));
try {
    if (phase === 'run') {
        writeFileSync(marker, pi.sessionFile, {mode:0o600});
        pi.subscribe(event => {
            const delta = event.assistantMessageEvent;
            if (delta?.type === 'text_delta') emit({kind:'model.text_delta',payload:{text:delta.delta}});
        });
        emit({driver:'ready'});
        for await (const line of createInterface({input:process.stdin, crlfDelay:Infinity})) {
            const {turn,prompt} = JSON.parse(line);
            await pi.prompt(prompt);
            emit({driver:'done',turn});
        }
    } else {
        const entries = readFileSync(pi.sessionFile,'utf8').split('\n').filter(Boolean).map(line=>JSON.parse(line));
        const ids = entries.slice(1).map(entry=>entry.id);
        const ordered = entries[0].type === 'session' && ids.every((id,index) =>
          typeof id === 'string' && entries[index+1].parentId === (ids[index-1] ?? null));
        const messages = pi.getMessages().filter(m=>m.role==='user'||m.role==='assistant').map(message=>({
          role:message.role, text:typeof message.content==='string' ? message.content :
            message.content.filter(part=>part.type==='text').map(part=>part.text).join(''),
        }));
        emit({ordered,uniqueIds:new Set(ids).size===ids.length,entries:ids.length,messages});
    }
} finally { pi.close(); }
'''


def prompt(turn):
    return f"Soak turn {turn:04}. Return the marker for this turn."


def answer(turn):
    return f"Athena soak marker {turn:04}."


def history(n):
    return [message for turn in range(1, n + 1) for message in
            [{"role": "user", "text": prompt(turn)}, {"role": "assistant", "text": answer(turn)}]]


class FixtureServer(ThreadingHTTPServer):
    def __init__(self):
        super().__init__(("127.0.0.1", 0), Fixture)
        self.lock = Lock()
        self.connections = Counter()
        self.requests = Counter()
        self.turns = Counter()
        self.errors = []

    def get_request(self):
        socket, addr = super().get_request()
        socket.settimeout(10)
        with self.lock:
            self.connections["accepted"] += 1
        return socket, addr

    def shutdown_request(self, request):
        super().shutdown_request(request)
        with self.lock:
            self.connections["closed"] += 1

    def record_error(self, error):
        with self.lock:
            self.errors.append(str(error)[:160])


class Fixture(BaseHTTPRequestHandler):
    def log_message(self, *_):
        pass

    def do_POST(self):
        try:
            self.respond()
        except Exception as error:
            self.server.record_error(error)
            self.close_connection = True

    def respond(self):
        length = int(self.headers["Content-Length"])
        if not 0 < length <= 256 * 1024:
            raise ValueError("Unexpected fixture request size")
        body = json.loads(self.rfile.read(length))
        if body["model"] != MODEL:
            raise ValueError("Unexpected fixture model")
        if self.path == "/api/show":
            with self.server.lock:
                self.server.requests["native_discovery"] += 1
            self.start_response("application/json")
            self.wfile.write(b'{"capabilities":["completion"]}')
            return
        engine = {"/api/chat": "native", "/v1/chat/completions": "legacy"}[self.path]
        with self.server.lock:
            self.server.requests[f"{engine}_inference"] += 1
            turn = self.server.requests[f"{engine}_inference"]
        if body.get("stream") is not True:
            raise ValueError("Expected streaming fixture request")
        incoming = []
        for message in body["messages"]:
            if message["role"] == "system":
                continue
            text = message["content"]
            if isinstance(text, list):
                text = "".join(part["text"] for part in text)
            incoming.append({"role": message["role"], "text": text})
        if incoming != history(turn)[:-1]:
            raise ValueError(f"{engine} history diverged before turn {turn}")
        self.start_response("application/x-ndjson" if engine == "native" else "text/event-stream")

        def send(choice, reason=None):
            if engine == "native":
                record = {"message": {"role": "assistant", **choice}, "done": bool(reason)}
                if reason:
                    record.update(done_reason=reason, prompt_eval_count=8, eval_count=6)
                self.wfile.write(json.dumps(record).encode() + b"\n")
            else:
                record = {"id": f"soak-{turn:04}", "object": "chat.completion.chunk", "created": 1,
                          "model": MODEL, "choices": [{"index": 0, "delta": choice, "finish_reason": reason}]}
                self.wfile.write(b"data: " + json.dumps(record).encode() + b"\n\n")
            self.wfile.flush()

        send({"content": "Athena soak "})
        sleep(0.012)
        send({"content": f"marker {turn:04}."})
        send({}, "stop")
        if engine == "legacy":
            self.wfile.write(b"data: [DONE]\n\n")
            self.wfile.flush()
        with self.server.lock:
            self.server.turns[engine] += 1

    def start_response(self, mime):
        self.send_response(200)
        self.send_header("Content-Type", mime)
        self.send_header("Connection", "close")
        self.end_headers()


class Resident:
    def __init__(self, stack, command, cwd, env, report):
        self.report = report
        self.errors = stack.enter_context(TemporaryFile())
        self.child = stack.enter_context(subprocess.Popen(command, cwd=cwd, env=env, stdin=subprocess.PIPE,
                                                          stdout=subprocess.PIPE, stderr=self.errors))
        self.lines = Queue()
        self.reader = Thread(target=self.read_lines, daemon=True)
        self.reader.start()
        stack.callback(self.close)
        if json.loads(self.read_line()) != {"driver": "ready"}:
            raise RuntimeError("Unexpected resident ready record")

    def read_lines(self):
        for _ in range(20_000):
            line = self.child.stdout.readline(262_145)
            if not line or len(line) > 262_144:
                break
            self.lines.put(line)
        self.lines.put(None)

    def read_line(self):
        try:
            line = self.lines.get(timeout=25)
        except Empty as error:
            raise RuntimeError("Resident output timed out") from error
        if line is None:
            self.errors.seek(0)
            if self.errors.read(1):
                self.report["stderr_observed"] = True
            raise RuntimeError("Resident output ended before completion")
        return line

    def turn(self, number):
        self.child.stdin.write(json.dumps({"turn": number, "prompt": prompt(number)}).encode() + b"\n")
        self.child.stdin.flush()
        records = []
        for _ in range(128):
            raw = self.read_line()
            record = json.loads(raw)
            if record == {"driver": "done", "turn": number}:
                return records
            records.append((record, raw))
        raise RuntimeError("Resident turn exceeded the event limit")

    def close(self):
        self.child.stdin.close()
        try:
            self.report["exit_code"] = self.child.wait(timeout=8)
        except subprocess.TimeoutExpired:
            self.child.kill()
            self.report.update(exit_code=self.child.wait(timeout=8), forced_stop=True)
        self.reader.join(timeout=2)
        self.errors.seek(0)
        self.report.update(reaped=self.child.returncode is not None,
                           output_reader_stopped=not self.reader.is_alive(),
                           stderr_observed=bool(self.errors.read(1)))


def read_fresh(command, cwd, env, report):
    result = subprocess.run(command, cwd=cwd, env=env, stdout=subprocess.PIPE, stderr=subprocess.PIPE,
                            stdin=subprocess.DEVNULL, timeout=25)
    report["fresh_restore_processes_reaped"] += 1
    if result.returncode or len(result.stdout) > 2 * 1024 * 1024:
        raise RuntimeError(f"Fresh restore failed with status {result.returncode}")
    return result.stdout


def execute(args, report):
    with ExitStack() as stack:
        root = Path(stack.enter_context(TemporaryDirectory(prefix="athena-engine-soak-")))
        legacy = root / "legacy"
        legacy.mkdir(mode=0o700)
        db = root / "native" / "soak.db"
        server = stack.enter_context(FixtureServer())
        report["fixture_requests"] = server.requests
        report["fixture_connections"] = server.connections
        report["fixture_errors"] = server.errors
        report["fixture_exact_history_turns"] = server.turns
        listener = Thread(target=server.serve_forever, daemon=True)
        listener.start()
        stack.callback(listener.join, 5)
        stack.callback(server.shutdown)
        endpoint = f"http://127.0.0.1:{server.server_port}"
        env = {name: os.environ[name] for name in ("PATH", "TMPDIR", "LANG", "LC_ALL") if name in os.environ}
        env["HOME"] = str(root)
        legacy_env = {**env, "ATHENA_ENDPOINT": endpoint + "/v1", "ATHENA_MODEL": MODEL}
        pi = ["node", "--input-type=module", "-e", PI_DRIVER]
        engines = {
            "native": Resident(stack, [str(args.driver), endpoint, str(db)], args.source, env, report["residents"]["native"]),
            "legacy": Resident(stack, pi + ["run", str(legacy)], args.source, legacy_env, report["residents"]["legacy"]),
        }
        bytes_so_far = bytearray()
        native_cursor = 0
        replay_cursor = 0

        def restore(turn):
            original = server.requests.copy()
            base = [str(args.native), "replay", "--db", str(db), "--session", SESSION]
            full = read_fresh(base, args.source, env, report)
            resumed = read_fresh(base + ["--after", str(replay_cursor)], args.source, env, report)
            suffix = b"".join(bytes_so_far.splitlines(keepends=True)[replay_cursor:])
            if full != bytes_so_far or resumed != suffix:
                raise RuntimeError("Native full or cursor replay diverged")
            restored = json.loads(read_fresh(pi + ["replay", str(legacy)], args.source, legacy_env, report))
            if not restored["ordered"] or not restored["uniqueIds"] or restored["messages"] != history(turn):
                raise RuntimeError("Pi branch replay order, IDs or persisted messages diverged")
            if original != server.requests:
                raise RuntimeError("A fresh restore made a fixture request")
            report["checkpoints"].append({"turn": turn, "native_cursor": native_cursor,
                                          "legacy_session_entries": restored["entries"],
                                          "legacy_restored_messages": len(restored["messages"])})

        started = monotonic()
        try:
            pairs = (args.seconds + args.interval - 1) // args.interval + 1
            for turn in range(1, pairs + 1):
                when = started + (turn - 1) * args.interval
                sleep(max(0, when - monotonic()))
                for engine in (list(engines) if turn % 2 else list(reversed(engines))):
                    records = engines[engine].turn(turn)
                    text = "".join(record["payload"]["text"] for record, _ in records
                                   if record["kind"] == "model.text_delta")
                    if text != answer(turn):
                        raise RuntimeError(f"Unexpected {engine} streamed text on turn {turn}")
                    if engine == "native":
                        kinds = [record["kind"] for record, _ in records]
                        if kinds[0] != "run.started" or kinds[-1] != "run.completed" or any(
                            kinds.count(kind) != 1 for kind in ("run.started", "run.completed")
                        ) or any(kind.startswith("tool.") for kind in kinds):
                            raise RuntimeError("Native turn events violate the expected text-only lifecycle")
                        for record, raw in records:
                            native_cursor += 1
                            if (record["seq"], record["session_id"], record["run_id"]) != (
                                native_cursor, SESSION, f"soak-{turn:04}"):
                                raise RuntimeError("Native journal sequence, session or run identity diverged")
                            bytes_so_far.extend(raw)
                    report["turns_completed"][engine] += 1
                if turn == 1 or turn % 10 == 0 or turn == pairs:
                    restore(turn)
                    replay_cursor = native_cursor
                    print(f"Completed pair {turn}/{pairs} and checked both stores", file=sys.stderr, flush=True)
            report["native_event_count"] = native_cursor
            report["native_live_and_replay_sha256"] = sha256(bytes_so_far).hexdigest()
            report["native_live_and_replay_bytes"] = len(bytes_so_far)
        finally:
            report["elapsed_seconds"] = round(monotonic() - started, 3)
    if listener.is_alive() or server.connections["accepted"] != server.connections["closed"] or server.errors:
        raise RuntimeError("Fixture shutdown or connection accounting failed")
    if any(not all((item["exit_code"] == 0, item["reaped"], item["output_reader_stopped"]))
           for item in report["residents"].values()):
        raise RuntimeError("Resident subprocess cleanup failed")
    if any(report["turns_completed"][engine] != server.turns[engine] for engine in engines):
        raise RuntimeError("Model fixture and completed turn counts differ")
    report["closure_verified"] = True


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--write-native-driver", type=Path, help="Write the benchmark Rust binary source into a scratch checkout")
    parser.add_argument("--source", type=Path, default=Path.cwd())
    parser.add_argument("--native", type=Path, help="Release Athena CLI")
    parser.add_argument("--driver", type=Path, help="Release binary of the temporary native benchmark driver")
    parser.add_argument("--revision", help="Common source revision")
    parser.add_argument("--seconds", type=int, default=600)
    parser.add_argument("--interval", type=int, default=15)
    args = parser.parse_args()
    if args.write_native_driver:
        args.write_native_driver.write_text(NATIVE_DRIVER)
        return 0
    if not (args.native and args.driver and args.revision and 1 <= args.interval <= args.seconds <= 900
            and (args.seconds + args.interval - 1) // args.interval <= 75):
        parser.error("Supply --native, --driver and --revision plus bounded duration and cadence")
    args.native = args.native.resolve(strict=True)
    args.driver = args.driver.resolve(strict=True)
    args.source = args.source.resolve(strict=True)
    report = {"schema_version": 1, "started_utc": datetime.now(timezone.utc).isoformat(timespec="seconds"),
              "source_revision": args.revision, "platform": platform.platform(),
              "node": subprocess.check_output(["node", "--version"], text=True).strip(),
              "native_cli_sha256": sha256(args.native.read_bytes()).hexdigest(),
              "native_driver_sha256": sha256(args.driver.read_bytes()).hexdigest(),
              "target_seconds": args.seconds, "turn_interval_seconds": args.interval,
              "turns_completed": Counter(), "fresh_restore_processes_reaped": 0, "checkpoints": [],
              "residents": {"native": {"forced_stop": False}, "legacy": {"forced_stop": False}},
              "closure_verified": False,
              "method": ["Native Store, Ollama provider and runtime plus legacy createPiSession held in two resident benchmark drivers. Native and Pi reopen from separate fresh processes at checkpoints.",
                         "One private session per engine and alternating paired text turns against one deterministic loopback fixture. It checks full user/assistant history before sending each two-part response. Connections deliberately close after each response.",
                         "Checks native contiguous event sequences, run/session identities, byte-exact full and exclusive-cursor replay, plus legacy ordered unique persisted branch entries and exact user/assistant message reconstruction. Restores must make zero fixture requests.",
                         "Synthetic workload and host-library integration on one machine. Excludes packaged GUI lifecycle, production providers, fault-injection recovery, resource growth and longer uptime."],
              "status": "failed"}
    try:
        execute(args, report)
        if report["elapsed_seconds"] < args.seconds:
            raise RuntimeError("Soak did not reach the requested elapsed duration")
        report["status"] = "passed"
    except Exception as error:
        report["failure"] = {"type": type(error).__name__, "message": str(error)[:180]}
    print(json.dumps(report, indent=2))
    return int(report["status"] != "passed")


if __name__ == "__main__":
    sys.exit(main())
