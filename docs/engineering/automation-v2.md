# Engineering Automation v2

All four workflows completed with a verified execution receipt on Ubuntu 24.04.5 LTS (x86-64), 2026-12-03. The circuit solver was `/usr/bin/ngspice` 42. The Python recipes used `/usr/bin/python3` 3.12.3 with NumPy 1.26.4, SciPy 1.11.4, Matplotlib 3.6.3 and scikit-learn 1.4.1.post1. Capability discovery also found pandas 2.1.4 and SymPy 1.12. It reported `NotInstalled` for the optional `freecadcmd`, `cadquery` and `gmsh` commands.

## Live measurements

| Scenario and inputs | Measurements from reopened artifacts |
| --- | --- |
| **A · RC low-pass** · 1,000 Ω, 1 µF, 1–100,000 Hz, 1 V step | Measured cutoff **159.14682536223393 Hz**, theoretical cutoff **159.15494309189535 Hz**. Across 401 AC samples the maximum gain error was 5.785964799319724e-15 dB and maximum phase error was 6.661338147750939e-16 rad. Across 826 transient samples the maximum step error was 2.8583657950553842e-6 V. Final voltage was 0.9996645595320468 V at 0.008 s. The test decoded the 33,327-byte Bode PNG. |
| **B · Synthetic biomedical signal** · 1,000 Hz, 4 s, 0.001 V amplitude scale | The 85 Hz fourth-order Butterworth filter with forward-backward filtering increased SNR from −2.0557004905116525 to 26.827435795153587 dB, a **28.883136285665238 dB** gain. The 4,000 samples yielded 0.0007451137001062692 V RMS, 160 peaks and a 40 Hz dominant frequency. The test decoded the 75,474-byte signal and spectrum PNG. |
| **C · Parametric box** · 0.04 m × 25 mm × 12 mm | The reopened 684-byte binary STL had **12 triangles, 8 vertices and 18 edges**. The oriented surface was watertight, with 0 boundary edges and 0 non-manifold edges. Bounding corners were (0, 0, 0) and (40, 25, 12) mm. Extents dx, dy and dz were 40, 25 and 12 mm. Surface area was **3,560 mm²** and signed volume was **+12,000 mm³**. STL SHA-256 was `82865ce0d7ad6f937adbbdb2e0b3f1d18122d94683ee73f8a0c197d05837c1be`. |
| **D · Iris classification** · seed 42, standardized logistic regression | The stratified train/validation/test split was **90/30/30** with **0 overlapping rows**. Test accuracy was **0.9333333333333333** (28/30), macro F1 was **0.9333333333333332**, and validation accuracy was **0.9333333333333333**. The confusion matrix in class order 0, 1, 2 was `[[10,0,0],[0,9,1],[0,1,9]]` (rows are actual classes). Two independent fits produced identical evidence files. Repeating the entire invocation also reproduced the metrics, artifact digests and receipt evidence digest. |

The additional series RLC case used 50 Ω, 10 mH and 1 µF. Its measured cutoff was 2362.7277824042444 Hz. Maximum gain and phase errors were 9.643274665532876e-15 dB and 1.7763568394002505e-15 rad across 401 AC samples. Maximum step error was 0.000012747540952151581 V across 3,229 transient samples.

## Typed execution and permissions

1. **Validate the request.** Each entry point constructs a typed `Workflow` from `CircuitInput`, `SignalInput`, `CadInput` or `MlInput`. Deserialization rejects unknown input fields. A physical quantity carries a value and a unit. The validator checks the required dimension, converts millimeters to base SI meters and requires a positive finite result. CAD converts validated lengths to millimeters for STL coordinates. The circuit sweep spans 0.1–12 decades and the estimated transient is bounded to 50,000 steps. Signals require an integer sampling rate of 512–4,096 Hz, a duration of 2–12 s, a whole sample count and an amplitude of 1 nV–1 V. Each CAD dimension must be within 1e-6–1e9 mm. The ML seed is a u32.
2. **Admit the invocation.** The host supplies a canonical project directory and authenticated grants. The runner requires an exact match with a trusted grant for this project, workflow ID, project scope, capability version 2 and write permission. It checks issue and expiry times. When present, the scope digest binds the grant to the project ID and serialized typed request. A single-use grant creates an exclusive marker under the project root before execution and stays consumed after cancellation or timeout.
3. **Probe and execute.** Each admitted job probes its required tools inside a fresh project work directory. Linux requires a working Bubblewrap launcher. The host filesystem is mounted read-only, the job directory is writable, and the launcher uses PID isolation, process-group cleanup and a cleared environment. Network access follows host permissions. The shared deadline is at most 60 s and is shortened by grant expiry. Each captured stream has a 64 KiB limit. **Windows external solver isolation is `unsupported`** for v2. The Ubuntu CAD recipe uses Python and NumPy to write the mesh. FreeCAD is optional.
4. **Reopen and verify.** The host reopens allowlisted regular files, rejects links on Linux and caps each file at 8 MiB. Rust checks AC gain, phase and the step response against circuit theory. For the signal, it reconstructs the clean reference and verifies the timebase, RMS, SNR and peak count. For CAD, the private standard-library STL verifier reads binary or ASCII facets, checks that the oriented triangles form a single cycle around each vertex, and computes bounds, surface area and signed volume from the coordinates. The box requires 12 triangles, 8 vertices, 18 edges, a minimum corner at the origin and relative errors below 1e-6 for all three extents and the signed volume. For ML, the verifier checks the pinned dataset hash, disjoint stratified splits, training-only scaler statistics, reconstructed predictions and held-out metrics.
5. **Publish verified snapshots.** The runner writes the verified bytes to a project artifact directory and records sizes, SHA-256 digests and verification levels. The netlist and plots carry integrity verification. The receipt binds the workflow scope, probed capabilities, ordered output digests and execution status. Failure, cancellation and timeout return no published artifact references.

**Ngspice on a read-only host.** Ngspice 42's batch deck argument calls libc `tmpfile()`, which tried to write to the read-only host `/tmp` during acceptance. The runner writes a fixed `source circuit.cir` startup file into the fresh job directory, which serves as both the solver's HOME and working directory. Running `ngspice -b` then reads the generated deck there.

## Reproduce the checks

```sh
export CARGO_TARGET_DIR=/tmp/athena-v040-g
cargo fmt
cargo fmt --check
cargo test -p athena-tooling --test engineering_automation_v2 -- --nocapture
cargo test -p athena-tooling --lib engineering_v2
cargo test -p athena-tooling --test engineering_isolation_negative
cargo clippy -p athena-tooling --all-targets -- -D warnings
rustup run 1.99.1 cargo clippy -p athena-tooling --all-targets -- -D warnings
```

All 11 live acceptance tests, 3 STL verifier unit tests and 6 isolation tests passed. The live suite prints the measured values, artifact sizes, artifact hashes and receipt evidence digest. It checks PNG decoding and independently hashes the published files. The library tests also exercise both STL encodings, reversed winding, malformed records, open surfaces and two shells touching at one vertex.

The broader crate library run had 27 passed, 5 failed and 4 ignored. All five failures occurred in existing HTTP MCP fixtures when the workspace denied their attempts to bind a TCP listener at `127.0.0.1:0`. All three launcher policy unit tests passed.
