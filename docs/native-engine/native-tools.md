# Native evidence tools

The native CLI takes explicit project-scoped artifact editions. Use `tool import` to freeze a bounded local file in a managed project. Later edits to that file leave the imported edition intact. The catalog reports the bundled MCP identity and the version and digest of the artifact-read contract.

```sh
athena-native tool catalog
athena-native tool import --db ./native-data/study.db --project PROJECT \
  --file measurements.csv --name measurements.csv --format csv
athena-native tool read --db ./native-data/study.db --project PROJECT \
  --edition measurements.csv@1 --contract CONTRACT_SHA256 --sha256 INPUT_SHA256
athena-native tool csv --db ./native-data/study.db --project PROJECT \
  --edition measurements.csv@1 --column voltage --output statistics.json
```

The CSV command starts Athena's bundled `athena-measurements` worker over MCP stdio. The host negotiates MCP 2025-06-18, checks the worker identity and exact listed tool schema, and dispatches `calculate_csv`. The worker sees the staged CSV and its one declared result path. The host waits for exit, checks the exact result bytes and v1 summary schema against the worker receipt, and publishes an immutable output edition. The CLI returns the source edition, output receipt and worker digest. Timeout and cancellation stop the worker and discard unpublished data.

## Offline Python and QuickJS

Use the installed or prepared Wasmtime runtime directory. Import the script with `--format plain` and supply exact input editions. The selected guest reads from `/workspace` and writes its declared new file under `/outputs`.

```sh
athena-native tool import --db ./native-data/study.db --project PROJECT \
  --file mean.py --name mean.py --format plain
athena-native tool analyze --db ./native-data/study.db --project PROJECT \
  --runtime-dir ./.analysis-runtime/staged --language python --script mean.py@1 \
  --input measurements.csv@1 --output result.json --format json --timeout-ms 10000
```

Select `--language quickjs` for an approved `.mjs` or `.js` script. The CLI verifies the selected guest module and existing Wasmtime helper against the installation's provenance manifest. The helper receives a private copy of the approved inputs, an empty environment and explicit output names. The helper enforces read-only input preopens, a single declared writable basename for this command, and disabled guest network access. The CLI bounds stdout and stderr, checks the helper's readiness and exit, validates the declared output and publishes the result with a SHA-256 receipt. Use an app-owned installation or a trusted staged build.

The native read contract supports a single exact text edition. Use offline analysis for a static set of snapshotted input files and [Code Mode](code-mode.md) for guest-driven calls to an approved native tool catalog. Manual external MCP calls use their [separate registry](streamable-http-mcp.md).

The CLI fixture exercised the bundled stdio worker and reopened its result edition. The arm64 Wasmtime smoke used staged CPython 3.15.2 and QuickJS-ng 0.18.0. Both guests read the pinned vector `2,4,6` and published a mean of 4.0. The helper denied writes to undeclared filenames and the timed-out QuickJS run published no edition.

```sh
ATHENA_TEST_ANALYSIS_RUNTIME="$PWD/.analysis-runtime/staged" \
  cargo test -p athena-cli --test native_tools --locked -- --ignored
```

## Running the packaged WASI tools

Use `--runtime-dir .analysis-runtime/staged` after `npm run analysis:prepare`, or select `Contents/Resources/host/analysis-runtime` inside the installed macOS app. The native CLI verifies the Wasm module digest. For the installed layout it also verifies the signed Athena app and its nested executables, then records the actual signed helper digest in the Code Mode receipt. The build-input hash recorded before Apple codesigning is retained in the package manifest. Windows uses `host/analysis-runtime` and checks the installed executable against the build pin. Both Python and QuickJS jobs, including sequential Code Mode callbacks, ran against the signed macOS bundle.
