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
| Jupyter, GNU Octave, R, Julia, BioSPPy, PyWavelets, Slicer, remaining biomedical formats and engines | Planned | Pending |
| LTspice, PSpice, HDL tools, openEMS, KiCad editing and export, RLC | Planned engineering packs | Pending |
| OpenSCAD, Blender, build123d, commercial CAD, CalculiX, FEniCSx, OpenFOAM, ParaView and licensed solvers | Planned engineering packs | Pending |
| MLX, CUDA, ROCm, TensorFlow, Optuna, Hugging Face, ONNX Runtime, MLflow | Planned ML extensions | Pending |
| Robotics, chemistry, materials, bioinformatics, remote compute, Plugin Factory | Planned | Pending |

| Platform | Runtime scope |
| --- | --- |
| Linux x86_64 | Live CLI coverage for the eight first-party entries. Python uses verified local wheel imports. The acceptance kernel exposed seccomp; Landlock was unavailable. Local ngspice and KiCad use process groups and `prlimit`. |
| Linux aarch64 | SDK path declared where matching wheels and system providers exist. The PyTorch CPU lock is x86_64 only. A native ARM execution is pending. |
| macOS arm64 and Intel | Managed Python and the CLI adapters have a platform policy path through `sandbox-exec`. Compatible CPython, wheels and local executables must be installed. Live native integration and installed-app verification are pending. |
| Windows x64 | Added manifests report `unsupported` where the managed process policy and termination path are required. Existing Athena desktop workflows remain available through their separate contracts. |

Project publications retain the native 8 MiB file cap. Recipes accept at most one exact input edition of 4 MiB, and the standalone importer has its existing 1 MiB limit. Managed blob storage, general notebook kernels, large-data performance and GPU backends are pending. One-time approvals and terminal receipts support result recovery. A live external MCP App, fully integrated Team delegation and installed desktop acceptance remain separate gates.
