#!/usr/bin/env python3
"""Writes the third-party notices for the binaries of one target.

    python3 .github/scripts/third-party-licenses.py TARGET OUT

The crates are those `cargo tree` gives for `silverplate` on TARGET (normal dependencies, default
features, the workspace's own crates left out). For each, OUT holds its name, version, declared license and
the full text of every license file it ships. On a musl target, OUT ends with the notice of musl,
the C library linked into the program. Exit 1, writing nothing, when a crate ships none, or when
musl's version is not known for the Rust in use.
"""

import json
import os
import re
import subprocess
import sys

OWN = {"silverplate", "silverplate-core"}
LICENSE_FILE = re.compile(r"^(licen[cs]e|copying|unlicense|notice)", re.IGNORECASE)
# Rust 1.100 builds its musl targets with musl 1.2.5 and a few security patches
# (src/ci/docker/scripts/musl-toolchain.sh in Rust 1.100.1), and links it into every program. Its
# COPYRIGHT, from musl's v1.2.5 tag, is kept here.
MUSL = {"rust": "rustc 1.100.", "version": "1.2.5", "file": "musl-1.2.5-COPYRIGHT"}


def cargo(args, root):
    return subprocess.run(["cargo", *args], cwd=root, check=True, capture_output=True, text=True).stdout


def crates_of(target, root):
    """The (name, version) pairs in the binaries for target, sorted."""
    tree = cargo(["tree", "--locked", "-e", "normal", "--target", target, "-p", "silverplate", "--prefix", "none"], root)
    found = set()
    for line in tree.splitlines():
        words = line.split()
        if len(words) >= 2 and words[1].startswith("v") and words[0] not in OWN:
            found.add((words[0], words[1][1:]))
    return sorted(found)


def musl_section(root):
    """musl's notice, for the Rust in use; None when its musl version is not known here."""
    rust = subprocess.run(["rustc", "--version"], cwd=root, check=True, capture_output=True, text=True).stdout
    if not rust.startswith(MUSL["rust"]):
        return None
    with open(os.path.join(os.path.dirname(os.path.abspath(__file__)), MUSL["file"]), encoding="utf-8") as handle:
        text = handle.read().rstrip("\n")
    return (
        f"## musl {MUSL['version']}\n\nLicense: MIT; a few files under other permissive terms, as the COPYRIGHT says\n"
        f"\nCOPYRIGHT:\n\n```text\n{text}\n```\n"
    )


def main():
    if len(sys.argv) != 3:
        sys.exit("usage: third-party-licenses.py TARGET OUT")
    target, out = sys.argv[1], sys.argv[2]
    root = os.path.dirname(os.path.dirname(os.path.dirname(os.path.abspath(__file__))))
    packages = {
        (p["name"], p["version"]): p
        for p in json.loads(cargo(["metadata", "--format-version", "1", "--locked"], root))["packages"]
    }
    sections, missing = [], []
    for name, version in crates_of(target, root):
        package = packages[(name, version)]
        folder = os.path.dirname(package["manifest_path"])
        files = sorted(f for f in os.listdir(folder) if LICENSE_FILE.match(f) and os.path.isfile(os.path.join(folder, f)))
        if not files:
            missing.append(f"{name} {version}")
            continue
        parts = [f"## {name} {version}\n\nLicense: {package.get('license') or 'not declared'}\n"]
        for file in files:
            with open(os.path.join(folder, file), encoding="utf-8") as handle:
                text = handle.read().rstrip("\n")
            parts.append(f"\n{file}:\n\n```text\n{text}\n```\n")
        sections.append("".join(parts))
    if missing:
        for crate in missing:
            print(f"no licence file: {crate}", file=sys.stderr)
        sys.exit(1)
    crates = len(sections)
    libc = ""
    if target.endswith("-musl"):
        musl = musl_section(root)
        if musl is None:
            sys.exit("musl's version is known here for Rust 1.100 only: check it, and its COPYRIGHT, for this Rust")
        sections.append(musl)
        libc = f" The program links in musl {MUSL['version']}, the C library of this target; its notice is the last."
    head = (
        "# Third-party licenses\n\n"
        f"The notices of the crates compiled into `silverplate` for `{target}`, with the full text of each "
        "license file the crate ships."
        f"{libc}\n"
    )
    with open(out, "w", encoding="utf-8", newline="\n") as handle:
        handle.write(head + "".join("\n" + s for s in sections))
    print(f"{os.path.basename(out)}: {crates} crates" + (f" and musl {MUSL['version']}" if libc else ""))


if __name__ == "__main__":
    main()
