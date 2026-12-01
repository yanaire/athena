#!/bin/sh
set -eu
export LC_ALL=C

if [ "$#" -ne 0 ] || [ "$(/usr/bin/uname -s)" != Darwin ]; then
  printf 'Run sh scripts/inspect-running-desktop.sh inside the macOS session running Athena.\n' >&2
  exit 2
fi

pid=$(/usr/bin/pgrep -x athena-desktop) || {
  printf 'No running Athena desktop process in this macOS instance.\n' >&2
  exit 1
}
case "$pid" in
  ''|*[!0-9]*) printf 'Expected exactly one running Athena desktop process.\n' >&2; exit 1 ;;
esac

exe=$(/bin/ps -ww -p "$pid" -o comm=)
case "$exe" in
  /*.app/Contents/MacOS/athena-desktop) app=${exe%/Contents/MacOS/athena-desktop} ;;
  *) printf 'The desktop process is not running from a macOS app bundle.\n' >&2; exit 1 ;;
esac

if /usr/bin/pgrep -P "$pid" -x 'athena-node|node' >/dev/null; then
  printf 'Unexpected Node child in the running app.\n' >&2
  exit 1
fi

/usr/bin/codesign --verify --deep --strict "$app"
printf 'Athena PID: %s\n' "$pid"
for name in athena-desktop athena-sandbox; do
  digest=$(/usr/bin/shasum -a 256 < "$app/Contents/MacOS/$name")
  printf '%s SHA-256: %s\n' "$name" "${digest%% *}"
done
if /usr/bin/xattr -p com.apple.quarantine "$app" >/dev/null 2>&1; then
  printf 'App quarantine: present\n'
else
  printf 'App quarantine: not observed\n'
fi
