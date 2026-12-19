#!/usr/bin/env python3
"""Assemble the free packs of the hosted checker into a config folder.

Usage: python3 -I scripts/hosted-config.py --packs-repo DIR --out DIR

Copies the free packs from a committed packs repo to OUT/packs/, copies
voice/ if present to OUT/voice/, and writes OUT/config.toml. The packs'
working notes stay behind: `#` lines in pack.toml and the CSV lists are
dropped, and each row's source becomes a plain credit (its category and the
outside sources it names); credits are kept in full in CONTENT-LICENSE.md. Exit 0 on success; 1 when the repo has uncommitted changes, a
pack is missing, a symlink is found or an internal note is left in what would go
out; 2 on a usage error or an existing OUT.
"""
import argparse
import csv
import io
import re
import subprocess
import sys
from pathlib import Path

# The free packs, in the order the default config loads them. Only lists that carry no one's own
# voice go out; core, core-en, formal-register and public stay private (decided 2026-12-16).
DEFAULT = ["ai-habits", "ai-habits-en", "plain-en", "markup"]
NAMED = []

# Outside sources a row's source may name, as each is credited when it goes out.
CREDITS = [
    ('Wikipedia "Signs of AI writing"', 'Wikipedia "Signs of AI writing" (CC BY-SA)'),
    ("blader/humanizer", "blader/humanizer (MIT)"),
    ("ZeroCho TV", "ZeroCho TV"),
    ("epoko77-ai/im-not-ai", "epoko77-ai/im-not-ai (MIT)"),
    ("Plain Language Guidelines", "the US Federal Plain Language Guidelines (US government work)"),
]
# Working notes that must not go out: batch names, dates, review roles, design and scan references.
LEFTOVER = [r"\b[Bb]atch [a-e]\b", r"\b20\d\d-\d\d-\d\d\b", r"(?i)maintainer", r"(?i)clean room", r"design §",
            r"scans/", r"SP-REG", r"\bpiece \d", r"\bKay\b"]


def plain_source(source):
    """A row's source as a plain credit: its category, then the outside sources it names."""
    m = re.search(r"\(([^;()]*)", source)
    category = m.group(1).strip() if m else ""
    found = sorted((source.find(key), credit) for key, credit in CREDITS if key in source)
    credits = [credit for _, credit in found]
    if not category and not credits:
        return source
    if len(credits) > 1:
        credits = [", ".join(credits[:-1]) + " and " + credits[-1]]
    return "; ".join(part for part in (category, credits and "ideas from " + credits[0]) if part)


def without_notes(path, text):
    """The file as it goes out: `#` lines dropped from pack.toml and CSV lists, sources made plain."""
    if not (path.endswith(".csv") or path.endswith("pack.toml")):
        return text
    kept = "".join(line for line in text.splitlines(keepends=True) if not line.startswith("#"))
    if not path.endswith(".csv"):
        return kept
    rows = list(csv.reader(io.StringIO(kept)))
    if rows and "source" in rows[0]:
        i = rows[0].index("source")
        for row in rows[1:]:
            if i < len(row):
                row[i] = plain_source(row[i])
    out = io.StringIO()
    csv.writer(out, lineterminator="\n").writerows(rows)
    return out.getvalue()


def git(repo, *args):
    return subprocess.run(["git", "-C", str(repo), *args], capture_output=True, text=True)


def main():
    ap = argparse.ArgumentParser(description=__doc__.split("\n")[0])
    ap.add_argument("--packs-repo", required=True)
    ap.add_argument("--out", required=True)
    a = ap.parse_args()
    repo, out = Path(a.packs_repo), Path(a.out)
    if out.exists():
        print(f"{out} exists; give a new folder", file=sys.stderr)
        return 2
    if not repo.is_dir():
        print(f"{repo} is not a folder", file=sys.stderr)
        return 2

    problems = []
    status = git(repo, "status", "--porcelain")
    head = git(repo, "rev-parse", "--short", "HEAD")
    if status.returncode != 0 or head.returncode != 0:
        print(f"{repo} is not a git repository with a commit", file=sys.stderr)
        return 2
    if status.stdout.strip():
        problems.append(f"{repo} has uncommitted changes; only committed rows go out")

    # Only what is committed at HEAD goes out: read the file list and the contents
    # from git, never from the working tree (which may hold ignored files).
    files = {}
    for pid in DEFAULT + NAMED:
        tree = subprocess.run(["git", "-C", str(repo), "ls-tree", "-r", "-z", "HEAD", "--", f"packs/{pid}"],
                              capture_output=True)
        entries = [e for e in tree.stdout.split(b"\0") if e]
        if tree.returncode != 0 or not entries:
            problems.append(f"pack missing: {pid}")
            continue
        for e in entries:
            meta, _, path = e.partition(b"\t")
            mode, kind, sha = meta.decode().split()
            path = path.decode()
            if mode == "120000":
                problems.append(f"symlink: {path}")
            elif mode not in ("100644", "100755"):
                problems.append(f"not a regular file: {path}")
            else:
                files[path] = sha
    voice_tree = subprocess.run(["git", "-C", str(repo), "ls-tree", "-r", "-z", "HEAD", "--", "voice"],
                                capture_output=True)
    if voice_tree.returncode == 0:
        for e in (x for x in voice_tree.stdout.split(b"\0") if x):
            meta, _, path = e.partition(b"\t")
            mode, kind, sha = meta.decode().split()
            path = path.decode()
            if mode == "120000":
                problems.append(f"symlink: {path}")
            elif mode not in ("100644", "100755"):
                problems.append(f"not a regular file: {path}")
            else:
                files[path] = sha
    if problems:
        for line in problems:
            print(line, file=sys.stderr)
        return 1

    texts = {}
    for path, sha in files.items():
        blob = subprocess.run(["git", "-C", str(repo), "cat-file", "blob", sha], capture_output=True, check=True)
        text = without_notes(path, blob.stdout.decode("utf-8"))
        for pattern in LEFTOVER:
            if re.search(pattern, text):
                problems.append(f"internal note left in {path}: {pattern}")
        texts[path] = text
    if problems:
        for line in problems:
            print(line, file=sys.stderr)
        return 1
    for path, text in texts.items():
        dst = out / path
        dst.parent.mkdir(parents=True, exist_ok=True)
        dst.write_text(text, encoding="utf-8")
    quoted = lambda ids: "[" + ", ".join(f'"packs/{i}"' for i in ids) + "]"
    (out / "config.toml").write_text(
        "# The free packs of the hosted checker, built by scripts/hosted-config.py "
        f"from the packs repo at {head.stdout.strip()}.\n"
        f"default_packs = {quoted(DEFAULT)}\n"
        f"named_packs = {quoted(NAMED)}\n",
        encoding="utf-8",
    )
    return 0


if __name__ == "__main__":
    sys.exit(main())
