#!/usr/bin/env python3
"""Compare the shipped Rust and JavaScript CSV workers at one stdio MCP boundary."""
import argparse
from datetime import datetime, timezone
from hashlib import sha256
import json
from pathlib import Path
import platform
from shutil import which
from statistics import median
import subprocess
import tempfile
from threading import Timer
from time import perf_counter_ns

PROTOCOL = "2025-06-18"
SERVER = "athena-measurements"
TOOL = "calculate_csv"
COLUMN = "voltage"
CSV = (b'condition,voltage,aux\n"baseline, quoted",2,100\ntrial,4,200\n'
       b'negative,-4,300\nzero,0,400\npeak,8,500\nmissing,,600\n'
       b'invalid,text,700\nscientific,2e0,800\n')
SCHEMA = {"type": "object", "properties": {"column": {"type": "string", "minLength": 1,
                                                        "maxLength": 256}},
          "additionalProperties": False}
SUMMARY = {"schemaVersion": 1, "rowCount": 8, "columns": ["condition", "voltage", "aux"],
           "statistics": [{"column": COLUMN, "count": 6, "missing": 1, "nonNumeric": 1,
                           "min": -4, "max": 8, "mean": 2}]}
PHASES = ("launch_to_initialize_ms", "tools_list_ms", "tools_call_ms", "launch_to_exit_ms",
          "stage_to_verified_ms")


def ms(earlier, later):
    return round((later - earlier) / 1_000_000, 3)


def send(child, method, params, request_id=None):
    request = {"jsonrpc": "2.0", "method": method, "params": params}
    if request_id is not None:
        request["id"] = request_id
    child.stdin.write(json.dumps(request, separators=(",", ":")).encode() + b"\n")
    child.stdin.flush()


def exchange(child, method, params, request_id):
    start = perf_counter_ns()
    send(child, method, params, request_id)
    data = child.stdout.readline(8193)
    received = perf_counter_ns()
    if not data.endswith(b"\n") or len(data) > 8192:
        raise RuntimeError(f"Invalid or missing {method} response")
    reply = json.loads(data)
    if reply["jsonrpc"] != "2.0" or reply["id"] != request_id or "error" in reply:
        raise RuntimeError(f"Unexpected {method} response: {reply}")
    return reply["result"], start, received


def sample(command):
    staged = perf_counter_ns()
    with tempfile.TemporaryDirectory(prefix="athena-csv-mcp-bench-") as directory:
        work = Path(directory)
        (work / "input.csv").write_bytes(CSV)
        with tempfile.TemporaryFile() as errors:
            launch = perf_counter_ns()
            with subprocess.Popen(command, cwd=work, env={}, stdin=subprocess.PIPE,
                                  stdout=subprocess.PIPE, stderr=errors) as child:
                deadline = Timer(10, child.kill)
                deadline.start()
                try:
                    init, _, init_end = exchange(child, "initialize", {
                        "protocolVersion": PROTOCOL, "capabilities": {},
                        "clientInfo": {"name": "athena-benchmark", "version": "1.0.0"},
                    }, 1)
                    if init != {"protocolVersion": PROTOCOL, "capabilities": {"tools": {}},
                                "serverInfo": {"name": SERVER, "version": "1.0.0"}}:
                        raise RuntimeError(f"Unexpected server identity: {init}")
                    send(child, "notifications/initialized", {})
                    listing, list_start, list_end = exchange(child, "tools/list", {}, 2)
                    if listing != {"tools": [{"name": TOOL, "inputSchema": SCHEMA,
                                               "description": "Summarize numeric measurements in the granted CSV."}]}:
                        raise RuntimeError(f"Unexpected CSV tool listing: {listing}")
                    result, call_start, call_end = exchange(child, "tools/call", {
                        "name": TOOL, "arguments": {"column": COLUMN},
                    }, 3)
                    if result.get("isError"):
                        raise RuntimeError(f"CSV calculation failed: {result}")
                    receipt = result["structuredContent"]
                    content = result["content"]
                    if len(content) != 1 or content[0]["type"] != "text" or json.loads(content[0]["text"]) != receipt:
                        raise RuntimeError("The textual and structured receipts must match")
                    child.stdin.close()
                    status = child.wait(timeout=10)
                    exited = perf_counter_ns()
                    if status != 0 or child.stdout.read(1):
                        errors.seek(0)
                        raise RuntimeError(f"Worker shutdown failed (status {status}): {errors.read(1000)!r}")
                finally:
                    deadline.cancel()
                    if child.poll() is None:
                        child.kill()
        output = (work / "statistics.json").read_bytes()
        digest = sha256(output).hexdigest()
        summary = json.loads(output)
        if receipt != {"filename": "statistics.json", "rowCount": 8, "sha256": digest} or summary != SUMMARY:
            raise RuntimeError(f"Full CSV output or SHA-256 did not match: {summary}")
        if (work / "input.csv").read_bytes() != CSV:
            raise RuntimeError("The worker changed its staged input")
        verified = perf_counter_ns()
        return {"launch_to_initialize_ms": ms(launch, init_end),
                "tools_list_ms": ms(list_start, list_end),
                "tools_call_ms": ms(call_start, call_end),
                "launch_to_exit_ms": ms(launch, exited),
                "stage_to_verified_ms": ms(staged, verified),
                "output_sha256": digest, "output_bytes": len(output)}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--source", required=True, type=Path, help="Source checkout for the shipped legacy worker")
    parser.add_argument("--native", required=True, type=Path, help="Release native CLI from the selected revision")
    parser.add_argument("--revision", required=True, help="Git revision used for both workers")
    parser.add_argument("--pairs", type=int, default=8, choices=range(3, 21), metavar="3..20")
    args = parser.parse_args()
    native = args.native.resolve(strict=True)
    legacy = (args.source / "runtime/csv-worker.mjs").resolve(strict=True)
    node = which("node")
    if node is None:
        parser.error("node must be installed")
    commands = {"native": [str(native), "internal-csv-mcp"], "legacy": [node, str(legacy)]}
    engines = list(commands)
    warmup = [{"engine": engine, **sample(commands[engine])} for engine in engines]
    samples = []
    for pair in range(1, args.pairs + 1):
        for engine in (engines if pair % 2 else reversed(engines)):
            samples.append({"pair": pair, "engine": engine, **sample(commands[engine])})
    medians = {engine: {phase: round(median(row[phase] for row in samples if row["engine"] == engine), 3)
                       for phase in PHASES} for engine in engines}
    print(json.dumps({
        "schema_version": 1, "captured_at_utc": datetime.now(timezone.utc).isoformat(timespec="seconds"),
        "revision_both_workers": args.revision, "platform": platform.platform(),
        "node": subprocess.check_output([node, "--version"], text=True).strip(),
        "native_binary_sha256": sha256(native.read_bytes()).hexdigest(),
        "legacy_worker_source_sha256": sha256(legacy.read_bytes()).hexdigest(),
        "workload": {"protocol": PROTOCOL, "server": SERVER, "tool": TOOL, "arguments": {"column": COLUMN},
                     "input_utf8": CSV.decode(), "input_bytes": len(CSV), "input_sha256": sha256(CSV).hexdigest(),
                     "verified_full_output": SUMMARY},
        "method": [
            "Common Python stdio client and identical MCP requests. Fresh private staged CSV and fresh worker process per sample. One warmup per engine excluded, then serialized alternating pairs.",
            "Launch to initialize includes worker startup. List and call each start before sending the complete JSON-RPC request and end when the full reply line is received. Launch to exit includes EOF shutdown and reaping.",
            "Stage to verified starts before private directory creation and ends after worker exit, reading and validating the entire statistics.json, and matching its SHA-256 receipt. Temporary directory removal is outside the timer.",
            "The parsed full output contract and tool schema match. Each worker attests its exact output bytes; JSON serialization can differ even when every field and number is equal.",
            "This measures shipped worker processes through a common stdio client. Production host clients, grants, project publication, agent routing, model inference and model-selected tool overhead are outside this boundary. No model or network call was made.",
            "Single machine, eight-row synthetic CSV, warm filesystem caches and mixed background system activity. These timings cannot establish larger-dataset or full host performance.",
        ],
        "warmups_excluded": warmup, "paired_trials": args.pairs, "medians_ms": medians, "samples": samples,
    }, indent=2))


if __name__ == "__main__":
    main()
