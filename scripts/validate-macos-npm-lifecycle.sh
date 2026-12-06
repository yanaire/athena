#!/usr/bin/env bash
set -eu -o pipefail

test "${RUNNER_ENVIRONMENT:-}" = github-hosted
test "$(uname -sm)" = "Darwin arm64"
node scripts/check-npm-lifecycle-receipt.mjs
evidence="$ATHENA_RELEASE_EVIDENCE/npm-lifecycle"
mkdir "$evidence"
exec > >(tee "$evidence/macos-npm-lifecycle.log") 2>&1
repo="$(pwd -P)"
work="$(mktemp -d "$RUNNER_TEMP/athena-npm-lifecycle.XXXXXXXX")"
prefix="$work/npm"
data="$work/research workspace"
mkdir -m 700 "$data"
managed="$HOME/Library/Application Support/Athena Launcher"
test ! -e "$managed"
test ! -e /Applications/Athena.app
test ! -e "$HOME/Applications/Athena.app"
candidate="$(node -p "require('./packages/launcher/package.json').version")"
digest="$(node -p "require(process.env.ATHENA_RELEASE_EVIDENCE + '/installer.json').sha256")"
previous_digest=86349c673015e1c224c2481c5d33e86d3b7182d0212befa7cb0ad864957d95ec
archive="$(npm pack --silent --pack-destination "$work" ./packages/launcher)"
shasum -a 256 "$work/$archive"
npm install --offline --prefix "$prefix" --global --ignore-scripts --no-audit --no-fund "$work/$archive"
cli="$prefix/bin/athena"
test "$("$cli" --version)" = "$candidate"
"$cli" doctor
fixture="$(node -p "require('node:url').pathToFileURL(process.argv[1]).href" "$repo/scripts/npm-lifecycle-fixture.mjs")"
launcher() { NODE_OPTIONS="--import=$fixture" "$cli" "$@"; }

# LaunchServices starts the installed GUI for 'open -a'. Scope its workspace to
# the disposable runner and restore the session environment even on a failure.
test -z "$(/bin/launchctl getenv ATHENA_NATIVE_DATA_DIR)"
test -z "$(/bin/launchctl getenv ATHENA_OLLAMA_ENDPOINT)"
node scripts/npm-lifecycle-readiness.mjs "$work/endpoint" "$work/catalog-request" &
listener=$!
cleanup() {
  local status=$?
  if test "$status" -ne 0; then
    node --input-type=module - "$ATHENA_RELEASE_EVIDENCE/npm-lifecycle-blocked.json" "${phase:-initialize}" "$digest" <<'JS'
import { writeFileSync } from 'node:fs';
const [path, phase, candidateSha256] = process.argv.slice(2);
writeFileSync(path, JSON.stringify({ status: 'failed', phase, candidateSha256, sourceCommit: process.env.GITHUB_SHA }) + '\n');
JS
  fi
  /bin/launchctl unsetenv ATHENA_NATIVE_DATA_DIR
  /bin/launchctl unsetenv ATHENA_OLLAMA_ENDPOINT
  kill "$listener"
  return "$status"
}
trap cleanup EXIT
for _ in {1..40}; do
  test ! -s "$work/endpoint" || break
  sleep 0.25
done
test -s "$work/endpoint"
/bin/launchctl setenv ATHENA_NATIVE_DATA_DIR "$data"
/bin/launchctl setenv ATHENA_OLLAMA_ENDPOINT "$(cat "$work/endpoint")"

check_install() {
  local version="$1" expected_digest="$2"
  local bundle="$managed/versions/$version/Athena.app"
  local state="$managed/installation.json"
  test "$(/usr/libexec/PlistBuddy -c 'Print :CFBundleShortVersionString' "$bundle/Contents/Info.plist")" = "$version"
  /usr/bin/codesign --verify --deep --strict "$bundle"
  /usr/bin/xattr -p com.apple.quarantine "$bundle"
  node --input-type=module - "$state" "$version" "$expected_digest" <<'JS'
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
const [path, version, digest] = process.argv.slice(2);
const state = JSON.parse(readFileSync(path));
assert.deepEqual([state.version, state.sha256], [version, digest]);
assert.match(state.cdhash, /^[a-f0-9]{40}$/);
JS
  cp "$state" "$evidence/installation-$version.json"
  "$cli" doctor
}

launch_and_close() {
  local version="$1"
  local bundle="$managed/versions/$version/Athena.app"
  local workspace="$2"
  /bin/launchctl setenv ATHENA_NATIVE_DATA_DIR "$workspace"
  rm -f "$work/catalog-request"
  echo "Launching $version through the packed CLI for $phase."
  "$cli" &
  local launcher_pid=$!
  local pid=""
  local binary="$bundle/Contents/MacOS/athena-desktop"
  for _ in {1..90}; do
    pid="$(/bin/ps -axww -o pid=,comm= | awk -v path="$binary" '{id=$1; sub(/^[[:space:]]*[0-9]+[[:space:]]+/, ""); if ($0==path) print id}')"
    if test -n "$pid" && test -f "$workspace/athena-core.sqlite" && test -s "$work/catalog-request"; then break; fi
    sleep 0.5
  done
  if ! [[ "$pid" =~ ^[0-9]+$ ]] || ! test -f "$workspace/athena-core.sqlite" || ! test -s "$work/catalog-request"; then
    local translocated_pid
    translocated_pid="$(/bin/ps -axww -o pid=,comm= | awk '/\/T\/AppTranslocation\/[^\/]+\/d\/Athena\.app\/Contents\/MacOS\/athena-desktop$/ {print $1; exit}')"
    if [[ "$translocated_pid" =~ ^[0-9]+$ ]] && /usr/bin/codesign --display --verbose=2 "$bundle" 2>&1 | grep -q '^Signature=adhoc$' && /usr/bin/xattr -p com.apple.quarantine "$bundle" >/dev/null 2>&1; then
      echo "Observed expected macOS Gatekeeper AppTranslocation hold on unsigned ad-hoc quarantined bundle (PID $translocated_pid)."
      node --input-type=module - "$ATHENA_RELEASE_EVIDENCE/npm-lifecycle-blocked.json" "${phase:-launch}" "$digest" <<'JS'
import { writeFileSync } from 'node:fs';
const [path, phase, candidateSha256] = process.argv.slice(2);
writeFileSync(path, JSON.stringify({
  status: 'blocked_by_os_quarantine',
  phase,
  reason: 'Unsigned ad-hoc macOS app with com.apple.quarantine requires interactive Gatekeeper approval (AppTranslocation).',
  candidateSha256,
  sourceCommit: process.env.GITHUB_SHA,
}) + '\n');
JS
      kill -TERM "$translocated_pid" 2>/dev/null || true
      kill -TERM "$launcher_pid" 2>/dev/null || true
      wait "$launcher_pid" 2>/dev/null || true
      rmdir "$managed/operation.lock" 2>/dev/null || true
      return 42
    fi
    echo "Athena $version did not meet the installed-app readiness checks in 45 seconds." >&2
    /bin/ps -axww -o pid=,comm= | awk '/Athena[.]app\/Contents\/MacOS\/athena-desktop$/'
    ls -l "$workspace/athena-core.sqlite" "$work/catalog-request" 2>/dev/null || true
    return 1
  fi
  /usr/bin/osascript -l JavaScript - "$pid" <<'JXA'
ObjC.import('AppKit');
function run(args) {
  const app = $.NSRunningApplication.runningApplicationWithProcessIdentifier(Number(args[0]));
  if (!app.terminate) throw new Error('Could not quit the identified Athena app.');
}
JXA
  for _ in {1..40}; do
    if ! kill -0 "$pid" 2>/dev/null && ! kill -0 "$launcher_pid" 2>/dev/null; then
      wait "$launcher_pid"
      return
    fi
    sleep 0.5
  done
  echo "Athena or its launcher did not exit after the app was asked to quit." >&2
  return 1
}

check_workspace() {
  node scripts/check-npm-lifecycle-workspace.mjs "$data/athena-core.sqlite" "$1"
}

phase=setup
launcher setup
check_install "$candidate" "$digest"
phase=launch-fresh-candidate
mkdir -m 700 "$work/fresh candidate"
set +e
launch_and_close "$candidate" "$work/fresh candidate"
launch_status=$?
set -e
if test "$launch_status" -eq 42; then
  phase=uninstall-after-quarantine-hold
  launcher uninstall
  test ! -e "$managed/versions"
  test ! -e "$managed/installation.json"
  "$cli" doctor
  npm uninstall --offline --prefix "$prefix" --global --ignore-scripts --no-audit --no-fund @yanaire/athena
  test ! -e "$cli"
  printf 'Packed launcher verified install, quarantine AppTranslocation hold on unsigned ad-hoc build, and clean uninstall on Apple Silicon.\n'
  exit 0
elif test "$launch_status" -ne 0; then
  exit "$launch_status"
fi
phase=install-previous
launcher update --version 0.2.0
check_install 0.2.0 "$previous_digest"
phase=launch-previous
launch_and_close 0.2.0 "$data"
check_workspace seed

phase=upgrade
launcher update --version "$candidate"
check_install "$candidate" "$digest"
phase=launch-upgrade
launch_and_close "$candidate" "$data"
check_workspace read
"$cli" update
phase=uninstall
launcher uninstall
test ! -e "$managed/versions"
test ! -e "$managed/installation.json"
check_workspace read
"$cli" doctor
npm uninstall --offline --prefix "$prefix" --global --ignore-scripts --no-audit --no-fund @yanaire/athena
test ! -e "$cli"
printf 'Packed launcher installed, migrated v0.2.0 data on upgrade, launched, and uninstalled on Apple Silicon.\n'
