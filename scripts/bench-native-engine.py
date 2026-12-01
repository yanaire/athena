#!/usr/bin/env python3
"""Compare a cold native CLI turn with Athena's legacy Pi session adapter."""
import argparse
from concurrent.futures import ThreadPoolExecutor
from contextlib import ExitStack
import json
import os
import platform
import subprocess
import sys
import tempfile
import threading
import time
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path

MODEL = "athena-bench"
PROMPT = "Respond with the benchmark marker."
ANSWER = "Athena benchmark marker 47291."
DELAY = 0.025

# Same Pi entry point used by the legacy TaskManager. Only benchmark-owned data
# goes into these temporary project and session directories.
PI_DRIVER = """
import { createPiSession } from './runtime/pi.ts';
import { readFileSync, writeFileSync } from 'node:fs';
import { join } from 'node:path';
const [phase, data, prompt] = process.argv.slice(1);
const state = join(data, 'session-path');
const pi = await createPiSession({
  projectDir: data, sessionDir: join(data, 'pi'),
  ...(phase === 'replay' ? {sessionFile: readFileSync(state, 'utf8')} : {})
});
const emit = (kind, payload = {}) => console.log(JSON.stringify({kind, payload}));
try {
  if (phase === 'run') {
    writeFileSync(state, pi.sessionFile, {mode: 0o600});
    pi.subscribe(event => {
      const delta = event.assistantMessageEvent;
      if (delta?.type === 'text_delta') emit('model.text_delta', {text: delta.delta});
    });
    await pi.prompt(prompt);
  } else {
    for (const message of pi.getMessages()) {
      if (message.role !== 'assistant') continue;
      for (const part of message.content) {
        if (part.type === 'text') emit('model.text_delta', {text: part.text});
      }
    }
  }
  emit('run.completed');
} finally { pi.close(); }
"""


class ModelFixture(BaseHTTPRequestHandler):
    def log_message(self, *args):
        pass

    def send(self, content_type, body):
        self.send_response(200)
        self.send_header("Content-Type", content_type)
        self.send_header("Content-Length", str(len(body)))
        self.end_headers()
        self.wfile.write(body)

    def do_POST(self):
        body = json.loads(self.rfile.read(int(self.headers["Content-Length"])))
        if self.path == "/api/show":
            self.send("application/json", b'{"capabilities":["completion"]}')
            return
        if self.path not in ("/api/chat", "/v1/chat/completions"):
            self.send_error(404)
            return
        received = time.monotonic()
        users = [msg["content"] for msg in body["messages"] if msg["role"] == "user"]
        if body["model"] != MODEL or not body.get("stream") or PROMPT not in json.dumps(users):
            self.send_error(400, "Unexpected benchmark request")
            return
        text = {"role": "assistant", "content": ANSWER}
        if self.path == "/api/chat":
            frames = [{"message": text, "done": False},
                      {"message": {"role": "assistant"}, "done": True,
                       "done_reason": "stop", "eval_count": 7, "prompt_eval_count": 8}]
            mime = "application/x-ndjson"
            data = "".join(json.dumps(frame) + "\n" for frame in frames)
        else:
            def chunk(delta, reason):
                return json.dumps({"id": "fixture", "object": "chat.completion.chunk",
                                   "created": 1, "model": MODEL,
                                   "choices": [{"index": 0, "delta": delta, "finish_reason": reason}]})
            mime = "text/event-stream"
            data = f"data: {chunk(text, None)}\n\ndata: {chunk({}, 'stop')}\n\ndata: [DONE]\n\n"
        time.sleep(DELAY)
        self.server.calls.append((received, time.monotonic(), len(body.get("tools") or [])))
        self.send(mime, data.encode())


def ms(seconds):
    return round(seconds * 1000, 3)


def run_process(command, cwd, env):
    """Timestamp the first content event and require the expected complete answer."""
    with tempfile.TemporaryFile() as errors:
        start = time.monotonic()
        with subprocess.Popen(command, cwd=cwd, env=env, stdout=subprocess.PIPE,
                              stdin=subprocess.DEVNULL, stderr=errors, text=True) as child:
            timeout = threading.Timer(60, child.kill)
            timeout.start()
            fragments = []
            first = None
            completed = False
            peak = None
            try:
                for line in child.stdout:
                    record = json.loads(line)
                    if record["kind"] == "model.text_delta" and record["payload"]["text"]:
                        if first is None:
                            first = time.monotonic()
                        fragments.append(record["payload"]["text"])
                    completed |= record["kind"] == "run.completed"
                if hasattr(os, "wait4"):
                    _, status, usage = os.wait4(child.pid, 0)
                    child.returncode = os.waitstatus_to_exitcode(status)
                    if sys.platform == "darwin":
                        peak = usage.ru_maxrss
                    elif sys.platform.startswith("linux"):
                        peak = usage.ru_maxrss * 1024
                else:
                    child.wait()
                end = time.monotonic()
            finally:
                timeout.cancel()
                if child.poll() is None:
                    child.kill()
            if child.returncode or not completed or "".join(fragments) != ANSWER:
                errors.seek(0)
                detail = errors.read(2000).decode(errors="replace")
                raise RuntimeError(f"Benchmark output failed validation (exit {child.returncode}). {detail}")
    return start, first, end, peak


def sample(engine, args, server, cohort=None):
    with tempfile.TemporaryDirectory(prefix="athena-bench-") as data:
        endpoint = f"http://127.0.0.1:{server.server_port}"
        env = {key: os.environ[key] for key in
               ("PATH", "SystemRoot", "WINDIR", "TMPDIR", "TEMP", "TMP", "LANG", "LC_ALL")
               if key in os.environ}
        if engine == "native":
            cwd = args.root
            base = [str(args.native.resolve()), "--endpoint", endpoint]
            session = ["--db", str(Path(data, "native", "sessions.db")), "--session", "bench"]
            run = base + ["run", *session, "--model", MODEL, "--prompt", PROMPT, "--no-tools"]
            replay = base + ["replay", *session]
        else:
            cwd = args.legacy_root
            env.update(ATHENA_ENDPOINT=endpoint + "/v1", ATHENA_MODEL=MODEL)
            base = ["node", "--input-type=module", "-e", PI_DRIVER]
            run = base + ["run", data, PROMPT]
            replay = base + ["replay", data, PROMPT]

        server.calls.clear()
        if cohort:
            cohort["barrier"].wait(timeout=65)
        start, first, end, peak = run_process(run, cwd, env)
        if cohort:
            # Keep the verification process out of every measured turn.
            with cohort["lock"]:
                cohort["intervals"].append((start, end))
            cohort["barrier"].wait(timeout=65)
        if len(server.calls) != 1:
            raise RuntimeError("Expected one model request for the benchmark turn")
        received, sending, tools = server.calls[0]
        restore_start, _, restore_end, _ = run_process(replay, cwd, env)
        if len(server.calls) != 1:
            raise RuntimeError("Restoration issued an unexpected model request")
        return {"engine": engine, "process_to_model_request_ms": ms(received - start),
                "fixture_service_ms": ms(sending - received),
                "fixture_send_to_first_text_ms": ms(first - sending),
                "process_to_first_text_ms": ms(first - start), "turn_process_ms": ms(end - start),
                "turn_process_peak_rss_bytes": peak, "restore_process_ms": ms(restore_end - restore_start),
                "tools_advertised": tools, "tool_calls": 0}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--engine", choices=("both", "native", "legacy"), default="both")
    parser.add_argument("--root", type=Path, default=Path.cwd(), help="Native checkout")
    parser.add_argument("--legacy-root", type=Path, help="Node 24 checkout with npm ci installed")
    parser.add_argument("--native", type=Path, help="Path to a built release binary")
    parser.add_argument("--runs", type=int, default=3, choices=range(1, 101), metavar="1..100")
    parser.add_argument("--parallel", type=int, choices=range(1, 9), default=1,
                        metavar="1..8", help="Independent fresh sessions in each timed cohort")
    args = parser.parse_args()
    args.native = args.native or args.root / "target/release" / ("athena-native.exe" if os.name == "nt" else "athena-native")
    args.legacy_root = args.legacy_root or args.root
    engines = ["native", "legacy"] if args.engine == "both" else [args.engine]
    samples = []
    groups = []
    with ExitStack() as stack:
        servers = []
        for _ in range(args.parallel):
            server = stack.enter_context(ThreadingHTTPServer(("127.0.0.1", 0), ModelFixture))
            server.calls = []
            worker = threading.Thread(target=server.serve_forever, daemon=True)
            worker.start()
            stack.callback(worker.join)
            stack.callback(server.shutdown)
            servers.append(server)
        pool = stack.enter_context(ThreadPoolExecutor(max_workers=args.parallel))
        for trial in range(args.runs):
            for engine in (engines if trial % 2 == 0 else reversed(engines)):
                if args.parallel == 1:
                    samples.append({"trial": trial + 1, **sample(engine, args, servers[0])})
                    continue
                cohort = {"barrier": threading.Barrier(args.parallel), "intervals": [], "lock": threading.Lock()}
                def measured(endpoint):
                    try:
                        return sample(engine, args, endpoint, cohort)
                    except Exception:
                        cohort["barrier"].abort()
                        raise
                for index, result in enumerate(pool.map(measured, servers), 1):
                    samples.append({"trial": trial + 1, "session": index, **result})
                duration = max(end for _, end in cohort["intervals"]) - min(start for start, _ in cohort["intervals"])
                groups.append({"trial": trial + 1, "engine": engine, "sessions": args.parallel,
                               "makespan_ms": ms(duration), "turns_per_second": round(args.parallel / duration, 3)})
    print(json.dumps({"scenario": "one cold text turn, one cold restore",
                      "model_source": "loopback protocol fixture", "platform": platform.platform(),
                      "architecture": platform.machine(), "fixture_delay_ms": ms(DELAY),
                      "parallel_sessions": args.parallel, "cohorts": groups,
                      "unmeasured": {"idle_rss_bytes": None, "tool_overhead_ms": None,
                                     "concurrent_agents": None, "installer_bytes": None,
                                     "live_model_latency_ms": None}, "samples": samples}, indent=2))


if __name__ == "__main__":
    main()
