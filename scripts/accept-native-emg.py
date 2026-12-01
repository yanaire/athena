#!/usr/bin/env python3
"""Run the synthetic EMG research acceptance with a real local Ollama model."""
import argparse
import concurrent.futures
import hashlib
import json
import os
import subprocess
import sqlite3
from pathlib import Path


def main():
    args = argparse.ArgumentParser(description=__doc__)
    args.add_argument("--binary", required=True, type=Path)
    args.add_argument("--output", required=True, type=Path, help="New private directory")
    args.add_argument("--endpoint", default="http://127.0.0.1:11434")
    args.add_argument("--model", required=True)
    args.add_argument("--compile", action="store_true", help="Run the configured local TeX compiler")
    args.add_argument("--compiler", choices=("tectonic", "pdflatex"), help="Override the host compiler selection")
    opts = args.parse_args()
    env = os.environ.copy()
    if opts.compiler:
        env["ATHENA_PDF_ENGINE"] = opts.compiler
    root = opts.output.resolve()
    root.mkdir(mode=0o700, parents=True, exist_ok=False)
    db = str(root / "database" / "study.sqlite")
    cli = [str(opts.binary.resolve()), "--endpoint", opts.endpoint]
    log = {}

    def save(key, value):
        (root / f"{key}.json").write_text(json.dumps(value, indent=2) + "\n")
        return value

    def run(key, words, extra=(), stdin=None, required=True):
        p = subprocess.run([*cli, *words.split(), "--db", db, *extra], input=stdin,
                           text=True, capture_output=True, timeout=630, env=env)
        doc = {"returncode": p.returncode}
        if p.stdout.strip():
            doc["result"] = json.loads(p.stdout)
        if p.stderr.strip():
            doc["diagnostic"] = p.stderr.strip()[-2000:]
        save(key, doc)
        if p.returncode and required:
            raise RuntimeError(f"{key} failed. See {root / (key + '.json')}")
        return doc

    project = run("project", "research project", ["--name", "Synthetic EMG"])["result"]["selectedProjectId"]
    scope = ["--project", project]
    for bot, role in [("study-lead", "overall"), ("planner", "mission"), ("analyst", "worker"),
                      ("reviewer", "reviewer"), ("writer", "worker")]:
        run(f"bot-{bot}", "bot create", [*scope, "--bot", bot, "--name", bot, "--role", role])

    # A labelled calibration signal with analytic RMS on complete windows.
    # There are no participant measurements or physiological conclusions.
    lines = ["condition,time_s,amplitude_mv"]
    for sample in range(96):
        sign = (1, -1, -1, 1)[sample % 4]
        for condition, amplitude in [("rest", 0.25), ("active", 0.75)]:
            lines.append(f"{condition},{sample/1000:.3f},{amplitude * sign:.2f}")
    source = "\n".join(lines) + "\n"
    (root / "synthetic-emg.csv").write_text(source)
    with concurrent.futures.ThreadPoolExecutor(max_workers=2) as pool:
        analysis = pool.submit(run, "emg-analysis", "research analyze-emg", [*scope, "--provenance", "synthetic"], source)
        literature = pool.submit(run, "literature-search", "research search",
                                 [*scope, "--source", "crossref", "--query", "surface electromyography RMS amplitude", "--limit", "2"], None, False)
        measured = analysis.result()["result"]
        retrieved = literature.result()
    if measured["input"]["sha256"] != hashlib.sha256(source.encode()).hexdigest():
        raise ValueError("Input digest differs.")
    pin = {key: measured["metrics"][key] for key in ("name","version","sha256")}
    spec = {"source": pin, "condition":"active", "expected_mean_rms_mv":0.75, "tolerance_mv":1e-6,
            "worker":"analyst", "reviewer":"reviewer", "goal":"Reproduce the 32-sample window RMS of the synthetic active EMG calibration signal."}
    plan = run("plan", "research plan-emg", [*scope, "--model", opts.model], json.dumps(spec))["result"]
    version = str(plan["version"])
    proposal = run("proposal", "research mission propose",
                   [*scope,"--title","Reproduce the active calibration signal","--overall","study-lead","--planner","planner",
                    "--plan-version",version,"--timeout-seconds","600"])["result"]
    mission_id = proposal["manifest"]["data"]["id"]
    checkpoint = proposal["iterations"][0]["proposal"]["receipt"]["sha256"]
    mission_scope = [*scope,"--mission",mission_id]
    run("approval", "research mission approve", [*mission_scope,"--proposal-sha256",checkpoint,
                                               "--note","Accept this fixed synthetic calibration trial."])
    execution = run("mission", "research mission run", mission_scope, required=False)
    log["mission_phase"] = execution.get("result",{}).get("phase")
    if log["mission_phase"] != "goal_met":
        save("outcome", log)
        raise RuntimeError("Synthetic measurement did not meet its predeclared criterion.")
    for level in ["observation","verified"]:
        run("book-"+level, "research book", [*scope,"--plan-version",version,"--level",level,
                                            "--note","Independent bot receipts on the fixed synthetic trial."])
    study = run("board", "research board", [*scope,"--plan-version",version])["result"]
    summary = measured["summary"]
    sources = ["--source-edition", f'{summary["name"]}@{summary["version"]}']
    registered = retrieved.get("result", {}).get("receipt")
    if registered:
        sources += ["--source-edition", f'{registered["name"]}@{registered["version"]}']
    outcome = run("writing", "paper write", [*scope,"--plan-version",version,"--title","Synthetic EMG calibration",
                  "--model",opts.model,"--planner","planner","--writer","writer","--reviewer","reviewer",
                  "--revise-on-rejection","--timeout-seconds","600",*sources])["result"]
    log.update(writing_status=outcome["status"], registered_literature=bool(registered),
               board_reread=bool(study), synthetic=True)
    decision = outcome["receipt"]
    export = [*scope,"--receipt-edition",f'{decision["name"]}@{decision["version"]}',"--output-dir",str(root)]
    bundle = run("export", "paper export-draft", export)["result"]
    if opts.compile:
        pdf = run("compile", "paper export-draft", [*export,"--compile"], required=False)
        if pdf["returncode"] == 0:
            bundle = pdf["result"]
    path = Path(bundle["directory"])
    provenance = json.loads((path/"provenance.json").read_bytes())
    for name,info in provenance["files"].items():
        assert hashlib.sha256((path/name).read_bytes()).hexdigest() == info["sha256"]
    publish = [*scope, "--receipt-edition", f'{decision["name"]}@{decision["version"]}', "--sha256", decision["sha256"]]
    if bundle["compiled"]:
        publish.append("--compile")
    editions = run("published-results", "paper publish-draft", publish)["result"]
    with sqlite3.connect(f"file:{db}?mode=ro", uri=True) as reader:
        for edition in editions:
            row = reader.execute("SELECT bytes FROM native_publications WHERE project=? AND name=? AND version=?",
                                 (project, edition["name"], edition["version"])).fetchone()
            if row is None or hashlib.sha256(row[0]).hexdigest() != edition["sha256"]:
                raise ValueError("An exported Results edition failed its persisted digest check.")
    log["published_results_count"] = len(editions)
    log.update(compiled=bundle["compiled"], compiler=provenance.get("compiler"),
               scope="local_synthetic_experiment", literature_state="retrieved" if registered else "unavailable",
               acceptance="partial" if not registered or (opts.compile and not bundle["compiled"]) else "executed",
               files=provenance["files"], report_directory=str(path.relative_to(root)))
    save("outcome", log)
    print(json.dumps(log, indent=2))


if __name__ == "__main__":
    main()
