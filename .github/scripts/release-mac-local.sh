#!/usr/bin/env bash
# Builds, on the maintainer's own Apple-chip Mac, the two release files that the release workflow
# builds on a GitHub Apple-chip Mac, for the times GitHub has none free: the Apple-chip archive
# and the Claude Desktop extension. Then makes the draft release from them and from the archives
# the workflow did build.
#
#     bash .github/scripts/release-mac-local.sh build TAG WORK_DIR
#     bash .github/scripts/release-mac-local.sh draft TAG WORK_DIR RUN_ID NOTES_FILE
#
# `build` clones the public repository at TAG into WORK_DIR (a new or empty folder), never a
# working copy, and follows .github/workflows/release.yml: the Rust version and the macOS floor are
# read from that file, the tests run first, package.py packs the archive and smoke.sh runs it.
# rustup and cargo get folders of their own inside WORK_DIR, and every folder of this computer is
# mapped away, so the files hold no path of it; the script checks that before it ends.
#
# `draft` takes the run of the release workflow for TAG (RUN_ID): its Linux, Windows and Intel Mac
# jobs must have passed. It cancels the run if the Apple-chip jobs still wait, downloads the
# archives, adds the two files built here, writes SHA256SUMS and makes a draft release with
# NOTES_FILE as its notes. Publishing the draft is left to a person. Say in the notes and in the
# README which files were built on the maintainer's Mac.
set -euo pipefail

REPO=${SILVERPLATE_REPO:-ie-on-ai/silverplate}
# Where `build` clones from. Set it to try the script on a copy; a release is built from the default.
CLONE_URL=${SILVERPLATE_CLONE_URL:-https://github.com/$REPO.git}
TARGET=aarch64-apple-darwin

die() { echo "release-mac-local: $*" >&2; exit 1; }

usage() {
  sed -n '2,9p' "$0" | sed 's/^# \{0,1\}//' >&2
  exit 2
}

# A python3 with tomllib (3.11 or later); the one in /usr/bin on macOS may be older.
find_python() {
  local c
  for c in python3 python3.14 python3.13 python3.12 python3.11 /opt/local/bin/python3 /opt/homebrew/bin/python3; do
    if command -v "$c" >/dev/null 2>&1 && "$c" -I -c 'import tomllib' 2>/dev/null; then
      command -v "$c"
      return
    fi
  done
  die "no python3 with tomllib (3.11 or later) was found"
}

# Fails when a file under the folders given holds the user's name or a folder of this computer.
# It prints counts only: the output may be read by others.
check_no_private_text() {
  local found=0 text n
  # The folder that holds the home folders, so another user's path is found too.
  for text in "$USER" "$HOME" "$(dirname "$HOME")/" "$WORK" "${TMPDIR:-/tmp}"; do
    n=$(LC_ALL=C grep -rlaF -- "$text" "$@" 2>/dev/null | wc -l | tr -d ' ')
    [ "$n" = 0 ] || { found=1; echo "private text found in $n file(s)" >&2; }
  done
  [ "$found" = 0 ]
}

build() {
  [ "$(uname -s)-$(uname -m)" = Darwin-arm64 ] || die "this builds on an Apple-chip Mac only"
  local src=$WORK/src py
  [ ! -e "$src" ] || die "$src exists already; give a new or empty folder"
  py=$(find_python)

  git clone -q --branch "$TAG" "$CLONE_URL" "$src"
  cd "$src"
  [ "$(git describe --tags --exact-match)" = "$TAG" ] || die "the clone is not at $TAG"
  local wf=.github/workflows/release.yml rust floor v
  rust=$(sed -n 's/^  RUST: "\(.*\)"$/\1/p' "$wf")
  floor=$(sed -n 's/^ *MACOSX_DEPLOYMENT_TARGET: "\(.*\)"$/\1/p' "$wf")
  [ -n "$rust" ] && [ -n "$floor" ] || die "$wf names no Rust version or no macOS floor"
  v=$(sed -n 's/^version = "\(.*\)"$/\1/p' Cargo.toml | head -n 1)
  [ "$TAG" = "v$v" ] || die "the tag $TAG is not v$v, the version of silverplate"

  export RUSTUP_HOME=$WORK/rustup CARGO_HOME=$WORK/cargo
  export PATH=$CARGO_HOME/bin:$PATH
  export SILVERPLATE_RECORD=0 MACOSX_DEPLOYMENT_TARGET=$floor
  export CARGO_TARGET_AARCH64_APPLE_DARWIN_RUSTFLAGS="--remap-path-prefix=$HOME=/home --remap-path-prefix=$CARGO_HOME=/cargo --remap-path-prefix=$RUSTUP_HOME=/rustup --remap-path-prefix=$src=/silverplate"
  if [ ! -x "$CARGO_HOME/bin/rustup" ]; then
    curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs \
      | sh -s -- -y --profile minimal --default-toolchain none --no-modify-path
  fi
  rustup toolchain install "$rust" --profile minimal --target "$TARGET"
  rustup default "$rust"
  [ "$(command -v cargo)" = "$CARGO_HOME/bin/cargo" ] || die "cargo is not the one in $CARGO_HOME"
  echo "== $TAG at $(git rev-parse --short HEAD), $(rustc --version), macOS floor $floor"

  echo "== tests"
  cargo test --locked --workspace --no-fail-fast --target "$TARGET"
  echo "== build"
  cargo build --release --locked --target "$TARGET" -p silverplate
  echo "== archive"
  "$py" .github/scripts/package.py "$TARGET" "$v" "target/$TARGET/release" "$WORK/out"
  bash .github/scripts/smoke.sh "$WORK/out/silverplate-v$v-$TARGET.tar.gz" "$v" "$TARGET" . "$py"
  echo "== extension"
  "$py" -I scripts/build-mcpb.py --lists lists
  "$py" -I scripts/verify-mcpb.py target/mcpb/silverplate.mcpb
  cp target/mcpb/silverplate.mcpb "$WORK/out/"

  echo "== no text of this computer in the files"
  local scan=$WORK/scan
  rm -rf "$scan" && mkdir -p "$scan/archive" "$scan/extension"
  tar -xzf "$WORK/out/silverplate-v$v-$TARGET.tar.gz" -C "$scan/archive"
  unzip -q "$WORK/out/silverplate.mcpb" -d "$scan/extension"
  check_no_private_text "$scan" || { rm -rf "$WORK/out"; die "the files hold text of this computer; nothing was kept"; }
  rm -rf "$scan"
  echo "built: $WORK/out/silverplate-v$v-$TARGET.tar.gz and $WORK/out/silverplate.mcpb"
}

draft() {
  local v=${TAG#v} local_archive
  local_archive=$WORK/out/silverplate-$TAG-$TARGET.tar.gz
  [ -f "$local_archive" ] && [ -f "$WORK/out/silverplate.mcpb" ] || die "run build first: $WORK/out lacks the two files"
  [ -f "$NOTES" ] || die "no notes file at $NOTES"
  # gh would make a second release for the same tag without a word.
  [ -z "$(gh api "repos/$REPO/releases" --paginate --jq ".[] | select(.tag_name == \"$TAG\") | .id")" ] \
    || die "a release or a draft for $TAG exists already"
  [ "$(gh run view "$RUN" -R "$REPO" --json headBranch,workflowName --jq '"\(.workflowName) \(.headBranch)"')" = "release $TAG" ] \
    || die "run $RUN is not the release workflow's run for $TAG"

  # Every job that needs no Apple-chip Mac must have passed.
  local others
  others=$(gh run view "$RUN" -R "$REPO" --json jobs \
    --jq '[.jobs[] | select(.name | test("aarch64-apple-darwin|^extension$|^release$") | not) | .conclusion] | join(" ")')
  [ -n "$others" ] || die "run $RUN has no other jobs"
  [ "$(echo "$others" | tr ' ' '\n' | sort -u)" = success ] || die "not every other job of run $RUN has passed: $others"
  if [ "$(gh run view "$RUN" -R "$REPO" --json status --jq .status)" != completed ]; then
    gh run cancel "$RUN" -R "$REPO"
    sleep 10
  fi

  local dist=$WORK/dist
  rm -rf "$dist" "$WORK/downloaded" && mkdir -p "$dist"
  gh run download "$RUN" -R "$REPO" -D "$WORK/downloaded"
  find "$WORK/downloaded" -type f -exec cp {} "$dist/" \;
  [ ! -e "$dist/silverplate-$TAG-$TARGET.tar.gz" ] && [ ! -e "$dist/silverplate.mcpb" ] \
    || die "run $RUN built the Apple-chip files itself; let the workflow make the release"
  cp "$local_archive" "$WORK/out/silverplate.mcpb" "$dist/"
  local n
  n=$(find "$dist" -type f | wc -l | tr -d ' ')
  [ "$n" = 6 ] || die "expected 6 release files, found $n"

  # The archive built here holds the same files as the Intel Mac archive built by GitHub.
  names() { tar -tzf "$1" | sed 's#^[^/]*/##' | sort; }
  diff <(names "$dist/silverplate-$TAG-x86_64-apple-darwin.tar.gz") <(names "$local_archive") >/dev/null \
    || die "the archive built here does not hold the same files as the Intel Mac archive"

  (cd "$dist" && shasum -a 256 -- silverplate* > SHA256SUMS && cat SHA256SUMS)
  (cd "$dist" && gh release create "$TAG" -R "$REPO" --draft --verify-tag --title "silverplate $TAG" --notes-file "$NOTES" ./*)
  echo "draft release made for $TAG (version $v); read it, then publish it"
}

[ $# -ge 3 ] || usage
cmd=$1 TAG=$2
mkdir -p "$3"
WORK=$(cd "$3" && pwd -P)
case "$cmd" in
  build) [ $# = 3 ] || usage; build ;;
  draft) [ $# = 5 ] || usage; RUN=$4; NOTES=$(cd "$(dirname "$5")" && pwd)/$(basename "$5"); draft ;;
  *) usage ;;
esac
