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
