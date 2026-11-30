# Integration candidate acceptance

**Release decision: hold native cutover.** The desktop remains at 0.0.1 with separate Pi and native stores. This branch is for review and candidate installation tests. Real scientific data, third-party credentials and a licensed MATLAB installation were not supplied.

| Scenario | Evidence and limits |
| --- | --- |
| Native chat and event recovery | The Rust journal projector checks real event traces, fragmented private text, gap recovery, cancellation, actor identity and tool outcomes. Previously installed macOS evidence remains identified by its original build. [Desktop Team acceptance from #43](../native-engine/evidence/desktop-team.json) |
| Migration | Real local Qwen3 answered a question about the imported Pi v3 conversation. All ten native events replayed identically after restart and the source file was restored with its original digest. A written continuation refused rollback. [Machine-readable receipt](../native-engine/evidence/pi-native-continuation.json) |
| Engineering | Linux FreeCAD 1.0.0 generated a 40 × 25 × 10 mm part with a 6 mm through-hole. Reopening FCStd and STEP reported one valid closed solid for each, with volume 9717.256661 mm³. The runner exercises the native tooling crate. [Geometry and binary digests](evidence/freecad-block.json) |
| Engineering limits | The fixed ngspice simulator and MATLAB launcher have separate acceptance records. Interactive FreeCAD GUI fallback and general computer takeover require further work. [Engineering evidence and installation conditions](../native-engine/engineering.md) |
| Existing benchmarks | Matched Pi and Rust process, resident-session, tool and installed-app observations identify their original hardware and commit. [Measurement details](../native-engine/implementation-status.md#matched-fixture-benchmark) |
| Candidate installers | CI builds for Apple Silicon, Intel macOS and Windows x64. Each successful packaging job produces a downloadable installer and hash manifest. An installed application launch, a browser bridge fixture, a CLI model run and an interactive desktop model session are reported separately. |
