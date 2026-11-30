# Condition-labelled EMG research

The native engine accepts a project-owned UTF-8 CSV with the exact header below. Time is in seconds and the signal is in millivolts. Supply the acquisition units and identify synthetic or measured data when importing.

```csv
condition,time_s,amplitude_mv
rest,0.000,0.25
active,0.000,0.75
rest,0.001,-0.25
active,0.001,-0.75
```

Provide 32–4,096 observations per condition and up to 16 conditions within 4 MiB. Condition labels permit ASCII letters, digits, spaces, underscores and hyphens. Rows can be interleaved across conditions. Within each condition timestamps must increase and intervals must agree within 0.1%. Carry out filtering and artifact rejection upstream when a study requires them. Athena measures the submitted amplitudes without filtering, rectification preprocessing or normalization to a reference contraction.

The Rust worker computes whole-condition root mean square (RMS), mean absolute amplitude and RMS in complete nonoverlapping windows of 32 samples. A second implementation uses an iterated Euclidean norm and checks each RMS within combined absolute and relative tolerance. The result includes trailing samples in the whole-signal measurement and records how many were omitted from the final incomplete window. An atomic publication contains a JSON metrics edition, window CSV, comparison SVG, computation check and plain-text summary. The numerical check identifies its scope separately from an independent reviewer session or a scientific conclusion.

The native desktop accepts exact edition pins containing `name`, `version` and `sha256` in the current writable conversation. An optional, separately confirmed search phrase is sent to Crossref while local measurements run. The response identifies exported metric and literature editions separately. A search failure preserves measured results. The host revalidates the source edition, recomputes the measurements and freezes one named condition, the registered Worker and Reviewer, the operator's expected mean of the window RMS values, and a tolerance into a numeric trial. A Mission proposal requires its own digest-bound approval before the bot runs begin. The reviewer independently requests the same statistics operation on the frozen window values.

The paper workflow takes a reproduced plan, source editions and registered planner, writer and reviewer. A separate plotting bot can be selected. A new terminal receipt records rejection, incomplete review, or a requirement for human review. A revision retains both reviewer decisions. The exporter renders the exact reviewed text and includes evidence, author and reviewer identity, the condition, original CSV, metrics, TeX, bibliography, and optionally a PDF. The bundle in Results consists of immutable publications. An operator can save individual editions. An empty bibliography records a run without usable bibliographic evidence.

## Reproduce the synthetic acceptance

Build the CLI and use an installed Ollama model that supports tools. Run from the repository root with a new output directory. The script sends a fixed public EMG search phrase to Crossref. It retains numeric results and the provider error when the service is inaccessible. Model output determines the actual review outcome.

```sh
cargo build --release -p athena-cli
python3 scripts/accept-native-emg.py --binary target/release/athena-native \
  --endpoint http://127.0.0.1:11434 --model YOUR_LOCAL_MODEL \
  --output /tmp/athena-emg-study --compile
```

The synthetic calibration uses two labelled signals sampled at 1,000 Hz, with whole-condition RMS values of 0.25 and 0.75 mV. Each condition has 96 samples and three windows. It tests ingestion, signal calculations, independent bot runs, immutable provenance and publication. It supplies no human EMG recordings or clinical evidence.

By default the native host invokes Tectonic in offline, untrusted mode and needs its locally installed cache. Operators with a local TeX Live installation can set `ATHENA_PDF_ENGINE=pdflatex` before launching the host or CLI. That route disables shell escape, passes only generated escaped TeX, ignores user TeX search paths and limits runtime and output size. The manifest records which compiler produced a PDF. Omitting `--compile` publishes source files alone.

The checked-in Linux run used local Qwen3-0.6B, reproduced both condition measurements, reached the approved mission goal, and preserved an observation and independently verified knowledge edition. The model reviewer rejected the first draft and its revision. The three-page PDF marks that disposition on every page. Crossref was unreachable, so this run contains zero retrieved citations. The Tectonic package cache was initially unavailable. The installed pdfLaTeX compiler successfully rebuilt the same frozen writing receipt. [Run evidence](evidence/synthetic-emg/acceptance.json) · [Reviewed PDF](evidence/synthetic-emg/manuscript.pdf) · [File digests](evidence/synthetic-emg/provenance.json)

The run also recompiled that decision through `paper publish-draft --compile`, atomically committed 15 Results editions, and reopened every edition to verify its digest. With an installed TeX Live compiler, use `--compile --compiler pdflatex` in the reproduction command.

## Reproduce the native conversation

1. Select the project, create a conversation and choose a local tool-capable model. Register an overall coordinator, mission planner, worker and independent reviewer. Prepare the synthetic CSV above or use the archived input.
2. Send `첨부한 합성 근전도 CSV에서 조건별 RMS를 분석하고 선행 연구를 찾아줘.` Choose the CSV in the operating-system file picker, label it synthetic and review the Crossref phrase in the native dialog.
3. Open the metrics edition in chat. Select the active condition and register an expected window RMS of 0.75 mV, tolerance of 0.000001 mV, worker and reviewer. Open the plan, choose the coordinator and planner, and request the proposal. Review its SHA-256 and approve that exact proposal. Run the approved experiment.
4. In the same conversation, send `앞서 검증한 결과로 논문 초안을 작성해 줘.` Select the recorded checkpoint, name the manuscript, select its planner, writer and reviewer, and choose whether to revise after rejection. The run limits control in the composer applies to this operation.
5. Open the terminal writing receipt. The Manuscript Editor displays the reviewed text and verdict. Select the compile option, export the reviewed edition and approve the local compiler. Open its PDF from the published editions.

The Linux GUI run used these operator actions, a real local Ollama model, a GTK file chooser and confirmation dialogs. It reopened the project conversation across process restarts. The 120-second paper attempt reached a reviewer rejection and timed out during revision. The operator selected a 600-second budget for a fresh attempt. Screens and journal identities are archived together. [Native GUI evidence](../integration/evidence/linux-native-emg/acceptance.json)

With the 600-second limit the model completed all seven stages. Both independent reviews rejected their drafts. After local compiler approval the desktop published 15 hash-checked result editions, then displayed both pages of the 78,326-byte PDF. Both pages carry the rejected disposition. [Manuscript Editor](../integration/evidence/linux-native-emg/11-manuscript.png) · [Native PDF viewer](../integration/evidence/linux-native-emg/13-second-page.png) · [Reviewed PDF](../integration/evidence/linux-native-emg/reviewed-manuscript.pdf)
