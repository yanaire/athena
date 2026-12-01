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
# Use versioned asset paths without an anonymous API lookup. Retry transient host errors
# and authenticate the downloaded bytes before extraction or model import.
download() {
  local component=$1 url=$2 destination=$3 digest=$4 http_status curl_status
  printf 'Downloading %s\n' "$component"
  http_status=$(curl --proto '=https' --proto-redir '=https' --tlsv1.2 --location --fail --silent \
    --connect-timeout 20 --max-time 600 --retry 2 --retry-all-errors --retry-max-time 600 \
    --output "$destination" --write-out '%{http_code}' "$url") || {
    curl_status=$?
    printf '%s download failed (HTTP %s, curl %d)\n' "$component" "$http_status" "$curl_status" >&2
    return "$curl_status"
  }
  if ! printf '%s  %s\n' "$digest" "$destination" | sha256sum --check --status; then
    printf '%s checksum verification failed\n' "$component" >&2
    return 1
  fi
}
download 'Ollama server' 'https://github.com/ollama/ollama/releases/download/v0.12.3/ollama-linux-amd64.tgz' \
  "$stage/ollama.tgz" '649ac33e3e22304f650207e4f6379dbc2c2397d840593caf5bba6605c2886229'
tar -xzf "$stage/ollama.tgz" -C "$stage" --wildcards './bin/ollama' './lib/ollama/libggml-base.so' './lib/ollama/libggml-cpu-*.so'
download 'Qwen3 model weights' 'https://github.com/wuliao00/PriceLens/releases/download/model-qwen3-0.6b-q4km-v1/Qwen3-0.6B-Q4_K_M.gguf' \
  "$stage/Qwen3-0.6B-Q4_K_M.gguf" 'ac2d97712095a558e31573f62f466a3f9d93990898b0ec79d7c974c1780d524a'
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
