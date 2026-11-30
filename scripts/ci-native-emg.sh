#!/usr/bin/env bash
# Execute the synthetic study on the Linux candidate runner. The model and
# Ollama server belong to this job. Nothing is installed into an operator profile.
set -euo pipefail
repo=$(pwd -P)
stage=$(mktemp -d "${RUNNER_TEMP:-/tmp}/athena-emg-XXXXXX")
result="$repo/emg-acceptance"
test ! -e "$result"
server_pid=
cleanup() {
  local status=$?
  if [[ -d "$stage/study" ]]; then
    mkdir -p "$result/receipts"
    for receipt in outcome literature-search emg-analysis mission writing compile published-results; do
      if [[ -f "$stage/study/$receipt.json" ]]; then
        cp -- "$stage/study/$receipt.json" "$result/receipts/"
      fi
    done
  fi
  if [[ -n "$server_pid" ]]; then kill "$server_pid" 2>/dev/null || true; wait "$server_pid" 2>/dev/null || true; fi
  rm -rf -- "$stage"
  return "$status"
}
trap cleanup EXIT
download() { curl --proto '=https' --tlsv1.2 --retry 2 --fail --silent --show-error --location "$1" -o "$2"; }
download 'https://github.com/ollama/ollama/releases/download/v0.12.3/ollama-linux-amd64.tgz' "$stage/ollama.tgz"
echo "649ac33e3e22304f650207e4f6379dbc2c2397d840593caf5bba6605c2886229  $stage/ollama.tgz" | sha256sum --check --status
tar -xzf "$stage/ollama.tgz" -C "$stage" --wildcards './bin/ollama' './lib/ollama/libggml-base.so' './lib/ollama/libggml-cpu-*.so'
download 'https://api.github.com/repos/wuliao00/PriceLens/releases/tags/model-qwen3-0.6b-q4km-v1' "$stage/release.json"
# Match the pinned size in the release metadata, then authenticate the downloaded bytes.
model_url=$(jq -er '[.assets[] | select(.size == 396705472) | .browser_download_url] | if length == 1 then .[0] else error("model artifact missing") end' "$stage/release.json")
download "$model_url" "$stage/Qwen3-0.6B-Q4_K_M.gguf"
echo "ac2d97712095a558e31573f62f466a3f9d93990898b0ec79d7c974c1780d524a  $stage/Qwen3-0.6B-Q4_K_M.gguf" | sha256sum --check --status
cp scripts/fixtures/emg-acceptance/Modelfile "$stage/Modelfile"
export OLLAMA_HOST=127.0.0.1:14321 OLLAMA_MODELS="$stage/models" OLLAMA_NUM_PARALLEL=1
mkdir -m 700 "$stage/profile"
env HOME="$stage/profile" "$stage/bin/ollama" serve >"$stage/ollama.log" 2>&1 &
server_pid=$!
curl --fail --silent --retry 15 --retry-all-errors --retry-delay 1 "http://$OLLAMA_HOST/api/tags" >/dev/null
env HOME="$stage/profile" "$stage/bin/ollama" create athena-acceptance -f "$stage/Modelfile" >"$stage/model.log" 2>&1
python3 scripts/accept-native-emg.py --binary target/release/athena-native --model athena-acceptance:latest --endpoint "http://$OLLAMA_HOST" --output "$stage/study" --compile --compiler pdflatex
mkdir "$result"
cp "$stage/study/outcome.json" "$result/outcome.json"
report=$(jq -er '.report_directory' "$result/outcome.json")
cp -r -- "$stage/study/$report" "$result/manuscript"
jq -e '.mission_phase=="goal_met" and .compiled==true and .published_results_count>0' "$result/outcome.json" >/dev/null
