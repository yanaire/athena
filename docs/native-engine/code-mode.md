# Native Code Mode

Code Mode runs an approved JavaScript function body in Athena's offline Wasmtime/QuickJS helper. The body can dynamically dispatch the subset of native read-only tools that the operator selected for this run. This ports the exact contract pins, callback data flow and result traces from PR #31 at `342de79ec85b695839976c19b95e782ee5dee2bf`. [Upstream Code Mode implementation](https://github.com/yanaire/athena/tree/342de79ec85b695839976c19b95e782ee5dee2bf/runtime).

```sh
athena-native tool code-mode catalog
athena-native tool code-mode catalog --id athena.artifacts.read_file
athena-native tool code-mode catalog --id athena.analysis.csv_statistics
athena-native tool import --db "$native_db" --project "$project_id" \
  --file compose.mjs --name compose.mjs --format plain
athena-native tool code-mode run --db "$native_db" --project "$project_id" \
  --runtime-dir "$trusted_runtime" --script compose.mjs@1 \
  --grant-edition measurements.csv@1 --tool "$read_contract_sha256" \
  --tool "$csv_contract_sha256" --output composed.json --approve
```

Use a staged or app-owned helper built with native Code Mode support. This function body uses the granted artifact edition to choose its numeric input and execute both tools.

```js
const artifact = await call({ ...tools["athena.artifacts.read_file"], args: inputs[0] });
const numbers = artifact.text.trim().split("\n").slice(1).map(value => Number(value) * 2);
const summary = await call({
  ...tools["athena.analysis.csv_statistics"],
  args: { csv: "voltage\n" + numbers.join("\n"), column: "voltage" }
});
return { mean: summary.statistics[0].mean, count: summary.rowCount };
```

Each call must match a granted tool ID, version and digest. The artifact tool requires an explicitly granted project edition and its exact SHA-256. The guest sees the pinned metadata in `inputs` and can obtain content only by asking the host. The host validates the CSV arguments and the native summary. It records the actual order and digests of host arguments and results separately from the guest's returned JSON. The publication records the exact script edition and the verified bridge, helper and guest module digests.

A run permits up to two granted contracts, four editions, and eight sequential calls. Limits include 16 KiB source, 8 KiB arguments per call, 128 KiB per tool reply, 512 KiB total replies, and a 32 KiB JSON summary. The WASI helper supplies its existing memory, CPU, wall-time, descriptor and network limits. Code Mode preopens the read-only bridge workspace and grants no writable output filenames. Approval, cancellation, invalid intermediates and guest exits are checked before publishing a result.

The macOS fixture performed both real callbacks, published the mean of 8, and verified the exported publication's digest. [Recorded execution](evidence/native-code-mode.json).

This CLI subset exposes sequential immutable artifact reads and the bundled CSV computation. Legacy research-board callbacks, parallel calls, model-driven Code Mode and unfinished run traces remain pending.
