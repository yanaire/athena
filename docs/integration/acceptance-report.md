# Integration candidate acceptance

**Release decision: hold native cutover.** The desktop remains at 0.0.1 with separate Pi and native stores. This branch is for review and candidate installation tests. Real scientific data, third-party credentials and a licensed MATLAB installation were not supplied.

| Scenario | Evidence and limits |
| --- | --- |
| Native chat and event recovery | The Rust journal projector checks real event traces, fragmented private text, gap recovery, cancellation, actor identity and tool outcomes. Previously installed macOS evidence remains identified by its original build. [Desktop Team acceptance from #43](../native-engine/evidence/desktop-team.json) |
| Bot routing | The selected Engineering Lead answered a short prompt alone. In the same real Ollama conversation it later called the delegation tool once, received the Data Analyst result and synthesized a response. [Recorded runs](evidence/bot-scoped-ollama.json) |
| Synthetic EMG | At 1,000 Hz, each of the two conditions contained 96 synthetic samples. Three complete 32-sample windows per condition produced 0.25 mV at rest and 0.75 mV active RMS. The independently run numerical review confirmed the registered active target, and the mission reached its stop condition. [Study inputs, runs and receipts](../native-engine/evidence/synthetic-emg/acceptance.json) |
| Literature and manuscript | Direct Crossref transport was unavailable on this host. The actual local reviewer rejected both manuscript iterations. The real three-page PDF produced with offline pdfLaTeX labels every page as rejected. Reopening SQLite returned 1,680 events and verified the exported file digests. [PDF](../native-engine/evidence/synthetic-emg/manuscript.pdf) · [LaTeX](../native-engine/evidence/synthetic-emg/manuscript.tex) · [manuscript provenance](../native-engine/evidence/synthetic-emg/provenance.json) |
| PDF viewer | Chromium rendered the three pages of the scientific acceptance artifact under the packaged CSP. The test uses an isolated IPC harness, real PDF.js and the distribution PDF bytes. It exercises wrong digest, wrong project, refusal and a late response after a selection change. [Browser capture](evidence/pdf-preview.png) |
| Migration | Real local Qwen3 answered a question about the imported Pi v3 conversation. All ten native events replayed identically after restart and the source file was restored with its original digest. A written continuation refused rollback. [Machine-readable receipt](../native-engine/evidence/pi-native-continuation.json) |
| Engineering | Linux FreeCAD 1.0.0 generated a 40 × 25 × 10 mm part with a 6 mm through-hole. Reopening FCStd and STEP reported one valid closed solid for each, with volume 9717.256661 mm³. The runner exercises the native tooling crate. [Geometry and binary digests](evidence/freecad-block.json) |
| Offline analysis | The desktop entry ran real CPython WASI and QuickJS WASI with one pinned CSV. Both returned mean 3. The Code Mode guest called only the granted file-read and CSV-statistics contracts. The test used the staged production helper and both pinned guests. |
| Engineering limits | The native runner measured 0.70710678 V/V and −45° at 159.154943 Hz for 1 kΩ and 1 µF using Debian ngspice 44.2. The executable was staged for the tooling test. MATLAB licensing, interactive FreeCAD GUI fallback and general computer takeover require further work. [ngspice measurement](evidence/ngspice-rc.json) [Engineering evidence and installation conditions](../native-engine/engineering.md) |
| Existing benchmarks | Matched Pi and Rust process, resident-session, tool and installed-app observations identify their original hardware and commit. [Measurement details](../native-engine/implementation-status.md#matched-fixture-benchmark) |
| Candidate installers | CI builds for Apple Silicon, Intel macOS and Windows x64. Each successful packaging job produces a downloadable installer and hash manifest. An installed application launch, a browser bridge fixture, a CLI model run and an interactive desktop model session are reported separately. |

## Linux engine comparison

Both engines used the same `4d8250d7` source archive on Linux x86-64. The first three rows measure fresh processes against a loopback model with a 25 ms response delay. The live inference trials use a resident Qwen3-0.6B Q4_K_M model in Ollama 0.12.3. Values are medians across three paired trials. Background workloads varied on this shared host. [Environment and model configuration](evidence/linux-candidate/environment.json)

| Measurement | Rust | Pi | Sample data |
| --- | ---: | ---: | --- |
| Process launch to first visible fixture output | 59.12 ms | 1,148.07 ms | [Cold session](evidence/linux-candidate/loopback.json) |
| Peak memory during the fixture turn | 16.0 MiB | 166.5 MiB | [Cold session](evidence/linux-candidate/loopback.json) |
| Fresh process restore | 3.77 ms | 1,030.63 ms | [Cold session](evidence/linux-candidate/loopback.json) |
| Completed turns per second in four concurrent fresh sessions | 68.28 | 2.44 | [Concurrent sessions](evidence/linux-candidate/concurrent.json) |
| CSV tool call on a running stdio MCP worker | 0.303 ms | 2.091 ms | [CSV worker](evidence/linux-candidate/csv-mcp.json) |
| Stage CSV, launch worker and verify output | 8.372 ms | 178.370 ms | [CSV worker](evidence/linux-candidate/csv-mcp.json) |
| Process launch to first visible live model output | 236.857 ms | 1,778.642 ms | [Live model](evidence/linux-candidate/live.json) |
| Warm Ollama request to first model content | 115.308 ms | 128.056 ms | [Live model](evidence/linux-candidate/live.json) |

All six measured live turns returned the same requested text. Each engine restored its own answer in a fresh process without a second inference request. The observations cover a single model, prompt, machine and engine entry point. Installed desktop startup requires a separate platform measurement.
