// Snapshot T3's fixed model manifests and engine checksums. This is only
// used by maintainers when updating the fork or comparing against upstream.
import { readFile, writeFile } from "node:fs/promises";
import { stripTypeScriptTypes } from "node:module";
import { resolve } from "node:path";
import assert from "node:assert/strict";
const base = resolve(process.env.T3_SOURCE || "../..");
const read = (file) => readFile(resolve(base, file), "utf8");
const speech = (file) => read("apps/server/src/speech/" + file);
const catalog = JSON.parse(await speech("catalog.json"));
const code = await speech("LocalSpeechSynthesis.ts");
const range = (start, end) => {
  const a = code.indexOf(start),
    b = code.indexOf(end, a);
  assert(a !== -1 && b > a);
  return code.slice(a, b);
};
const models = stripTypeScriptTypes(
  [
    await read("packages/audio-cpp/src/runtime.ts"),
    await speech("silero.ts"),
    'const supertonicText = "supertonic";',
    range("const AUDIO_CPP_GGUF =", "const modelFiles ="),
    range("const SPEECH_ALIGNER_FILE:", "export function localSynthesisLanguage"),
    "export {RUNTIMES,LOCAL_SYNTHESIS_MODELS,SPEECH_ALIGNER_FILE};",
  ].join("\n"),
);
const { RUNTIMES, SILERO_VAD, LOCAL_SYNTHESIS_MODELS, SPEECH_ALIGNER_FILE } = await import(
  "data:text/javascript;base64," + Buffer.from(models).toString("base64")
);
const packages = {};
const lock = await read("pnpm-lock.yaml");
for (const [, name, version, hash] of lock.matchAll(
  /'@transcribe-cpp\/([a-z0-9-]+)@([0-9.]+)':\s+resolution: \{integrity: sha512-([A-Za-z0-9+/=]+)\}/g,
)) {
  assert.equal(version, catalog.engineVersion);
  const key = name.split("-").slice(0, 2).join("-");
  assert(!packages[key]);
  const url =
    "https://registry.npmjs.org/@transcribe-cpp/" + name + "/-/" + name + "-" + version + ".tgz";
  const library = key.startsWith("darwin")
    ? "libtranscribe.dylib"
    : key.startsWith("win32")
      ? "transcribe.dll"
      : "libtranscribe.so";
  packages[key] = { url, library: "package/" + library, sha512: hash };
}
assert.equal(Object.keys(packages).length, 5);
assert.equal(Object.keys(RUNTIMES).length, 6);
const out = {
  ...catalog,
  transcribe: packages,
  speak: RUNTIMES,
  vad: SILERO_VAD,
  synthesis: LOCAL_SYNTHESIS_MODELS,
  aligner: SPEECH_ALIGNER_FILE,
};
const file = new URL("./voice.json", import.meta.url);
const json = JSON.stringify(out, null, 2) + "\n";
if (process.argv.includes("--check"))
  assert.ok((await readFile(file, "utf8")) === json, "Run node server/contracts/voice.mjs");
else await writeFile(file, json);
console.log(
  "Verified",
  out.models.length,
  "speech models,",
  out.synthesis.length,
  "voice models and their native libraries",
);
