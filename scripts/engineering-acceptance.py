#!/usr/bin/env python3
"""Exercise installed engineering tools through the native CLI in an isolated workspace."""
import argparse
import csv
import hashlib
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
import json
import math
from pathlib import Path
import platform
import signal
import sqlite3
import struct
import subprocess
import sys
from threading import Thread
import time
import uuid


class Workspace:
    def __init__(self, args):
        self.exe = args.native
        self.root = args.workspace.resolve()
        self.root.mkdir(mode=0o700, parents=True, exist_ok=True)
        self.db = self.root / "workspace.sqlite"
        self.results = {}
        self.artifacts = args.evidence.resolve() if args.evidence else None
        self.idempotency = uuid.uuid4().hex
        self.measurements = {}
        self.datasets = {}
        project_file = self.root / "project.json"
        if project_file.exists():
            project = json.loads(project_file.read_text())
        else:
            project = self.command("research", "project", "--db", self.db, "--name", "Engineering acceptance")
            project_file.write_text(json.dumps(project))
        self.project = project["selectedProjectId"]
        self.scope = ["--db", self.db, "--project", self.project]
        self.session = self.command("bot", "session", *self.scope, "--name", "Live scientific tools")["selectedSessionId"]

    def command(self, *arguments, error=None):
        invocation = [str(self.exe), *map(str, arguments)]
        run = subprocess.run(invocation, capture_output=True, text=True, timeout=800, check=False)
        if error:
            assert run.returncode and json.loads(run.stderr)["code"] == error, run.stderr
            return None
        if run.returncode:
            raise RuntimeError(f"{arguments[:2]}: {run.stderr.strip()}")
        return json.loads(run.stdout)

    def use(self, plugin, python=None, executable=None):
        before = time.monotonic()
        info = self.command("plugin", "list", *self.scope, "--query", plugin)[0]
        self.measurements[f"{plugin} discovery ms"] = round(1000 * (time.monotonic() - before), 1)
        pin = info["manifest"]["plugin"]
        assert pin["id"] == plugin
        if info["state"] == "not_installed":
            options = ["--executable", executable] if executable else ["--python", python]
            before = time.monotonic()
            info = self.command("plugin", "install", *self.scope, "--plugin", plugin, *options, "--approve-install")
            self.measurements[f"{plugin} installation ms"] = round(1000 * (time.monotonic() - before), 1)
        if info["state"] != "permission_required":
            assert info["state"] in {"installed", "disabled"}, info["diagnostic"]
            revision = info["policy"]["revision"] if info["policy"] else 0
            self.command("plugin", "configure", *self.scope, "--plugin", plugin, "--sha256", pin["sha256"],
                         "--revision", revision, "--enabled", "true")
        return pin

    def freeze(self, name, path, format_):
        receipt = self.command("tool", "import", *self.scope, "--name", name, "--file", path, "--format", format_)
        return self.pin(receipt)

    @staticmethod
    def pin(receipt):
        return {key: receipt[key] for key in ("name", "version", "sha256")}

    def invoke(self, label, plugin, tool, parameters, inputs=(), timeout=None, status="completed"):
        invocation = {"plugin": plugin, "toolId": tool, "parameters": parameters, "inputs": list(inputs),
                      "timeoutMs": timeout, "idempotencyKey": f"{self.idempotency}-{label}"}
        request = self.root / f"{label}-request.json"
        request.write_text(json.dumps(invocation))
        command = ["plugin", "run", *self.scope, "--session", self.session, "--request", request]
        preview = self.command(*command)
        assert preview["status"] == "approval_required"
        result = self.command(*command, "--approve-local-process")
        assert result["status"] == status, (label, result["errorCode"], result["verification"])
        assert self.command(*command) == result
        if status == "completed":
            assert result["verification"] and all(check["passed"] for check in result["verification"])
            self.save_artifacts(label, result)
        else:
            assert not result["files"]
        self.results[label] = result
        return result

    def save_artifacts(self, label, result):
        # Read bytes from this disposable test workspace and independently check the Rust receipt.
        with sqlite3.connect(self.db) as db:
            for artifact in result["files"]:
                assert artifact["project"] == self.project
                assert artifact["session"] == self.session
                assert artifact["run"] == result["request"]["runId"]
                (data,) = db.execute(
                    "SELECT bytes FROM native_publications WHERE project=? AND name=? AND version=?",
                    (self.project, artifact["name"], artifact["version"]),
                ).fetchone()
                assert len(data) == artifact["size"]
                assert hashlib.sha256(data).hexdigest() == artifact["sha256"]
                if self.artifacts:
                    self.artifacts.mkdir(parents=True, exist_ok=True)
                    name = artifact["name"].removeprefix(f"engineering-{result['executionId']}-")
                    (self.artifacts / f"{label}-{name}").write_bytes(data)

    def verify_restart(self):
        records = self.command("plugin", "status", *self.scope, "--session", self.session)
        history = {item["executionId"]: item for item in records}
        assert all(history.get(item["executionId"]) == item for item in self.results.values())
        return records


def signal_file(workspace, name, rate, frequencies, count):
    path = workspace.root / name
    with path.open("w", newline="") as file:
        writer = csv.writer(file)
        writer.writerow(["sample", "signal"])
        for sample in range(count):
            writer.writerow([sample, sum(math.sin(2 * math.pi * f * sample / rate) for f in frequencies)])
    return workspace.freeze(name, path, "csv")


def nifti_file(workspace):
    path = workspace.root / "reference.nii"
    hdr = bytearray(352)
    struct.pack_into("<i", hdr, 0, 348)
    struct.pack_into("<8h", hdr, 40, 3, 4, 3, 2, 1, 1, 1, 1)
    struct.pack_into("<hh", hdr, 70, 4, 16)
    struct.pack_into("<8f", hdr, 76, 1, 2, 3, 4, 0, 0, 0, 0)
    struct.pack_into("<f", hdr, 108, 352)
    hdr[123] = 10  # millimetres and seconds
    hdr[344:348] = b"n+1\x00"
    path.write_bytes(hdr + struct.pack("<24h", *range(24)))
    return workspace.freeze("reference.nii", path, "nifti")


def scientific(workspace, python):
    pin = workspace.use("scientific-python", python)
    benchmark = workspace.invoke("scientific-benchmark", pin, "benchmark", {})
    data = benchmark["structuredContent"]
    assert data["matrix"] == [[58, 64], [139, 154]]
    assert abs(data["odeFinal"] - math.exp(-2)) < 1e-8
    assert data["fftPeakHz"] == 32 and data["mean"] == 5
    assert abs(data["sampleStd"] - math.sqrt(20/3)) < 1e-12
    assert data["derivative"] == "3*x**2 + 2" and data["integral"] == "x**4/4 + x**2"
    path = workspace.root / "observations.csv"
    path.write_text("sample,value\n1,2\n2,4\n3,\n4,6\n5,8\n")
    pin_csv = workspace.freeze("observations.csv", path, "csv")
    summary = workspace.invoke("csv", pin, "summarize_csv", {"column": "value"}, [pin_csv])
    assert summary["structuredContent"]["missingCount"] == 1
    assert summary["structuredContent"]["mean"] == 5
    workspace.invoke("deadline", pin, "benchmark", {}, timeout=1, status="timed_out")
    if sys.platform == "linux":
        cancel_science(workspace, pin)


def cancel_science(workspace, plugin):
    key = f"{workspace.idempotency}-cancel"
    invocation = {"plugin":plugin,"toolId":"benchmark","parameters":{},"inputs":[],"timeoutMs":None,
                  "idempotencyKey":key}
    request = workspace.root / "cancel-request.json"
    request.write_text(json.dumps(invocation))
    with subprocess.Popen([str(workspace.exe),"plugin","run",*map(str,workspace.scope),"--session",workspace.session,
                           "--request",str(request),"--approve-local-process"],
                          stdout=subprocess.PIPE,stderr=subprocess.PIPE,text=True) as worker:
        try:
            with sqlite3.connect(workspace.db, isolation_level=None) as db:
                deadline = time.monotonic() + 10
                while time.monotonic() < deadline and worker.poll() is None:
                    row = db.execute("SELECT result FROM native_engineering_executions WHERE project=? AND session=? AND idempotency_key=?",
                                     (workspace.project,workspace.session,key)).fetchone()
                    children = subprocess.run(["ps", "-o", "pid=", "--ppid", str(worker.pid)],
                                              capture_output=True, text=True, check=False).stdout.split()
                    if children and row and json.loads(row[0])["status"] == "running":
                        break
                    time.sleep(0.02)
                else:
                    raise AssertionError("worker did not enter the running state")
            started = time.monotonic()
            worker.send_signal(signal.SIGINT)
            stdout, stderr = worker.communicate(timeout=10)
        finally:
            if worker.poll() is None:
                worker.kill()
                worker.wait()
    assert worker.returncode == 0, stderr
    assert all(not Path(f"/proc/{child}").exists() for child in children)
    result = json.loads(stdout)
    assert result["status"] == "cancelled" and not result["files"]
    workspace.results["cancel"] = result
    workspace.measurements["cancel CLI latency ms"] = round(1000 * (time.monotonic() - started),1)


def biomedical(workspace, python, emg):
    pin = workspace.use("biomedical-python", python)
    workspace.invoke("ecg", pin, "ecg_benchmark", {"bpm": 72})
    workspace.invoke("wfdb", pin, "wfdb_benchmark", {})
    eeg = signal_file(workspace, "eeg-reference.csv", 256, [16], 1024)
    psd = workspace.invoke("eeg", pin, "eeg_psd", {
        "column": "signal", "unit": "uV", "samplingHz": 256, "timeOriginSeconds": 0, "startSample": 0, "endSample": 1024,
    }, [eeg])
    assert psd["structuredContent"]["peakHz"] == 16
    image = workspace.invoke("nifti", pin, "nifti_slice", {"index": 1}, [nifti_file(workspace)])
    assert image["structuredContent"]["sliceMean"] == 17.5
    if emg:
        path = workspace.root / "public-emg.csv"
        source = emg.read_bytes()
        # Preserve a contiguous documented interval from the public recording.
        first, end = 1024, 5120
        rows = source.splitlines()[first:end]
        origin = (first + 1) / 4000
        assert len(rows) == end - first
        with path.open("w") as dest:
            dest.write("time_s,signal\n")
            for index, line in enumerate(rows):
                t, value = map(float, line.split())
                assert abs(t - (origin + index / 4000)) < 1e-10
                dest.write(f"{t},{value}\n")
        workspace.datasets["emg"] = {"sourceSha256":hashlib.sha256(source).hexdigest(),
                                     "firstSourceSample":first,"endSourceSample":end,"samplingHz":4000,"unit":"mV"}
        raw = workspace.freeze("physionet-emg.csv", path, "csv")
        args = {"column": "signal", "unit": "mV", "samplingHz": 4000, "timeOriginSeconds": origin,
                "startSample": 0, "endSample": 2048}
        workspace.invoke("public-emg", pin, "emg_features", args, [raw])
        args["startSample"], args["endSample"] = 2048, 4096
        workspace.invoke("public-emg-selection", pin, "emg_features", args, [raw])


def circuits(workspace, executable, kicad, python):
    pin = workspace.use("ngspice", executable=executable)
    args = {"resistanceOhms": 1000, "capacitanceFarads": 1e-6}
    first = workspace.invoke("rc-low-pass", pin, "rc_analysis", args)
    second = workspace.invoke("rc-variant", pin, "rc_analysis", {**args, "resistanceOhms":2000})
    assert abs(first["structuredContent"]["cutoffHz"] - 2 * second["structuredContent"]["cutoffHz"]) < 1e-10
    plots = workspace.use("scientific-python",python)
    curve = next(file for file in first["files"] if file["name"].endswith("-bode.csv"))
    for kind, column, unit in [("magnitude","magnitude_db","dB"), ("phase","phase_degrees","degrees")]:
        result = workspace.invoke(f"bode-{kind}",plots,"plot_csv",{
            "xColumn":"frequency_hz","yColumn":column,"xUnit":"Hz","yUnit":unit,"xScale":"log",
        },[workspace.pin(curve)])
        assert result["structuredContent"]["points"] == first["structuredContent"]["acPoints"]
    pin = workspace.use("kicad", executable=kicad)
    board = workspace.root / "reference.kicad_pcb"
    board.write_text('''(kicad_pcb
 (version 20241229) (generator "pcbnew") (general (thickness 1.6)) (paper "A4")
 (layers (0 "F.Cu" signal) (31 "B.Cu" signal) (44 "Edge.Cuts" user))
 (setup (pad_to_mask_clearance 0))
 (gr_rect (start 10 10) (end 30 20) (stroke (width 0.05) (type default)) (fill no)
   (layer "Edge.Cuts") (uuid "87ad48dd-09f6-44f3-8dfa-93953ea364a9")))''')
    schematic = workspace.root / "reference.kicad_sch"
    schematic.write_text('''(kicad_sch (version 20250114) (generator "eeschema")
 (uuid "97bd48dd-09f6-44f3-8dfa-93953ea364a9") (paper "A4") (lib_symbols)
 (junction (at 25.4 25.4) (diameter 0) (color 0 0 0 0) (uuid "87ad48dd-09f6-44f3-8dfa-93953ea364a8"))
 (sheet_instances (path "/" (page "1"))))''')
    for label, tool, path, format_ in [
        ("kicad-drc","pcb_drc",board,"ki-cad-pcb"),
        ("kicad-erc","schematic_erc",schematic,"ki-cad-schematic"),
    ]:
        source = workspace.freeze(path.name,path,format_)
        report = workspace.invoke(label,pin,tool,{},[source])
        assert report["structuredContent"] == {"violations":0,"rulesPassed":True}


def geometry(workspace, python):
    cad = workspace.use("cadquery", python)
    args = {"lengthMm":40,"widthMm":25,"heightMm":10,"diameterMm":6}
    part = workspace.invoke("drilled-block", cad, "drilled_block", args)
    variant = workspace.invoke("drilled-variant", cad, "drilled_block", {**args, "diameterMm": 8})
    assert variant["structuredContent"]["volumeMm3"] < part["structuredContent"]["volumeMm3"]
    mesh = workspace.use("gmsh-scipy", python)
    for label, design, size in [("mesh", part, 5), ("mesh-refined", part, 3), ("mesh-variant", variant, 5)]:
        source = next(file for file in design["files"] if file["media_type"] == "model/step")
        result = workspace.invoke(label, mesh, "mesh_step", {"sizeMm": size}, [workspace.pin(source)])
        tetra = next(file for file in result["files"] if file["media_type"] == "application/x-gmsh")
        solve = workspace.invoke(f"{label}-elasticity", mesh, "uniaxial_elasticity",
                                 {"youngModulusMpa":70000,"poissonRatio":0.3,"strain":0.001},
                                 [workspace.pin(tetra)])
        assert abs(solve["structuredContent"]["meanAxialStressMpa"] - 70) < 1e-6
    assert workspace.results["mesh-refined"]["structuredContent"]["elements"] > workspace.results["mesh"]["structuredContent"]["elements"]
    workspace.invoke("heat", mesh, "steady_heat_rod", {"leftCelsius":20,"rightCelsius":100,"nodes":101})


def machine_learning(workspace, python):
    pin = workspace.use("scikit-learn", python)
    result = workspace.invoke("iris", pin, "iris_baseline", {"seed": 42})
    data = result["structuredContent"]
    assert data["trainSamples"] + data["validationSamples"] + data["testSamples"] == 150
    assert 0 <= data["testAccuracy"] <= 1
    if sys.platform == "linux" and platform.machine() == "x86_64":
        torch = workspace.use("pytorch-cpu", python)
        deep = workspace.invoke("iris-pytorch", torch, "iris_neural_network", {"seed": 42, "epochs": 50})
        assert deep["structuredContent"]["datasetSha256"] == data["datasetSha256"]
        assert deep["environment"]["backend"] == "cpu"


def bot_contract(workspace, python):
    """Exercise a real Bot invocation using a controlled Ollama protocol peer."""
    pin = workspace.use("scientific-python", python)
    args = {"plugin":pin,"toolId":"matrix_multiply","parameters":{"left":[[1,2]],"right":[[3,4],[5,6]]},"inputs":[]}
    approval = workspace.root / "bot-approval.json"
    approval.write_text(json.dumps({**args, "timeoutMs":None, "idempotencyKey":"operator-reviewed"}))
    calls = []

    class Peer(BaseHTTPRequestHandler):
        def log_message(self, *_):
            pass

        def do_POST(self):
            request = json.loads(self.rfile.read(int(self.headers["Content-Length"])))
            if self.path == "/api/show":
                self.reply({"capabilities":["completion","tools"]})
                return
            assert self.path == "/api/chat"
            declared = {tool["function"]["name"] for tool in request["tools"]}
            assert {"engineering_search","engineering_describe","engineering_execute"} <= declared
            results = [json.loads(msg["content"]) for msg in request["messages"] if msg["role"] == "tool"]
            assistant = {"role":"assistant", "content":""}
            stage = len(results)
            if stage == 0:
                name, parameters = "engineering_search", {"query":"scientific-python"}
            elif stage == 1:
                assert any(tool["toolId"] == args["toolId"] for tool in results[-1]["tools"])
                name, parameters = "engineering_describe", {"pluginId":pin["id"],"toolId":args["toolId"]}
            elif stage == 2:
                assert results[-1]["plugin"] == pin
                name, parameters = "engineering_execute", args
            else:
                assert stage == 3 and results[-1]["status"] == "completed"
                assert results[-1]["data"]["product"] == [[13,16]]
                assistant["content"] = "Verified product: [[13,16]]."
                self.reply({"done":True, "done_reason":"stop", "message":assistant, "eval_count":1})
                return
            calls.append(name)
            assistant["tool_calls"] = [{"id":f"call-{stage}","function":{"name":name,"arguments":parameters}}]
            self.reply({"done":True, "done_reason":"stop", "message":assistant, "eval_count":1})

        def reply(self, value):
            payload = (json.dumps(value) + "\n").encode()
            self.send_response(200)
            self.send_header("Content-Type","application/json")
            self.send_header("Content-Length",str(len(payload)))
            self.end_headers()
            self.wfile.write(payload)

    with ThreadingHTTPServer(("127.0.0.1", 0), Peer) as server:
        thread = Thread(target=server.serve_forever,daemon=True)
        thread.start()
        try:
            bot = workspace.command("bot","create",*workspace.scope,"--role","worker","--name","Engineering contract bot")
            delivery = workspace.command("bot","dispatch",*workspace.scope,"--session",workspace.session,
                                         "--bot",bot["id"],"--prompt","Discover an engineering tool and multiply [[1,2]] by [[3,4],[5,6]].")
            run = workspace.command("--endpoint",f"http://127.0.0.1:{server.server_port}","bot","run",
                                    *workspace.scope,"--session",workspace.session,"--task",delivery["task_id"],
                                    "--model","engineering-contract-fixture","--engineering-approval",approval,"--max-rounds",5)
        finally:
            server.shutdown()
            thread.join()
    assert run["state"] == "run.completed" and calls == ["engineering_search","engineering_describe","engineering_execute"]
    result = workspace.command("plugin","status",*workspace.scope,"--session",workspace.session)[0]
    assert result["request"]["botId"] == bot["id"] and result["request"]["runId"] == run["run_id"]
    workspace.save_artifacts("bot-contract", result)
    workspace.results["bot-contract"] = result


def live_bot(workspace, python, endpoint, model):
    pin = workspace.use("scientific-python", python)
    args = {"plugin":pin,"toolId":"benchmark","parameters":{},"inputs":[]}
    approval = workspace.root / "live-bot-approval.json"
    approval.write_text(json.dumps({**args,"timeoutMs":None,"idempotencyKey":"qwen-reference"}))
    prompt = ("Run the actual Athena scientific reference experiment with the scientific-python plugin. "
              "Use engineering_search and engineering_describe to discover the benchmark. "
              "Then call engineering_execute exactly once, with these approved arguments: "
              + json.dumps(args,separators=(",",":"))
              + ". Read the calculation output before writing the answer. Report the verified FFT peak and ODE result.")
    bot = workspace.command("bot","create",*workspace.scope,"--role","worker","--name","Quantitative research")
    delivery = workspace.command("bot","dispatch",*workspace.scope,"--session",workspace.session,
                                 "--bot",bot["id"],"--prompt",prompt)
    run = workspace.command("--endpoint",endpoint,"bot","run",*workspace.scope,"--session",workspace.session,
                            "--task",delivery["task_id"],"--model",model,"--engineering-approval",approval,
                            "--max-rounds",10,"--timeout-seconds",240)
    result = workspace.command("plugin","status",*workspace.scope,"--session",workspace.session)[0]
    assert result["status"] == "completed" and result["request"]["runId"] == run["run_id"]
    assert result["structuredContent"]["fftPeakHz"] == 32
    replay = subprocess.check_output([str(workspace.exe),"replay","--db",str(workspace.db),
                                     "--session",workspace.session],text=True,timeout=30)
    events = [event for line in replay.splitlines() if (event := json.loads(line))["run_id"] == run["run_id"]]
    calls = [event["payload"]["name"] for event in events if event["kind"] == "tool.completed"]
    assert {"engineering_search","engineering_describe","engineering_execute"} <= set(calls)
    if workspace.artifacts:
        workspace.artifacts.mkdir(parents=True,exist_ok=True)
        (workspace.artifacts / "live-model-journal.json").write_text(json.dumps({"model":model,"run":run,"events":events},indent=2))
    workspace.save_artifacts("live-model",result)
    workspace.results["live-model"] = result


def main():
    p = argparse.ArgumentParser(description=__doc__)
    p.add_argument("--native", type=Path, required=True)
    p.add_argument("--workspace", type=Path, required=True)
    p.add_argument("--python", type=Path, default=Path(sys.executable))
    p.add_argument("--ngspice", type=Path)
    p.add_argument("--kicad", type=Path)
    p.add_argument("--emg", type=Path, help="Published PhysioNet emgdb 1.0.0 emg_healthy.txt (4000 Hz, mV)")
    p.add_argument("--evidence", type=Path)
    p.add_argument("--bot-contract", action="store_true", help="Exercise the native Bot route with a controlled loopback peer")
    p.add_argument("--live-model", help="Run an additional acceptance with an installed local Ollama model")
    p.add_argument("--live-endpoint", default="http://127.0.0.1:11434")
    p.add_argument("--packs", nargs="+", choices=("scientific", "biomedical", "circuits", "geometry", "ml"),
                   default=["scientific"])
    p.add_argument("--approve-install", action="store_true", required=True,
                   help="Allow this disposable workspace to install pinned wheels or register the ngspice binary")
    args = p.parse_args()
    workspace = Workspace(args)
    actions = {
        "scientific": lambda: scientific(workspace, args.python),
        "biomedical": lambda: biomedical(workspace, args.python, args.emg),
        "circuits": lambda: circuits(workspace, args.ngspice or Path("/usr/bin/ngspice"), args.kicad or Path("/usr/bin/kicad-cli"), args.python),
        "geometry": lambda: geometry(workspace, args.python),
        "ml": lambda: machine_learning(workspace, args.python),
    }
    for pack in args.packs:
        actions[pack]()
        print(f"{pack} verified", file=sys.stderr)
    if args.bot_contract:
        bot_contract(workspace,args.python)
    if args.live_model:
        live_bot(workspace,args.python,args.live_endpoint,args.live_model)
    workspace.verify_restart()
    print(json.dumps({"executions": workspace.results,"datasets":workspace.datasets,
                      "measurements": workspace.measurements, "restored": True}, indent=2))


if __name__ == "__main__":
    main()
