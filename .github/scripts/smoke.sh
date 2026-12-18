#!/usr/bin/env bash
# Runs the program from a release archive, as a person who downloaded it would.
#
#     bash .github/scripts/smoke.sh ARCHIVE VERSION TARGET REPO_DIR [PYTHON]
#
# ARCHIVE is silverplate-vVERSION-TARGET.tar.gz (or .zip for Windows); REPO_DIR is the checkout
# the archive was built from (for examples/); PYTHON unpacks the zip on Windows. The release
# workflow and .github/scripts/release-mac-local.sh both run this file, so an archive built on
# the maintainer's Mac passes the same test as one built on a GitHub machine.
set -euo pipefail

[ $# -ge 4 ] || { echo "usage: smoke.sh ARCHIVE VERSION TARGET REPO_DIR [PYTHON]" >&2; exit 2; }
archive=$(cd "$(dirname "$1")" && pwd)/$(basename "$1")
v=$2
target=$3
repo=$(cd "$4" && pwd)
py=${5:-python3}

case "$(uname -s)" in
  Darwin) os=macOS ;;
  Linux) os=Linux ;;
  *) os=Windows ;;
esac
exe=""; [ "$os" = Windows ] && exe=.exe

work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
if [ "$os" = Windows ]; then
  "$py" -m zipfile -e "$archive" "$work"
else
  tar -xzf "$archive" -C "$work"
fi
cd "$work/silverplate-v$v-$target"

[ "$(./silverplate$exe --version | tr -d '\r')" = "silverplate $v" ]
# A draft with listed words: findings, exit 1. A clean one: exit 0.
set +e
./silverplate$exe check --lists-dir lists "$repo/examples/draft-ko.md" > found.txt
code=$?
set -e
[ "$code" = 1 ] || { cat found.txt; echo "check exited $code, not 1" >&2; exit 1; }
grep -q 'draft-ko.md:[0-9]*: ' found.txt
printf 'Line 3 ran all week.\n' > clean.md
./silverplate$exe check --lists-dir lists clean.md
mcp_out=$(printf '%s\n%s\n%s\n' \
  '{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-03-26","capabilities":{},"clientInfo":{"name":"smoke","version":"0"}}}' \
  '{"jsonrpc":"2.0","method":"notifications/initialized"}' \
  '{"jsonrpc":"2.0","id":2,"method":"tools/list","params":{}}' \
  | ./silverplate$exe mcp --lists-dir lists)
echo "$mcp_out" | grep -q '"check_text"'
if [ "$os" = macOS ]; then otool -l silverplate | grep -A4 LC_BUILD_VERSION | grep -q 'minos 11.0'; fi
if [ "$os" = Linux ]; then
  file silverplate | grep -Eq 'static(ally|-pie) linked'
  grep -qx '## musl 1.2.5' THIRD-PARTY-LICENSES.md
fi
if [ "$os" = Windows ] && grep -qaiE 'vcruntime140|api-ms-win-crt-' silverplate.exe; then
  echo "silverplate.exe needs the Visual C++ runtime" >&2
  exit 1
fi
echo "smoke test passed: $(basename "$archive")"
