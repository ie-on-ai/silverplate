#!/usr/bin/env python3
"""Packs the program of one target into the release archive.

    python3 .github/scripts/package.py TARGET VERSION BIN_DIR OUT_DIR

Writes OUT_DIR/silverplate-vVERSION-TARGET.tar.gz, or .zip when TARGET is a Windows one, and prints
its path. Under one top folder of the same name it holds, and nothing else: `silverplate` from
BIN_DIR (`.exe` on Windows), README.md, README.ko.md, LICENSE, CONTENT-LICENSE.md, docs/reference.md and the free
word lists in lists/ as committed at HEAD, and THIRD-PARTY-LICENSES.md for TARGET. Every entry is
dated at HEAD's commit time, so one commit gives one archive.
"""

import gzip
import io
import os
import subprocess
import sys
import tarfile
import tempfile
import time
import zipfile

COMMITTED = ["README.md", "README.ko.md", "LICENSE", "CONTENT-LICENSE.md", "docs/reference.md", "lists"]


def git(args, root):
    return subprocess.run(["git", *args], cwd=root, check=True, capture_output=True).stdout


def committed_files(root):
    """(path, bytes, mode) for each committed file of COMMITTED, from `git archive HEAD`."""
    with tarfile.open(fileobj=io.BytesIO(git(["archive", "--format=tar", "HEAD", *COMMITTED], root))) as archive:
        return [(m.name, archive.extractfile(m).read(), m.mode) for m in archive.getmembers() if m.isfile()]


def main():
    if len(sys.argv) != 5:
        sys.exit("usage: package.py TARGET VERSION BIN_DIR OUT_DIR")
    target, version, bin_dir, out_dir = sys.argv[1:]
    root = os.path.dirname(os.path.dirname(os.path.dirname(os.path.abspath(__file__))))
    windows = "windows" in target
    top = f"silverplate-v{version}-{target}"
    when = int(git(["log", "-1", "--format=%ct"], root))

    files = committed_files(root)
    for program in ("silverplate",):
        name = program + (".exe" if windows else "")
        with open(os.path.join(bin_dir, name), "rb") as handle:
            files.append((name, handle.read(), 0o755))
    with tempfile.TemporaryDirectory() as scratch:
        notices = os.path.join(scratch, "THIRD-PARTY-LICENSES.md")
        script = os.path.join(os.path.dirname(os.path.abspath(__file__)), "third-party-licenses.py")
        subprocess.run([sys.executable, script, target, notices], cwd=root, check=True, stdout=subprocess.DEVNULL)
        with open(notices, "rb") as handle:
            files.append(("THIRD-PARTY-LICENSES.md", handle.read(), 0o644))
    files.sort()

    os.makedirs(out_dir, exist_ok=True)
    path = os.path.join(out_dir, top + (".zip" if windows else ".tar.gz"))
    if windows:
        stamp = time.gmtime(when)[:6]
        with zipfile.ZipFile(path, "w", zipfile.ZIP_DEFLATED) as archive:
            for name, data, mode in files:
                info = zipfile.ZipInfo(f"{top}/{name}", date_time=stamp)
                info.external_attr = (0o100000 | mode) << 16
                info.compress_type = zipfile.ZIP_DEFLATED
                archive.writestr(info, data)
    else:
        with open(path, "wb") as raw, gzip.GzipFile(filename="", mode="wb", fileobj=raw, mtime=when) as zipped:
            with tarfile.open(fileobj=zipped, mode="w", format=tarfile.PAX_FORMAT) as archive:
                for name, data, mode in files:
                    info = tarfile.TarInfo(f"{top}/{name}")
                    info.size, info.mode, info.mtime = len(data), mode, when
                    archive.addfile(info, io.BytesIO(data))
    print(path)


if __name__ == "__main__":
    main()
