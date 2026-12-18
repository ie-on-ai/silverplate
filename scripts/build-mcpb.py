#!/usr/bin/env python3
"""Build the Claude Desktop extension for Macs with Apple chips.

Usage: python3 -I scripts/build-mcpb.py [--packs-repo DIR | --lists DIR] [--homepage URL]
                                        [--desktop-floor VERSION]

Builds the program, puts the free word lists beside it, asks the program for its
tools, writes the manifest and packs target/mcpb/silverplate.mcpb, with its
SHA-256 in silverplate.mcpb.sha256 beside it.

--packs-repo DIR assembles the free lists from a committed packs repo, with
scripts/hosted-config.py. --lists DIR uses a lists folder that is already
assembled. With neither, lists/ at the repo root is used when it exists.

--desktop-floor VERSION writes the oldest Claude Desktop that may install the
file into the manifest. Without it the manifest names no floor: the build never
takes the version of the Claude Desktop that happens to be on this computer.

Exit 0 on success; 2 on a usage error; 1 when a step fails. A failure of
hosted-config.py exits with its code (1 for a packs repo with uncommitted changes).
"""
import argparse
import hashlib
import json
import os
import shutil
import subprocess
import sys
import tempfile
import tomllib
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
TARGET = "aarch64-apple-darwin"
MCPB = "@anthropic-ai/mcpb@2.1.2"
# The author's name forms the extension's id in Claude Desktop
# (local.mcpb.<author>.<name>). Never change it after the first release: users
# would get a second extension beside the first.
AUTHOR = "IE on AI"
REPOSITORY = "https://github.com/ie-on-ai/silverplate"
DESCRIPTION = ("Checks Korean and English drafts on your computer for words their reader would "
               "stumble on, with packs of your own for each audience.")


class Failed(Exception):
    """A step failed: `code` is the exit code, the message goes to stderr."""

    def __init__(self, message, code=1):
        super().__init__(message)
        self.code = code


def cargo_version(cargo_toml):
    """The package version in `cargo_toml`."""
    with open(cargo_toml, "rb") as f:
        return tomllib.load(f)["package"]["version"]


def manifest(version, tools, desktop_floor, homepage):
    """The extension's manifest.json. It has no field for the chip: the page and
    the README say the file is for Macs with Apple chips."""
    compatibility = {"platforms": ["darwin"]}
    if desktop_floor:
        compatibility["claude_desktop"] = f">={desktop_floor}"
    return {
        "manifest_version": "0.3",
        "name": "silverplate",
        "display_name": "silverplate",
        "version": version,
        "description": DESCRIPTION,
        "author": {"name": AUTHOR},
        "homepage": homepage,
        "repository": {"type": "git", "url": REPOSITORY},
        "license": "MIT",
        "server": {
            "type": "binary",
            "entry_point": "server/silverplate",
            "mcp_config": {
                "command": "${__dirname}/server/silverplate",
                "args": ["mcp", "--lists-dir", "${__dirname}/lists"],
            },
        },
        "tools": [{"name": t["name"], "description": t["description"]} for t in tools],
        "compatibility": compatibility,
    }


def run(cmd, what, **kwargs):
    """Runs `cmd`; a failure names the step, with what the command wrote."""
    done = subprocess.run(cmd, capture_output=True, text=True, **kwargs)
    if done.returncode != 0:
        raise Failed(f"{what} failed ({done.returncode}):\n{done.stdout}{done.stderr}".rstrip())
    return done.stdout


def builder_folders(home, root, env):
    """(folder, name it is mapped to) for each folder of this computer whose path the compiler
    may write into the program: the home folder, cargo's and rustup's own folders when they are
    set (they may lie outside the home folder), and the repo. The repo is last: of the prefixes
    that match a path, the compiler uses the last one."""
    folders = [(Path(home), "/home")]
    for name, mapped in (("CARGO_HOME", "/cargo"), ("RUSTUP_HOME", "/rustup")):
        if env.get(name):
            folders.append((Path(env[name]), mapped))
    return [*folders, (Path(root), "/silverplate")]


def rustflags(home, root, given, env=None):
    """RUSTFLAGS that keep the builder's folders out of the program: the compiler
    writes source paths into it, and the program is published."""
    remap = [f"--remap-path-prefix={folder}={mapped}" for folder, mapped in builder_folders(home, root, env or {})]
    return " ".join([given, *remap]).strip()


def check_no_private_path(program, folders):
    """Fails when `program` holds the path of one of `folders`. The message gives
    the count only: it may be printed where others read it."""
    data = Path(program).read_bytes()
    count = sum(data.count(str(folder).encode()) for folder in folders)
    if count:
        raise Failed(f"the program holds a folder of this computer {count} time(s); "
                     "it was not packed")


def build_program(stage):
    """Builds the program for Apple chips, without the hosted checker, into `stage`."""
    env = dict(os.environ)
    env["RUSTFLAGS"] = rustflags(Path.home(), ROOT, env.get("RUSTFLAGS", ""), env)
    run(["cargo", "build", "--release", "--no-default-features", "--target", TARGET],
        "cargo build", cwd=ROOT, env=env)
    program = stage / "server" / "silverplate"
    program.parent.mkdir(parents=True)
    shutil.copy2(ROOT / "target" / TARGET / "release" / "silverplate", program)
    program.chmod(0o755)
    check_no_private_path(program, [folder for folder, _ in builder_folders(Path.home(), ROOT, env)])
    archs = run(["lipo", "-archs", str(program)], "lipo").strip()
    if archs != "arm64":
        raise Failed(f"{program}: built for `{archs}`, not arm64")
    return program, archs


def lists_from_packs_repo(repo, out):
    """The free lists of a committed packs repo; returns where they came from."""
    done = subprocess.run([sys.executable, "-I", str(ROOT / "scripts" / "hosted-config.py"),
                           "--packs-repo", str(repo), "--out", str(out)],
                          capture_output=True, text=True)
    if done.returncode != 0:
        raise Failed(f"hosted-config.py failed:\n{done.stderr}".rstrip(), done.returncode)
    head = run(["git", "-C", str(repo), "rev-parse", "--short", "HEAD"], "git rev-parse").strip()
    return f"packs commit {head}"


def lists_from_folder(folder, out):
    """A lists folder that is already assembled, copied as it is; a link is refused."""
    links = sorted(str(p.relative_to(folder)) for p in folder.rglob("*") if p.is_symlink())
    if links:
        raise Failed(f"{folder}: links are not copied: {', '.join(links)}")
    shutil.copytree(folder, out, ignore=shutil.ignore_patterns(".DS_Store", ".git"))
    return f"lists folder {folder}"


def server_tools(program, lists):
    """The name and description of each tool the program lists, in its order."""
    lines = [
        {"jsonrpc": "2.0", "id": 1, "method": "initialize",
         "params": {"protocolVersion": "2025-11-25", "capabilities": {},
                    "clientInfo": {"name": "build-mcpb", "version": "0"}}},
        {"jsonrpc": "2.0", "method": "notifications/initialized", "params": {}},
        {"jsonrpc": "2.0", "id": 2, "method": "tools/list", "params": {}},
    ]
    # A home of its own, so the build reads and writes nothing of the user's.
    with tempfile.TemporaryDirectory() as home:
        env = {"HOME": home, "XDG_CONFIG_HOME": f"{home}/.config",
               "XDG_STATE_HOME": f"{home}/state", "PATH": "/usr/bin:/bin"}
        out = run([str(program), "mcp", "--lists-dir", str(lists)], "the program",
                  input="".join(json.dumps(line) + "\n" for line in lines), env=env, timeout=30)
    for line in out.splitlines():
        reply = json.loads(line)
        if reply.get("id") == 2 and "result" in reply:
            tools = reply["result"]["tools"]
            if tools:
                return [{"name": t["name"], "description": t["description"]} for t in tools]
    raise Failed(f"the program listed no tools:\n{out}".rstrip())


NOTICES = ["LICENSE", "CONTENT-LICENSE.md"]


def copy_notices(root, stage):
    """Copies the licence files into the extension, beside the program and the lists."""
    for name in NOTICES:
        src = Path(root) / name
        if not src.is_file():
            raise Failed(f"{src} is missing; the extension carries the licence files")
        shutil.copyfile(src, Path(stage) / name)


def third_party_notices(root, stage):
    """Writes THIRD-PARTY-LICENSES.md, the notices of the libraries built into the program, into the
    extension (with .github/scripts/third-party-licenses.py, as the release archives do)."""
    script = Path(root) / ".github" / "scripts" / "third-party-licenses.py"
    run([sys.executable, str(script), TARGET, str(Path(stage) / "THIRD-PARTY-LICENSES.md")],
        "third-party notices", cwd=root)


def sha256(path):
    digest = hashlib.sha256()
    with open(path, "rb") as f:
        for block in iter(lambda: f.read(1 << 20), b""):
            digest.update(block)
    return digest.hexdigest()


def build(source, folder, homepage, floor):
    """Builds the extension; returns the lines to print."""
    out_dir = ROOT / "target" / "mcpb"
    stage = out_dir / "stage"
    if stage.exists():
        shutil.rmtree(stage)
    stage.mkdir(parents=True)
    program, archs = build_program(stage)
    if source == "packs-repo":
        came_from = lists_from_packs_repo(folder, stage / "lists")
    else:
        came_from = lists_from_folder(folder, stage / "lists")
    copy_notices(ROOT, stage)
    third_party_notices(ROOT, stage)
    tools = server_tools(program, stage / "lists")
    version = cargo_version(ROOT / "Cargo.toml")
    (stage / "manifest.json").write_text(
        json.dumps(manifest(version, tools, floor, homepage), ensure_ascii=False, indent=2) + "\n",
        encoding="utf-8")
    out = out_dir / "silverplate.mcpb"
    out.unlink(missing_ok=True)
    run(["npx", "-y", MCPB, "validate", str(stage / "manifest.json")], "mcpb validate")
    run(["npx", "-y", MCPB, "pack", str(stage), str(out)], "mcpb pack")
    if not out.is_file():
        raise Failed(f"mcpb pack wrote no file at {out}")
    digest = sha256(out)
    Path(f"{out}.sha256").write_text(f"{digest}  {out.name}\n", encoding="utf-8")
    return [
        f"file: {out}",
        f"size: {out.stat().st_size} bytes",
        f"sha256: {digest}",
        f"version: {version}",
        f"lists: {came_from}",
        f"tools: {len(tools)}",
        f"claude_desktop: {'>=' + floor if floor else 'no floor'}",
        f"archs: {archs}",
    ]


def parse_args(argv=None):
    ap = argparse.ArgumentParser(description=__doc__.split("\n")[0])
    ap.add_argument("--packs-repo", help="a committed packs repo to assemble the free lists from")
    ap.add_argument("--lists", help="a lists folder that is already assembled")
    ap.add_argument("--homepage", default=REPOSITORY)
    ap.add_argument("--desktop-floor", metavar="VERSION",
                    help="the oldest Claude Desktop that may install the file")
    return ap.parse_args(argv)


def main():
    a = parse_args()
    if a.packs_repo and a.lists:
        print("give --packs-repo or --lists, not both", file=sys.stderr)
        return 2
    if a.packs_repo:
        source, folder = "packs-repo", Path(a.packs_repo)
    elif a.lists:
        source, folder = "lists", Path(a.lists)
    elif (ROOT / "lists").is_dir():
        source, folder = "lists", ROOT / "lists"
    else:
        print("no word lists: give --packs-repo DIR (a packs repo) or --lists DIR "
              "(a lists folder that is already assembled)", file=sys.stderr)
        return 2
    if not folder.is_dir():
        print(f"{folder} is not a folder", file=sys.stderr)
        return 2
    if source == "lists" and not (folder / "config.toml").is_file():
        print(f"{folder} is not a lists folder: it has no config.toml", file=sys.stderr)
        return 2
    try:
        lines = build(source, folder.resolve(), a.homepage, a.desktop_floor)
    except Failed as e:
        print(e, file=sys.stderr)
        return e.code
    except subprocess.TimeoutExpired as e:
        print(f"timed out: {e}", file=sys.stderr)
        return 1
    print("\n".join(lines))
    return 0


if __name__ == "__main__":
    sys.exit(main())
