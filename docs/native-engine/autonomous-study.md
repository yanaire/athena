# Native autonomous studies

A native conversation owns one autonomous study. Send a research request in Auto mode, select Research explicitly, or use `/research`. The desktop admits the selected loopback Ollama model. It asks before public lookup and shows the generated search phrases. The engine discovers its study tools through the shared dispatcher and requests approval for each frozen tool input. Chat mode stays on the ordinary conversation path.

## Execution and recovery

The scheduler commits a claim before dispatching a wave and records evidence after settlement. The state progression is discovery, evidence screening and selection, protocol, local experiment, verification, and report. A verified result below the frozen threshold can trigger one comparison on a new seed. The original result and threshold stay in the record. The configured limits cover elapsed time, reported inference tokens, and candidate experiment dispatches. Local Ollama inference has a zero external inference cost budget.

Both the Tauri host and `athena-native study` use the same Rust scheduler. Pause takes effect at a checkpoint. Resume reopens the last settled edition and checks the original model binding. After an interrupted dispatch, the operator can explicitly retry under a newly acquired session lease. The prior budget charges and exact editions are retained. Publication comparison-and-set prevents two hosts from claiming the same wave. A report and its bundle commit in one publication transaction. A crash between artifact publication and the checkpoint leaves the dispatch unresolved and its publications in the project.

Live Research in the conversation and Workspace reads the native checkpoint and subscribes to native invalidation events. Follow AI opens exact publication editions using the existing Workspace surface callbacks. The study displays observed worker stages, tool receipts and published results. The synthetic protocol publishes both classifier outputs, the experiment notebook and a fresh Python replay. For a selected recording, the engine displays full-window and early-versus-late RMS for each channel and the result of reopening the exact edition.

## Reused capabilities and boundaries

| Area | Current path and evidence |
| --- | --- |
| Existing autonomous RC | The separate bounded RC optimizer, role router, journal, Tauri mission and deterministic regression suite remain available. The RC routing tests include scripted providers alongside deterministic sweep and replay checks. |
| Runtime, providers and storage | Native cancellation, selected provider/model catalog, scope admission, immutable publications, bundle sealing and Tauri session journal are reused. The local acceptance ran a real loopback Ollama model. Hosted provider costing and specialized per-role profile selection remain unverified in this workflow. |
| Literature and provenance | The existing native Europe PMC and Crossref transports and editions provide source provenance. Source IDs are checked against admitted passages. Topic gap and feasibility assessments are model proposals scoped to the retrieved corpus. Original source links and coverage distinguish metadata, abstract and acquired full-text excerpts. If Europe PMC cannot return the XML for an open-access PMC article, Athena requests that accession through NCBI EFetch and checks the returned article ID. |
| Experiment and verification | Native Scientific Notebook Python kernels run built-in grouped-classification source. A fresh kernel repeats the comparison. Rust verifies the split, class counts, prediction rows and balanced accuracy threshold. The two available synthetic generators are signal and tabular. |
| Manuscripts and bundle | The report writer publishes a manuscript draft, bibliography, protocol, notebook, prediction CSV, independent verification, and a sealed `project.athena`. The existing reviewed-manuscript authoring path remains available for separately selected evidence. |
| Tool execution | The staged study registers only its built-in Python and signal tools. Execution reuses the Chief session lease, approval, cancellation and publication path. The result and publication receipts commit together. Existing chat and workspace tools keep their own capability boundaries. |

Mixdog's public design informed the separation of roles, bounded context inputs, and artifact-backed state. This change uses Athena's own code and keeps orchestration in Rust. [Mixdog repository](https://github.com/tribgames/mixdog) · [Apache license](https://github.com/tribgames/mixdog/blob/main/LICENSE) · [Third-party notices](https://github.com/tribgames/mixdog/blob/main/NOTICE.md)

## Dataset editions

Attach a time selection from a registered signal in the same project. The checkpoint records the dataset ID, version, recording SHA-256, time range and channels. The RMS tool reads that edition and verifies the selected bytes. The bundle records the selection digest and measurement artifacts. A recording without movement labels supports descriptive RMS analysis. Classifier accuracy needs ground-truth labels and separately grouped observations.

If no recording was selected, the admission dialog discloses the synthetic experiment. The grouped split and accuracy results apply to the generated data.

## Session C acceptance before integration

The Korean sEMG request used Qwen3-4B Instruct through loopback Ollama, real Europe PMC and Crossref requests, and Python 3.14.9. Eight deduplicated records were retained. The model used a wearable sEMG/kinematics study as the basis for a provisional cross-subject question. The actual comparison used synthetic signals and compared the first reading with a waveform mean. Baseline balanced accuracy was 0.6232517483 and proposed accuracy was 0.7867132867. The observed gain of 0.1634615385 exceeded the preregistered 0.15 threshold, and fresh-kernel replay matched. The larger multimodal question remains untested by that comparison. [Selected wearable study](https://doi.org/10.3390/bios16100590) · [Alternative sEMG representation study](https://doi.org/10.3390/biomimetics11070508)

The CLI study was paused after two waves and again after verification. New processes restored each checkpoint, and the final checkpoint reopened as completed. The model reported 3,442 tokens. The full interval was approximately 334 seconds including pauses. The exported bundle SHA-256 was `58a7f485458a6fedb53770f9ff873bf72eec424b6aec4da36cbf0dbf4cf5ece5`.

The air-quality station goal retrieved eight records, including two open full-text body excerpts. It used 3,473 reported tokens and took about 79 seconds end to end. The first synthetic comparison yielded 0.5935 versus 0.7369 and missed the frozen 0.15 threshold. A fresh-seed replication yielded 0.5848 versus 0.8837. Both comparisons independently reproduced and the bundle retains both. These are simulation results. [Madrid monitoring network source](https://doi.org/10.1007/s00267-026-02670-3) · [Retrieved PeerJ full text](https://doi.org/10.7717/peerj.21845) · [Retrieved coastal air-quality full text](https://doi.org/10.1007/s10661-026-16071-w)

A separate macOS WebView run started from the exact Korean prompt in Auto mode. The native admission and public query dialogs, live stage, pause at the discovery boundary, and Workspace controls were observed in the actual app. Follow AI opened the acquired Europe PMC JATS edition and manual selection kept a second evidence edition active while the study resumed. This run retrieved two open full-text bodies and completed all seven tasks in 231 seconds including the deliberate pause, with 3,660 reported tokens. A new macOS app process restored the completed study, its output receipts, and the open evidence tabs. The exported notebooks from the desktop and CLI runs independently reproduced their reported results. Its bundle SHA-256 was `866808128e05500f51d324597d5eaab47a72860f1ac6648a4984755594c30b5d`.

The Rust workspace regression suite passed locally. Native macOS compilation, packaged Chromium IPC fixtures at five established viewport sizes in light and dark, and the first-run and migration fixtures cover distinct paths. Chromium fixtures do not constitute live inference or desktop execution evidence.
