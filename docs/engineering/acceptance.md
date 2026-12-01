# Engineering candidate acceptance

The candidate branch starts at PR #44's merge of #42 and #43. The upstream main revision was `de1b59050d3a8501672412e8e049f131a0d9e04e`; the selected integration revision was `4d8250d7c2a5851d43aeb57d022d179322333af4`. The branch also integrated #44's subsequent `fa4807c731dd5d4a387ba32e53ca5462ed4c9900` revision. The [baseline audit](integration.md) records the related open PRs and test results. The candidate keeps the native engine opt-in.

## Live results

The Linux x86_64 acceptance run used Debian 13, kernel 6.18.57, Rust 1.99.1, Node 24.22.3 and CPython 3.12.14. The [execution receipts](evidence/linux-executions.json) include each tool's exact installed software versions, plugin pin, input and output editions, process identity, tolerances and result. The [reproduction script](../../scripts/engineering-acceptance.py) issues requests through the native CLI. It independently verifies publication bytes against the Rust receipts and checks restart recovery.

| Experiment | Actual result |
| --- | --- |
| Scientific reference | Matrix product `[[58,64],[139,154]]`, final ODE value 0.1353352832, 32 Hz FFT peak, sample mean 5, sample standard deviation 2.5819888975. SymPy proved the derivative and antiderivative against coefficient identities. [FFT PNG](evidence/scientific-benchmark-figure.png) |
| CSV | Pandas and Polars agreed on mean 5 and sample standard deviation 2.5819888975, with four finite values and one missing field. |
| Physiological signals | NeuroKit2 measured 72.1154 bpm for a 72 bpm reference with a 4 bpm tolerance. MNE recovered a 16 Hz EEG peak. WFDB preserved two test annotations and measured sample quantization against a 40 nV tolerance. |
| Public EMG | Two 2048-sample windows yielded RMS 0.03828 and 0.04083 mV with dominant frequencies 238.28125 and 158.203125 Hz. Measurements use the pinned 4000 Hz source interval and the recorded NeuroKit2 Butterworth recipe. |
| Imaging | NiBabel read a 4 × 3 × 2 NIfTI-1 volume and extracted an axial slice with mean 17.5. |
| Circuits | ngspice 44.2 produced 129 AC and 824 transient samples. The RC cutoff was 159.15494 Hz and moved to 79.57747 Hz when resistance doubled. Peak transient error was approximately 5.0 µV against a 200 µV tolerance. KiCad 9.0.2 produced actual ERC and DRC reports for the small reference documents. [Magnitude plot](evidence/bode-magnitude-figure.png) · [Phase plot](evidence/bode-phase-figure.png) · [Bode CSV](evidence/rc-low-pass-bode.csv) |
| CAD | CadQuery 2.7.0 exported and reopened a valid STEP solid. The 6 mm and 8 mm hole variants measured 9717.25666 mm³ and 9497.34518 mm³. The existing FreeCAD 1.0.0 test separately reopened FCStd and STEP at 9717.25666 mm³. [FreeCAD receipt](evidence/freecad-linux.json) |
| Mesh and solver | Gmsh 4.15.0 refined the original CAD mesh from 1118 to 2386 tetrahedra. The minimum signed inverse condition numbers were 0.3262 and 0.2996. scikit-fem solved the manufactured affine displacement case on both meshes and the modified geometry, with axial stress 70 MPa and errors below 10⁻¹² MPa. A 101-node steady heat solve matched the analytic profile to within 10⁻¹² °C. [Finite-element field](evidence/mesh-elasticity-field.vtu) |
| ML | scikit-learn 1.8.0 and PyTorch 2.9.1+cpu used identical 90/30/30 stratified splits, seed 42 and a pinned Iris digest. Test accuracy was 93.3% for logistic regression and 90.0% for the 50-epoch CPU neural network. [PyTorch training observations](evidence/iris-pytorch-training.csv) |
| Bot and restart | A real local Qwen3 0.6B model on Ollama 0.12.3 selected search, schema retrieval and execution and accurately reported the computed 32 Hz FFT peak and ODE result. The explicit test prompt provided the approved invocation. A separate controlled loopback protocol test exercised the same route and returned the NumPy product `[[13,16]]`. Both execution receipts pinned the admitted Bot ID. [Live model trace](evidence/qwen3-bot.json) Follow-up CLI processes restored the same receipts and repeated keys did not start the tools again. |

The public EMG fixture uses source indices 1024 through 5119 and preserves the documented time and millivolt coordinates. The archived mirror contains two malformed source lines outside the selected interval. The receipt records both the mirror SHA-256 and the staged CSV SHA-256. The repository includes derived checks and omits the recording bytes. [PhysioNet source dataset](https://doi.org/10.13026/C24S3D) · [Retrieved mirror revision](https://github.com/IoannisNezis/emg-viz/blob/38598a7556e1a47e7522ca01d5f98d9ad9522776/sample-data/emg_healthy.txt)

## Reproduction

Build the native CLI with `cargo build --locked -p athena-cli`. Run `scripts/engineering-acceptance.py` with the built executable, a disposable workspace path and `--approve-install`. The default scientific pack uses native CPython 3.12. The complete sweep uses `--packs scientific biomedical circuits geometry ml`. Set `--ngspice`, `--kicad` and `--emg` to select the installed executables and the public recording. `--evidence` exports the exact published bytes for review.

Add `--bot-contract` for the controlled protocol test. To run the separately approved local model check, supply `--live-model` and its loopback `--live-endpoint`. The actual run used the upstream acceptance template with an 8192-token context and 512 generation-token allowance. The pinned Qwen3 Q4_K_M GGUF has SHA-256 `ac2d97712095a558e31573f62f466a3f9d93990898b0ec79d7c974c1780d524a`. [Upstream Ollama setup](../../scripts/ci-native-emg.sh)

## Regression, security and timing

- Rust workspace formatting, strict Clippy and tests passed locally. The test suite ran 141 successful cases with five environment-gated cases after merging the later #44 revision. The existing FreeCAD, WASI Python and QuickJS Linux acceptance cases also passed when explicitly run.
- The legacy Node baseline passed 349 cases with four skipped after staging WASI. TypeScript, generated schemas and 18 native UI contract checks passed. Linux Tauri all-target type checking passed with staged local build dependencies and authentic Node and WASI resources.
- Regression cases cover stale project policy, conflicting idempotency, exact numeric round-tripping, atomic failure rollback, cross-project receipts, two concurrent workspace leases, interrupted-run recovery, invalid schemas, symlinks and hard links. The actual Linux worker policy rejected socket and fork creation and permitted a native thread. Cancellation and timeout executions exposed no successful publications.
- The execution receipts record 28 live CLI cases and their timings. The 1 ms deadline yielded a timed-out receipt in 2 ms. Sending SIGINT to a running Python worker produced a cancelled CLI result within 12.4 ms and reaped the child process. In the local debug build discovery of an installed Python pack included hashing its 30 MiB interpreter. The earlier cold preparation of the CPU PyTorch pack took about 77 seconds. These are single-environment observations. GPU, large-data query and supported-platform desktop resource benchmarks remain pending.

## Scenario status

| Scenario | Current verified boundary |
| --- | --- |
| A · EMG | Public data, window selection, NeuroKit2 and SciPy measurements, immutable publications and signal descriptors. The real local LLM was exercised on the scientific benchmark. EMG-specific model selection, an interactive installed Signal Surface, HYRA and PaperOrchestra stages are outstanding. |
| B · Circuit | Typed RC input, actual AC/DC/transient simulations, analytical checks, published Bode PNG and CSV and a changed-resistance run. Broader RLC and netlist support remain outstanding. |
| C · CAD to FEM | Parametric STEP/STL, actual Gmsh mesh, scikit-fem solver, checked displacement and stress, changed geometry and field descriptors. The installed 3D and field renderers are outstanding. |
| D · AI | Actual scikit-learn and PyTorch CPU training, disjoint validation and test sets and confusion matrices. HYRA comparison and GPU execution are outstanding. |
| E · External MCP App | The existing MCP paths are retained. MCP Apps host, resource lifecycle and live surface checks are pending. |
| F · Restart | The native CLI reopened the SQLite workspace and restored exact results, provenance and plugin pins. An installed desktop restart run for this candidate is pending. |

See the [platform and plugin matrix](support.md) for license and OS boundaries. The base integration currently carries the native desktop packaging workflow for Apple Silicon, Intel macOS and Windows. Local evidence in this report covers the Rust engine, native Linux type checking, the CLI and the named installed programs.
