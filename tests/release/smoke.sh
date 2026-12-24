#!/usr/bin/env bash
# Installs a built release the way users do, before it is public, and uses it.
#
#   smoke.sh DIR TAG    DIR/TAG/ holds the release's files
#
# Serves DIR on localhost in place of GitHub's download address, installs with
# the plugin's own scripts and with the release's installer, then has each
# installed proob print its version, pass a correct property, and catch a bug.
# On Windows it validates a good and a broken declaration instead: no check runs
# there yet, because the adapters refuse the backslash in `tests\test_props.py`.
# Needs python with tools/python-tools.txt; on Windows, Git Bash.
set -euo pipefail
root=$(cd "$(dirname "$0")/../.." && pwd)
dir=$1 tag=$2
[ -f "$dir/$tag/sha256.sum" ] || { echo "smoke: no release in $dir/$tag" >&2; exit 1; }

tmp=$(mktemp -d)
# Not `python -m http.server`: it looks up the host's name before it listens,
# which takes over 30 seconds on GitHub's macOS runners. Port 0: any free one.
python -u -c '
import functools, http.server, socketserver, sys
files = functools.partial(http.server.SimpleHTTPRequestHandler, directory=sys.argv[1])
server = socketserver.ThreadingTCPServer(("127.0.0.1", 0), files)
print(server.server_address[1])
server.serve_forever()' "$dir" >"$tmp/port" 2>"$tmp/server.log" &
trap 'kill %1 2>/dev/null || true; rm -rf "$tmp" || true' EXIT
for _ in {1..30}; do
  port=$(tr -d '\r\n' <"$tmp/port")
  [ -z "$port" ] || break
  sleep 1
done
[ -n "$port" ] || { echo "smoke: the local server did not start" >&2; cat "$tmp/server.log" >&2; exit 1; }
export PROOB_RELEASE_BASE_URL="http://127.0.0.1:$port"
export PROOB_DOWNLOAD_URL="$PROOB_RELEASE_BASE_URL/$tag" PROOB_NO_MODIFY_PATH=1

# proob checks a git repository, and the fixture is only part of one.
cp -R "$root/tests/fixtures/py-repo" "$tmp/repo"
git -C "$tmp/repo" init --quiet
git -C "$tmp/repo" add --all
git -C "$tmp/repo" -c user.name=smoke -c user.email=smoke@example.com commit --quiet --message fixture

good() { "$@" run check 01K8V5NQ4A0F3R7Y2M9D6P1XPA --repo "$tmp/repo"; }
bad() { "$@" run check 01K8V5NQ4A0F3R7Y2M9D6P1XPB --repo "$tmp/repo"; }
caught=counterexample
case "$(uname -s)" in
  MINGW* | MSYS*)
    cp -R "$tmp/repo" "$tmp/broken"
    echo 'kind = "no such kind"' >"$tmp/broken/proob/properties/01K8V5NQ4A0F3R7Y2M9D6P1XPA.toml"
    good() { "$@" validate --repo "$tmp/repo"; }
    bad() { "$@" validate --repo "$tmp/broken"; }
    caught=01K8V5NQ4A0F3R7Y2M9D6P1XPA.toml
    ;;
esac

try() { # $1: how it was installed, rest: the command that runs proob
  local how=$1 out rc; shift
  out=$("$@" --version | tr -d '\r')
  # "proob X.Y.Z (commit)"
  [ "${out%% (*}" = "proob ${tag#v}" ] || { echo "smoke: $how: --version said '$out'" >&2; exit 1; }
  good "$@" || { echo "smoke: $how: a correct property did not pass" >&2; exit 1; }
  rc=0; out=$(bad "$@" 2>&1) || rc=$?
  echo "$out"
  case "$rc/$out" in 1/*"$caught"*) ;; *) echo "smoke: $how: the bug was not caught (exit $rc)" >&2; exit 1 ;; esac
  echo "smoke: $how: ok"
}

PROOB_HOME="$tmp/plugin" try "plugin script" "$root/scripts/proob"
case "$(uname -s)" in
  MINGW* | MSYS*)
    ps() { powershell -NoProfile -ExecutionPolicy Bypass "$@"; }
    PROOB_HOME=$(cygpath -w "$tmp/plugin-ps") try "plugin script (PowerShell)" \
      powershell -NoProfile -ExecutionPolicy Bypass -File "$(cygpath -w "$root/scripts/proob.ps1")"
    PROOB_INSTALL_DIR=$(cygpath -w "$tmp/installed") ps -Command "irm $PROOB_DOWNLOAD_URL/proob-installer.ps1 | iex"
    try "installer" "$(find "$tmp/installed" -name proob.exe)"
    ;;
  *)
    curl -fsSL "$PROOB_DOWNLOAD_URL/proob-installer.sh" | PROOB_INSTALL_DIR="$tmp/installed" sh
    try "installer" "$(find "$tmp/installed" -name proob -type f)"
    ;;
esac
