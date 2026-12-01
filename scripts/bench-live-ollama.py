#!/usr/bin/env python3
"""Pair fresh Athena processes against one warmed, strictly loopback Ollama model."""
import argparse
from datetime import datetime, timezone
from hashlib import sha256
from http.client import HTTPConnection
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
import json
import os
from pathlib import Path
import platform
import runpy
from statistics import median
import subprocess
import tempfile
import threading
import time

MODEL = "qwen3:0.6b"
PROMPT = "Respond with exactly this plain-text sentence and nothing else: Athena benchmark marker 47291."
REQUEST = {
    "model": MODEL,
    "messages": [{"role": "user", "content": PROMPT}],
    "stream": True,
    "think": False,
    "keep_alive": "10m",
    "truncate": False,
    "shift": False,
    "options": {"temperature": 0, "seed": 47291, "num_predict": 48, "num_ctx": 2048},
}


def encode(value):
    return json.dumps(value, separators=(",", ":")).encode()


def upstream(port, path, body=None):
    conn = HTTPConnection("127.0.0.1", port, timeout=30)
    try:
        conn.request("POST" if body is not None else "GET", path, body,
                     {"Content-Type": "application/json"})
        response = conn.getresponse()
        if response.status != 200:
            raise RuntimeError(f"Ollama returned HTTP {response.status} for {path}")
        return response.read()
    finally:
        conn.close()


class Relay(BaseHTTPRequestHandler):
    def log_message(self, *_):
        pass

    def do_POST(self):
        body = self.rfile.read(int(self.headers["Content-Length"]))
        if self.path == "/api/show":
            if json.loads(body)["model"] != MODEL:
                raise RuntimeError("Unexpected discovery request")
            metadata = upstream(self.server.ollama_port, self.path, body)
            self.send_response(200)
            self.send_header("Content-Type", "application/json")
            self.send_header("Content-Length", str(len(metadata)))
            self.end_headers()
            self.wfile.write(metadata)
            return
        if self.path not in ("/api/chat", "/v1/chat/completions"):
            self.send_error(404)
            return
        request = json.loads(body)
        users = [m["content"] for m in request["messages"] if m["role"] == "user"]
        if len(users) == 1 and isinstance(users[0], list):
            users = ["".join(part["text"] for part in users[0] if part["type"] == "text")]
        if not request.get("stream") or request.get("model") != MODEL or users != [PROMPT]:
            self.send_error(400, "Unexpected model, streaming flag or user prompt")
            return
        legacy = self.path == "/v1/chat/completions"
        call = {"engine": "legacy" if legacy else "native", "content": "",
                "original_system_messages": sum(m["role"] == "system" for m in request["messages"]),
                "original_tools": len(request.get("tools") or []), "finished": False}
        self.server.calls.append(call)
        conn = HTTPConnection("127.0.0.1", self.server.ollama_port, timeout=30)
        try:
            call["dispatch"] = time.perf_counter()
            conn.request("POST", "/api/chat", encode(REQUEST), {"Content-Type": "application/json"})
            response = conn.getresponse()
            if response.status != 200:
                self.send_error(502, "Ollama rejected the controlled request")
                return
            self.send_response(200)
            self.send_header("Content-Type", "text/event-stream" if legacy else "application/x-ndjson")
            self.end_headers()

            def emit(delta, reason=None, usage=None):
                chunk = {"id": "athena-live-bench", "object": "chat.completion.chunk",
                         "created": 1, "model": MODEL,
                         "choices": [{"index": 0, "delta": delta, "finish_reason": reason}]}
                if usage is not None:
                    chunk["choices"] = []
                    chunk["usage"] = usage
                self.wfile.write(b"data: " + encode(chunk) + b"\n\n")
                self.wfile.flush()

            for raw in response:
                arrival = time.perf_counter()
                frame = json.loads(raw)
                message = frame.get("message", {})
                if frame.get("error") or message.get("tool_calls") or message.get("thinking"):
                    raise RuntimeError("Unexpected Ollama error, tool or thinking delta")
                content = message.get("content", "")
                if content:
                    call.setdefault("first_content", arrival)
                    if content.strip():
                        call.setdefault("first_visible", arrival)
                    call["content"] += content
                if frame.get("done"):
                    if frame.get("done_reason") != "stop" or not call["content"].strip():
                        raise RuntimeError("Ollama did not complete a visible text response")
                    for key in ("load_duration", "prompt_eval_count", "eval_count"):
                        call[key] = frame.get(key)
                    call["finished"] = True
                if not legacy:
                    self.wfile.write(raw)
                    self.wfile.flush()
                else:
                    if content:
                        emit({"role": "assistant", "content": content})
                    if call["finished"]:
                        emit({}, "stop")
                        emit({}, usage={"prompt_tokens": call["prompt_eval_count"],
                                        "completion_tokens": call["eval_count"],
                                        "total_tokens": call["prompt_eval_count"] + call["eval_count"]})
                        self.wfile.write(b"data: [DONE]\n\n")
                        self.wfile.flush()
                if call["finished"]:
                    return
        finally:
            conn.close()


def read_process(command, cwd, env):
    with tempfile.TemporaryFile() as stderr:
        start = time.perf_counter()
        with subprocess.Popen(command, cwd=cwd, env=env, stdout=subprocess.PIPE,
                              stderr=stderr, stdin=subprocess.DEVNULL) as child:
            timeout = threading.Timer(45, child.kill)
            timeout.start()
            stdout = bytearray()
            fragments = []
            first_visible = None
            completed = False
            try:
                for line in child.stdout:
                    observed = time.perf_counter()
                    stdout.extend(line)
                    record = json.loads(line)
                    if record["kind"] == "model.text_delta":
                        content = record["payload"]["text"]
                        fragments.append(content)
                        if content.strip() and first_visible is None:
                            first_visible = observed
                    completed |= record["kind"] == "run.completed"
                status = child.wait()
            except Exception:
                child.kill()
                raise
            finally:
                timeout.cancel()
            if status != 0 or not completed or first_visible is None:
                stderr.seek(0)
                raise RuntimeError(f"Incomplete text run (status {status}): {stderr.read(1500)!r}")
    return start, first_visible, "".join(fragments), bytes(stdout)


def sample(args, server, driver, normalize_ms, engine):
    with tempfile.TemporaryDirectory(prefix="athena-live-turn-") as data:
        env = {name: os.environ[name] for name in ("PATH", "TMPDIR", "LANG", "LC_ALL") if name in os.environ}
        env.update(HOME=data, XDG_CONFIG_HOME=data, XDG_DATA_HOME=data, XDG_CACHE_HOME=data)
        endpoint = f"http://127.0.0.1:{server.server_port}"
        if engine == "native":
            base = [str(args.native), "--endpoint", endpoint]
            session = ["--db", str(Path(data, "native", "session.db")), "--session", "bench"]
            run = base + ["run", *session, "--model", MODEL, "--prompt", PROMPT, "--no-tools"]
            replay = base + ["replay", *session]
        else:
            env.update(ATHENA_ENDPOINT=endpoint + "/v1", ATHENA_MODEL=MODEL)
            base = ["node", "--input-type=module", "-e", driver]
            run = base + ["run", data, PROMPT]
            replay = base + ["replay", data, PROMPT]
        server.calls.clear()
        launch, first_text, text, journal = read_process(run, args.source, env)
        if len(server.calls) != 1:
            raise RuntimeError("Expected one inference request per live turn")
        call = server.calls[0]
        if call["engine"] != engine or not call["finished"] or call["content"] != text:
            raise RuntimeError("Client text did not exactly match the real Ollama stream")
        _, _, restored, replay_journal = read_process(replay, args.source, env)
        if len(server.calls) != 1 or restored != text or (engine == "native" and journal != replay_journal):
            raise RuntimeError("Persisted replay differed from the live run or issued inference")
        return {"engine": engine, "launch_to_visible_ms": normalize_ms(first_text - launch),
                "launch_to_ollama_dispatch_ms": normalize_ms(call["dispatch"] - launch),
                "warm_ollama_to_first_content_ms": normalize_ms(call["first_content"] - call["dispatch"]),
                "relay_first_visible_to_stdout_ms": normalize_ms(first_text - call["first_visible"]),
                "ollama_load_ms": round(call["load_duration"] / 1e6, 3),
                "prompt_tokens_reported": call["prompt_eval_count"], "output_tokens_reported": call["eval_count"],
                "answer": text, "text_sha256": sha256(text.encode()).hexdigest(),
                "original_system_messages": call["original_system_messages"],
                "original_tools": call["original_tools"], "replay_exact": True}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--source", required=True, type=Path, help="Checkout or archive with locked Pi dependencies installed")
    parser.add_argument("--native", required=True, type=Path, help="Release native CLI built from the source revision")
    parser.add_argument("--revision", required=True, help="Exact revision used for both builds")
    parser.add_argument("--port", type=int, default=21434, help="Port of the existing loopback Ollama service")
    parser.add_argument("--pairs", type=int, choices=range(3, 9), default=4)
    args = parser.parse_args()
    args.native = args.native.resolve(strict=True)
    args.source = args.source.resolve(strict=True)
    fixture = runpy.run_path(str(args.source / "scripts/bench-native-engine.py"))
    pi_package = "node_modules/@earendil-works/pi-coding-agent"
    lock = json.loads((args.source / "package-lock.json").read_text())
    pi_version = json.loads((args.source / pi_package / "package.json").read_text())["version"]
    if pi_version != lock["packages"][pi_package]["version"]:
        raise RuntimeError("The installed Pi package differs from the source lockfile")

    version = json.loads(upstream(args.port, "/api/version"))["version"]
    model = next(model for model in json.loads(upstream(args.port, "/api/tags"))["models"] if model["name"] == MODEL)
    samples = []
    warmups = []
    with ThreadingHTTPServer(("127.0.0.1", 0), Relay) as server:
        server.ollama_port = args.port
        server.calls = []
        worker = threading.Thread(target=server.serve_forever, daemon=True)
        worker.start()
        try:
            def run(engine):
                return sample(args, server, fixture["PI_DRIVER"], fixture["ms"], engine)

            for engine in ("native", "legacy"):
                warmups.append(run(engine))
            resident = json.loads(upstream(args.port, "/api/ps"))["models"]
            if not any(item["digest"] == model["digest"] for item in resident):
                raise RuntimeError("The requested model was not resident after warmup")
            for pair in range(1, args.pairs + 1):
                engines = ("native", "legacy") if pair % 2 else ("legacy", "native")
                for engine in engines:
                    samples.append({"pair": pair, **run(engine)})
        finally:
            server.shutdown()
            worker.join()

    medians = {}
    metrics = ["launch_to_visible_ms", "launch_to_ollama_dispatch_ms", "warm_ollama_to_first_content_ms",
               "relay_first_visible_to_stdout_ms", "ollama_load_ms"]
    for engine in ("native", "legacy"):
        medians[engine] = {key: round(median(row[key] for row in samples if row["engine"] == engine), 3)
                           for key in metrics}
    answers = sorted({row.pop("answer") for row in [*samples, *warmups]})
    print(json.dumps({
        "schema_version": 1, "captured_at_utc": datetime.now(timezone.utc).isoformat(timespec="seconds"),
        "revision_both_engines": args.revision, "platform": platform.platform(),
        "node": subprocess.check_output(["node", "--version"], text=True).strip(),
        "pi_coding_agent": pi_version,
        "native_build": "cargo build --release --offline --locked -p athena-cli",
        "native_binary_sha256": sha256(args.native.read_bytes()).hexdigest(),
        "ollama": {"version": version, "host": f"127.0.0.1:{args.port}", "model": MODEL,
                   "model_digest": model["digest"], "quantization": model["details"]["quantization_level"],
                   "resident_after_warmup": True},
        "canonical_upstream_request": REQUEST,
        "method": [
            "One discarded live warmup and exact restore per engine, then alternating sequential fresh-process pairs.",
            "Both engines use the same loopback relay and identical Ollama /api/chat request bytes. The relay removes client-specific system prompts and tool definitions, passes upstream NDJSON to native, and converts real chunks to compatible SSE for Pi.",
            "Launch latency starts immediately before spawning the CLI or existing Pi session driver and ends when its first non-whitespace text event is read on stdout.",
            "Warm first content starts before the relay dispatches the real upstream HTTP request and ends when it reads the first nonempty assistant content line. It includes loopback HTTP and server handling. The wire exposes content chunks, so the measurement does not isolate single-token generation.",
            "Both fresh replay processes returned exact answer bytes with no inference request. Native also reproduced its full live NDJSON byte-for-byte.",
            "One machine and text-only prompt, resident Ollama with prompt-cache reuse permitted, and warm OS caches. The harness runs turns sequentially; background system activity is uncontrolled. Relay timings do not represent full desktop startup, cold model load, or general provider performance.",
        ],
        "warmups_excluded": warmups, "paired_trials": args.pairs,
        "medians_ms": medians, "observed_answers": answers, "samples": samples,
    }, indent=2))


if __name__ == "__main__":
    main()
