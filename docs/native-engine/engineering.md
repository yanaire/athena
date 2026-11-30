# Native RC measurement

The operator can approve one fixed ngspice run in a native project. Supply resistance in ohms, capacitance in farads and one AC frequency in hertz.

```sh
athena-native engineering rc-low-pass --db "$native_db" --project "$project_id" \
  --resistance-ohms 1000 --capacitance-farads 1e-6 --frequency-hz 159.15494309189535 \
  --approve-local-process
athena-native engineering receipt --db "$native_db" --project "$project_id" --run "$run_id"
```

Athena creates the one-pole netlist with a 1 V AC source and runs the installed simulator in a temporary directory. The selected operation supplies no user netlist, command or model output to the process. The process uses a reduced environment, disabled user startup file loading, a five-second execution limit and bounded output pipes.

The execution receipt contains the simulated gain in V/V, phase in degrees, generated netlist, and SHA-256 hashes for the simulator executable, netlist and captured streams. The project publication binds the result bytes to a version and SHA-256. The current discovery paths cover standard macOS and Linux installations. The local simulator runs with the operator's normal account permissions.

## Headless MATLAB RC curve on macOS

The `matlab-rc-low-pass` command uses the installed R2026a launcher at `/Applications/MATLAB_R2026a.app/bin/matlab`. It requires an installation that can start a local offline MATLAB batch. The three inputs are finite values with inclusive ranges of 10⁻³ to 10¹² Ω, 10⁻¹⁵ to 1 F, and 10⁻⁶ to 10⁹ Hz.

```sh
athena-native engineering matlab-rc-low-pass --db "$native_db" --project "$project_id" \
  --resistance-ohms 1000 --capacitance-farads 1e-6 --frequency-hz 159.15494309189535 \
  --approve-local-process
athena-native engineering receipt --db "$native_db" --project "$project_id" --run "$run_id"
athena-native research export --db "$native_db" --project "$project_id" \
  --edition "$figure_name@1" --output response.png
```

The CLI starts one fixed script with numeric inputs, a temporary startup folder and preferences, no figure windows, and IP networking blocked. The process group is stopped on cancellation or after 60 seconds. The MATLAB script evaluates the one-pole transfer function for 41 frequencies from one hundredth to one hundred times the selected frequency. Athena checks all gain and phase values against the analytical transfer function and decodes the bounded PNG. The measurement record, CSV, and PNG are saved together as project editions. Use the exact names, versions, and digests printed by the command to verify or export them.

The installed launcher on the acceptance Mac exited before completing the bounded offline batch. The temporary project held no MATLAB editions. The ngspice runner completed at the same component values and frequency, and its saved receipt was revalidated. [Recorded engineering acceptance](evidence/matlab-rc-acceptance.json).

An operator with a working offline installation can run the opt-in end-to-end test using `cargo test -p athena-cli --test native_engineering local_matlab_publications_are_verified_and_project_scoped -- --ignored`. [MathWorks macOS batch startup documentation](https://www.mathworks.com/help/matlab/ref/matlabmacos.html).
