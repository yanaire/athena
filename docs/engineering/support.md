# Engineering support matrix

| Plugin or engine | Current support | Live coverage |
| --- | --- | --- |
| NumPy, SciPy, SymPy, Pandas, Polars, Matplotlib | Bundled scientific pack | Matrix product, ODE, FFT, symbolic calculus, statistics, PNG and CSV on Linux |
| NeuroKit2, MNE-Python, WFDB, NiBabel | Local physiological signal and NIfTI research pack | Synthetic ECG and EEG, public EMG windows, WFDB annotation round-trip and NIfTI slice on Linux |
| ngspice | Installed CLI registration, typed RC operating point, DC/AC/transient and Bode data | RC and changed resistance on Linux |
| KiCad | Registered CLI with pinned standalone board and schematic imports | ERC and DRC on Linux |
| CadQuery | Parametric through-hole solid and reopened STEP/STL export | Analytic volume and changed geometry on Linux |
| FreeCAD | Fixed API procedure from the #44 base | Prior live FreeCAD evidence is linked from [the baseline report](../integration/acceptance-report.md) |
| Gmsh, scikit-fem, SciPy | STEP meshing, linear elasticity and steady conduction | Mesh refinement, affine displacement and stress, changed CAD part and analytic temperature comparison on Linux |
| scikit-learn, PyTorch | Iris training with shared stratified splits and CPU evaluation | Actual logistic regression and two-layer neural network, confusion matrices and training curve on Linux |
| MATLAB | Existing narrow R2026a RC adapter in the baseline | Blocked locally by missing licensed installation |
| General Jupyter, GNU Octave, R, Julia, BioSPPy, PyWavelets, Slicer, remaining biomedical formats and engines | Planned | Pending |
| LTspice, PSpice, HDL tools, openEMS, KiCad editing and export, RLC | Planned engineering packs | Pending |
| OpenSCAD, Blender, build123d, commercial CAD, CalculiX, FEniCSx, OpenFOAM, ParaView and licensed solvers | Planned engineering packs | Pending |
| MLX, CUDA, ROCm, TensorFlow, Optuna, Hugging Face, ONNX Runtime, MLflow | Planned ML extensions | Pending |
| Robotics, chemistry, materials, bioinformatics, Plugin Factory | Planned | Pending |

| Platform | Runtime scope |
| --- | --- |
| Linux x86_64 | Live CLI coverage for the eight first-party entries. Python uses verified local wheel imports. The acceptance kernel exposed seccomp; Landlock was unavailable. Local ngspice and KiCad use process groups and `prlimit`. |
| Linux aarch64 | SDK path declared where matching wheels and system providers exist. The PyTorch CPU lock is x86_64 only. A native ARM execution is pending. |
| macOS Apple Silicon | Managed Python and the CLI adapters have a platform policy path through `sandbox-exec`. Compatible CPython, wheels and local executables must be installed. Live native integration and installed-app verification are pending. |
| Windows x64 | Added manifests report `unsupported` where the managed process policy and termination path are required. Existing Athena desktop workflows remain available through their separate contracts. |

Inline project publications in `publication.rs` retain the 8 MiB SQLite BLOB cap. Recipes accept at most one exact input edition of 4 MiB, and the standalone importer has its existing 1 MiB limit. The Managed Blob Store (`blob_store.rs`, `dataset_registry.rs`, `signal_tile.rs`, `nifti_brick.rs`, `nifti_mip.rs` and `nifti_mpr.rs`), its desktop IPC and the Large CSV, 8-channel Signal Pyramid and 3D NIfTI surfaces are implemented and verified by automated tests on `main`. The desktop registers 14 `native_blob_*` commands, including `native_blob_list`. Notebook runs require an available local Python interpreter; this does not add a managed hosted kernel. GPU acceleration, live remote HPC/Slurm acceptance and installed macOS and Windows GUI acceptance remain pending. Windows x64 external solver isolation is `unsupported`. One-time approvals and terminal receipts support result recovery. A live external MCP App and fully integrated Team delegation remain separate gates. [Blob IPC registrations](../../src-tauri/src/main.rs) · [Verified scope and remaining acceptance](../release/v0.3.0-release-candidate.md#verified-vs-unverified-feature-support)

The v0.4.0 M2 product code now includes native IPC and Workspace UI paths for local Python notebooks, plugin surfaces, remote compute, local AI model discovery, Engineering Automation v2 and reproducible project bundles. This establishes implementation and command registration, not blanket support for every host or provider. Remote HPC/Slurm, MLX/Metal/CUDA/ROCm hardware, Windows external solver isolation (`unsupported`), installed macOS/Windows GUI acceptance, and any live external endpoint remain subject to their own gates. See the [integrated M2 UI/IPC/runtime/permission/receipt matrix](../m2-product-connectivity.ko.md) and the [Variant handoff](../m2-variant-contract.ko.md) for the contract. Existing workspace and scientific surface support above remains separately bounded.
