# Native implementation status

Integration branch `feat/athena-core-native-complete` starts at `de1b59050d3a8501672412e8e049f131a0d9e04e`. Legacy remains the default. Set `ATHENA_DESKTOP_ENGINE=native` before launching the desktop executable. The native workspace opens its own database. `ATHENA_OLLAMA_ENDPOINT` optionally selects a loopback origin. `ATHENA_NATIVE_DATA_DIR` optionally selects a private absolute directory. An existing desktop instance must quit before a different launch configuration takes effect.

## Integrated dependencies

| Upstream | Tip inspected | Disposition |
| --- | --- | --- |
| main | de1b59050d3a8501672412e8e049f131a0d9e04e | Contains existing Pi research and paper pipelines through #33. |
| #38, #40 | eb104d776414e66fbf97e197c9a3adae21ea2160, 0b1f0fec2fe420a94f0987c098399ecf3d6ee9a2 | M0 inventory and M1 Rust runtime integrated through #40. |
| Research verification, #37, #39, #41 | 7c305d764956e1d9811dfa2877d307ad1f331568, 0f44e6aeaf70a6f84d86f9a0d9750f38892a436a, cc257cb138ffbd6e23b36ca187fe1345c4186dc7, 0d5aaa1ea40571aa863ad96070b4e737939bee6c | Integrated #41 with its verification, styling and collaborative workspace dependencies. |
| #28 → #29 → #30 | ff922e1e47cb2eef495e0462017d3f7718cd859b, 0f3eb98f15db0a304cac3a0a70aef8fc1634c996, 206f634973310c0ae7170a7df3b6752488b3ac1f | Inspected the scoped desktop, FreeCAD API and interactive fallback contracts. Their TypeScript hosts are outside this integration. |
| #31 | 342de79ec85b695839976c19b95e782ee5dee2bf | Inspected the read-only tool catalog and QuickJS callback contract. Dynamic host callbacks remain open. |

## Implementation and parity

Status applies to the named path. A passing fixture checks its contract. “Live verified” requires a real service, program or model. CLI, desktop and installed-package evidence are recorded separately.

| Stage | Status | Implemented path and evidence | Remaining parity gate |
| --- | --- | --- | --- |
| M1.1 | Live verified | Opt-in macOS Tauri project/session/model selection, Ollama inference, Rust numeric tool, chat and Flow receipt, restart restoration. Controlled native/browser tests cover cancellation, access scope, pagination and reconnect. | Full native desktop acceptance on Windows and other platforms. |
| M1.2 | Live verified (Ollama), Contract tested (hosted protocols) | Full 43-ID inventory and 1,698 entries matched the legacy catalog. Ollama, Chat Completions, Anthropic Messages and Gemini adapters use the same native runtime. [Per-provider status](provider-matrix.md) | Official account verification, Responses, Bedrock/Vertex/Azure-specific protocol and credential flows, multimodal, compaction, steering, cost reservation and full retry parity. |
| M2 | Live verified (bundled tools) | Actual CSV MCP subprocess, immutable project publications and checked digest, fixed catalog, WASI Python and QuickJS jobs including a guest deadline. [Tools](native-tools.md) | External registrations, HTTP MCP, authenticated discovery, general package lifecycle, dynamic code-mode tool callbacks and runtime-wide approval policy. |
| M3 | Live verified (CLI), Integration tested (desktop) | Distinct registered Worker and Reviewer bots both obtained mean 4.0 on [2,4,6] through real Ollama calls. Profile revision, project memory, explicit handoff and replay preserve actor and task. Desktop supports per-bot model, explicit direct sends and a scoped journal. [Directed execution](directed-bots.md) | Autonomous/team scheduling, multi-step graph budgets, parallel team activity and full role/grant administration. |
| M4 | Live verified (bounded numeric reproduction) | Immutable experiment registration freezes inputs, target, tolerance and two bot revisions. Worker and Reviewer run in separate fresh sessions against identical input. The host compares exact tool arguments and result records. Resume reuses completed attempts. | General Overall/Mission planning, adaptive experimental DAG, human approval checkpoints, Research Books and verified skill promotion. |
| M5 | Live verified (selected searches and numeric report) | Seven native source adapters. Crossref, arXiv and PubMed returned two records each. Source editions are project-scoped and hashed. The report includes measured data, methods, citations, figure source and an actual Tectonic PDF. [PDF](evidence/synthetic-mean/manuscript.pdf) · [Provenance](evidence/synthetic-mean/provenance.json) | Full PaperOrchestra writing/revision parity, evidence-aware full-text claims and evaluation against the published pipeline. |
| M6 | Live verified (ngspice), Integration tested (reminders) | Explicitly approved ngspice 47 execution and scoped receipt. Durable project and bot state. Native reminders coalesce missed occurrences and atomically record each due event while the native desktop is open. [Reminders](reminders.md) | FreeCAD/GUI control, takeover, browser automation, full scheduled research and a service for execution after desktop exit. |
| M7 | Integration tested (backup), Blocked (cutover) | Read-only SQLite backup covers committed WAL data and validates schema, scope, counts, integrity and SHA-256. Concurrent writer, source preservation, tampering and no-clobber cases exercised. [Migration](migration-plan.md) | Full Pi JSONL tree, credentials, artifacts and legacy ecosystem import, cross-platform upgrades, rollback of post-cutover writes and parity across this table. |

## Live observations

- The native Apple Silicon desktop created the project and conversation and selected `qwen3:0.6b` on Ollama 0.12.3. For the synthetic input [2,3,10], the model selected `descriptive_stats` and returned a mean of 5.0. A fresh process restored the same project, model, prompt, answer and receipt. In Flow, both rounds were complete, with 473 input and 179 output tokens in total. In chat, the expanded receipt showed count 3, minimum 2, maximum 10 and mean 5. A real event-format mismatch found during this run is covered by a captured journal regression fixture. A separate CLI run produced 21 events with byte-identical replay.
- The independently registered numerical experiment used worker `measure` and reviewer `check` in separate sessions. The pinned input, actor revisions, tool-call IDs and run IDs are available with the downloaded report. Both tools used the same numerical implementation. The expected mean was 5 with tolerance 0.000001. The agent runs used synthetic values. [Verification](evidence/synthetic-mean/verification_report.md) · [Executed receipts](evidence/synthetic-mean/experimental_results/receipts.json)
- The literature query was “reproducible computational research”. The report uses the Crossref and arXiv editions. PubMed also returned metadata. Semantic Scholar returned HTTP 429 and Europe PMC returned HTTP 503. OpenAlex live access was blocked by the execution approval service's 429. Unpaywall requires an operator-supplied contact for DOI lookup. No paid accounts were used. [Metadata](evidence/synthetic-mean/literature.json)
- The native engineering CLI obtained 0.7071067811865475 V/V and −45° from ngspice for a 1 kΩ / 1 µF filter at 159.1549430918954 Hz. Missing process approval and cross-project receipt access were denied. FreeCAD was unavailable on this Mac.
- The existing paper outline/editorial revision/independent review and restart test took 7.46 s on this Mac under its existing 90 s deadline. The historical Windows job reached the deadline. A Mac pass does not identify the cause on Windows. [Windows failure](https://github.com/yanaire/athena/actions/runs/46362810943/job/141661580086)

## Matched fixture benchmark

Three trials per engine on this Apple Silicon Mac, using the same 25 ms loopback response fixture. The numbers below are medians for fresh CLI processes. The legacy engine advertised one tool, the native text-only case advertised none, and neither path called a tool. [Raw trials and conditions](evidence/macos-loopback-benchmark.json)

| Measurement | Native | Legacy |
| --- | ---: | ---: |
| Process launch to model request | 6.92 ms | 398.09 ms |
| Process launch to first visible text | 37.59 ms | 432.54 ms |
| Turn process peak RSS | 7,258,112 B | 199,213,056 B |
| Cold restore process | 4.60 ms | 377.29 ms |

Idle memory, comparable installed-package sizes, live-model first-token latency, tool overhead, concurrent throughput and soak stability still require matched measurements. Desktop CI and acceptance results are tracked on the integration PR. The macOS bundle verifier also exercised the preserved legacy host, MCP artifacts, bundled skills, WASI guests and streaming after restart.
