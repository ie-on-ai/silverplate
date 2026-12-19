#!/usr/bin/env python3
"""Check a built Claude Desktop extension before it is given to anyone.

Usage: python3 -I scripts/verify-mcpb.py FILE [--sha256 HEX]

Unpacks FILE into a scratch folder and runs eight checks, in order. Prints
`ok: <check>` for each one that passes and exits 0; at the first that fails it
prints `FAIL: <check>: <why>` and exits 1. Exit 2 on a usage error. The last
check prints `skip: checksum: ...` when it has nothing to compare the file with.

  manifest         the packer's own validation of manifest.json
  fresh home       the program starts as the manifest says, in an empty home,
                   and lists its tools
  tool marks       every tool has a title and says whether it reads or changes
  same findings    the server finds what the command finds in the sample drafts
  own pack         a pack of the writer's own is made, used, listed and removed
  lists unchanged  nothing was written into the word lists
  no network       all of the above again where any use of the network stops
                   the program at once
  checksum         FILE matches --sha256 HEX, or FILE.sha256 beside it
"""
import argparse
import hashlib
import json
import select
import shutil
import subprocess
import sys
import tempfile
import zipfile
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
MCPB = "@anthropic-ai/mcpb@2.1.2"
# Sample drafts that the free lists find something in, one for each language.
DRAFTS = [ROOT / "examples" / "free-lists-en.md", ROOT / "examples" / "free-lists-ko.md"]
# The draft whose first finding the own pack silences.
OWN_PACK_DRAFT = DRAFTS[1]
OWN_PACK = {"id": "verify-pack", "name": "검증"}
# Any use of the network ends the program at once, so an attempt whose failure the
# program would swallow still fails the check.
NO_NETWORK = "(version 1)(allow default)(deny network* (with send-signal SIGKILL))"
PATH = "/usr/bin:/bin"
TIMEOUT = 30


class CheckFailed(Exception):
    def __init__(self, check, why):
        super().__init__(f"{check}: {why}")
        self.check, self.why = check, why


def unpack(file, out):
    """Unpacks the extension, a zip, into `out`. An entry that would land outside
    `out`, or that is a link, is refused: the file may have been downloaded."""
    with zipfile.ZipFile(file) as z:
        for info in z.infolist():
            name = Path(info.filename)
            mode = info.external_attr >> 16
            if name.is_absolute() or ".." in name.parts or (mode & 0o170000) == 0o120000:
                raise CheckFailed("unpack", f"unsafe entry: {info.filename}")
        for info in z.infolist():
            path = Path(z.extract(info, out))
            mode = (info.external_attr >> 16) & 0o777
            if mode and path.is_file():
                path.chmod(mode)


def sha256(path):
    digest = hashlib.sha256()
    with open(path, "rb") as f:
        for block in iter(lambda: f.read(1 << 20), b""):
            digest.update(block)
    return digest.hexdigest()


def check_checksum(file, given):
    """Compares `file` with the digest `given`, else with the `.sha256` file beside
    it. Returns "ok", or "skip" when there is neither: nothing was compared."""
    recorded = Path(f"{file}.sha256")
    if given:
        expected, source = given.strip().lower(), "--sha256"
    elif recorded.is_file():
        expected, source = recorded.read_text(encoding="utf-8").split()[0].lower(), recorded.name
    else:
        return "skip"
    actual = sha256(file)
    if expected != actual:
        raise CheckFailed("checksum", f"{source} says {expected}, the file is {actual}")
    return "ok"


def tree_hashes(folder):
    return {str(p.relative_to(folder)): sha256(p) for p in sorted(folder.rglob("*")) if p.is_file()}


class Server:
    """The program, started as the manifest's `mcp_config` says, with an
    environment of HOME and PATH only."""

    def __init__(self, unpacked, home, closed_network):
        config = json.loads((unpacked / "manifest.json").read_text(encoding="utf-8"))["server"]["mcp_config"]
        fill = lambda s: s.replace("${__dirname}", str(unpacked))
        command = [fill(config["command"]), *map(fill, config.get("args", []))]
        if closed_network:
            command = ["/usr/bin/sandbox-exec", "-p", NO_NETWORK, *command]
        self.stderr = tempfile.TemporaryFile()
        self.proc = subprocess.Popen(command, stdin=subprocess.PIPE, stdout=subprocess.PIPE,
                                     stderr=self.stderr, env={"HOME": str(home), "PATH": PATH})
        self.next_id = 0

    def said(self):
        self.stderr.seek(0)
        return self.stderr.read().decode("utf-8", "replace").strip()

    def send(self, message):
        self.proc.stdin.write((json.dumps(message) + "\n").encode())
        self.proc.stdin.flush()

    def request(self, check, method, params):
        self.next_id += 1
        try:
            self.send({"jsonrpc": "2.0", "id": self.next_id, "method": method, "params": params})
            ready, _, _ = select.select([self.proc.stdout], [], [], TIMEOUT)
            line = self.proc.stdout.readline() if ready else b""
        except OSError as e:
            raise CheckFailed(check, f"the program stopped ({e}): {self.said()}")
        if not line:
            raise CheckFailed(check, f"no answer to {method}: {self.said() or 'nothing on stderr'}")
        reply = json.loads(line)
        if reply.get("id") != self.next_id or "result" not in reply:
            raise CheckFailed(check, f"{method} answered {line.decode().strip()[:300]}")
        return reply["result"]

    def tool(self, check, name, arguments):
        result = self.request(check, "tools/call", {"name": name, "arguments": arguments})
        if result.get("isError"):
            raise CheckFailed(check, f"{name}: {result['content'][0]['text']}")
        return result

    def close(self):
        try:
            self.proc.stdin.close()
            self.proc.wait(timeout=TIMEOUT)
        except (OSError, subprocess.TimeoutExpired):
            self.proc.kill()
        self.stderr.close()


def key(findings):
    """A check's findings as (line, kind, term), in order."""
    return [[f["where"], f["kind"], f["term"]] for f in findings]


def command_findings(unpacked, draft, scratch):
    """What `silverplate check --json` finds in `draft`, with the unpacked program
    and a copy of the unpacked lists as its config folder."""
    config = scratch / "command-config"
    if not config.exists():
        shutil.copytree(unpacked / "lists", config / "silverplate")
    env = {"HOME": str(scratch / "command-home"), "PATH": PATH, "XDG_CONFIG_HOME": str(config)}
    done = subprocess.run([str(unpacked / "server" / "silverplate"), "check", "--json", "--no-record",
                           str(draft)], capture_output=True, text=True, env=env, timeout=TIMEOUT)
    # The command exits 1 when it finds something; anything else went wrong.
    if done.returncode not in (0, 1):
        raise CheckFailed("same findings", f"check --json: {done.stderr.strip()}")
    return key(json.loads(done.stdout))


def session(unpacked, scratch, closed_network, passed):
    """Checks 2 to 5 in one run of the program, in a new empty home. Returns what
    the program answered, to compare a second run with. `passed` is told each
    check that passes."""
    home = Path(tempfile.mkdtemp(dir=scratch, prefix="home-"))
    server = Server(unpacked, home, closed_network)
    answers = {}
    try:
        check = "fresh home"
        init = server.request(check, "initialize", {
            "protocolVersion": "2025-11-25", "capabilities": {},
            "clientInfo": {"name": "verify-mcpb", "version": "0"}})
        server.send({"jsonrpc": "2.0", "method": "notifications/initialized", "params": {}})
        tools = server.request(check, "tools/list", {})["tools"]
        names = [t["name"] for t in tools]
        for required in ("list_packs", "scan_voice"):
            if required not in names:
                raise CheckFailed(check, f"no {required} among the tools: {', '.join(names)}")
        answers["server"] = init.get("serverInfo")
        answers["tools"] = names
        passed(check)

        check = "tool marks"
        for t in tools:
            marks = t.get("annotations") or {}
            missing = [k for k in ("readOnlyHint", "destructiveHint") if not isinstance(marks.get(k), bool)]
            if not t.get("title"):
                missing.insert(0, "title")
            if missing:
                raise CheckFailed(check, f"{t['name']} has no {', '.join(missing)}")
        passed(check)

        check = "same findings"
        answers["findings"] = {}
        for draft in DRAFTS:
            if not draft.is_file():
                raise CheckFailed(check, f"{draft.name} is not in {draft.parent}")
            found = key(server.tool(check, "check_file", {"path": str(draft)})["structuredContent"]["findings"])
            if not found:
                raise CheckFailed(check, f"no finding to test with in {draft.name}")
            expected = command_findings(unpacked, draft, scratch)
            if found != expected:
                raise CheckFailed(check, f"{draft.name}: the server found {found}, the command {expected}")
            answers["findings"][draft.name] = found
        passed(check)

        check = "own pack"
        term = answers["findings"][OWN_PACK_DRAFT.name][0][2]
        before = sum(1 for f in answers["findings"][OWN_PACK_DRAFT.name] if f[2] == term)
        added = server.tool(check, "add_personal_row", {
            "term": term, "kind": "keep", "pack": OWN_PACK["id"], "pack_name": OWN_PACK["name"],
            "write": True})["structuredContent"]
        if added.get("pack") != {**OWN_PACK, "new": True} or added.get("written") is not True:
            raise CheckFailed(check, f"add_personal_row answered {added}")
        with_pack = key(server.tool(check, "check_file", {
            "path": str(OWN_PACK_DRAFT), "packs": OWN_PACK["id"]})["structuredContent"]["findings"])
        left = sum(1 for f in with_pack if f[2] == term)
        if left or len(with_pack) != len(answers["findings"][OWN_PACK_DRAFT.name]) - before:
            raise CheckFailed(check, f"with the pack, {left} of {before} findings of the term are left "
                                     f"and {len(with_pack)} findings in all")
        listed = server.tool(check, "list_packs", {})["structuredContent"]["packs"]
        own = [p for p in listed if p.get("own")]
        if own != [{**OWN_PACK, "own": True, "rows": 1}]:
            raise CheckFailed(check, f"list_packs shows {own}")
        removed = server.tool(check, "remove_personal_row", {
            "term": term, "pack": OWN_PACK["id"]})["structuredContent"]
        if removed.get("pack_removed") is not True:
            raise CheckFailed(check, f"remove_personal_row answered {removed}")
        after = [p for p in server.tool(check, "list_packs", {})["structuredContent"]["packs"] if p.get("own")]
        if after or (home / ".config" / "silverplate" / "personal" / "packs" / OWN_PACK["id"]).exists():
            raise CheckFailed(check, "the pack is still there after its last row was removed")
        answers["own pack"] = {"term": term, "silenced": before, "packs": [p["id"] for p in listed]}
        passed(check)
        return answers
    finally:
        server.close()


def verify(file, scratch, say, given_sha256=None):
    unpacked = scratch / "unpacked"
    unpack(file, unpacked)
    if not (unpacked / "manifest.json").is_file():
        raise CheckFailed("manifest", "the file holds no manifest.json")

    done = subprocess.run(["npx", "-y", MCPB, "validate", str(unpacked / "manifest.json")],
                          capture_output=True, text=True, timeout=300)
    if done.returncode != 0:
        raise CheckFailed("manifest", (done.stdout + done.stderr).strip())
    say("manifest")

    lists_before = tree_hashes(unpacked / "lists")
    answers = session(unpacked, scratch, False, say)

    if tree_hashes(unpacked / "lists") != lists_before:
        raise CheckFailed("lists unchanged", "a file under lists/ changed, came or went")
    say("lists unchanged")

    try:
        again = session(unpacked, scratch, True, lambda check: None)
    except CheckFailed as e:
        raise CheckFailed("no network", f"{e.check}: {e.why}")
    if again != answers:
        raise CheckFailed("no network", "the answers differ from the run with the network open")
    if tree_hashes(unpacked / "lists") != lists_before:
        raise CheckFailed("no network", "a file under lists/ changed, came or went")
    say("no network")

    if check_checksum(file, given_sha256) == "ok":
        say("checksum")
    else:
        print(f"skip: checksum: no {file.name}.sha256 beside the file and no --sha256 given; "
              "nothing was compared", flush=True)


def main():
    ap = argparse.ArgumentParser(description=__doc__.split("\n")[0])
    ap.add_argument("file", metavar="FILE")
    ap.add_argument("--sha256", metavar="HEX", help="the published SHA-256 of FILE")
    a = ap.parse_args()
    file = Path(a.file).resolve()
    if not file.is_file():
        print(f"{a.file} is not a file", file=sys.stderr)
        return 2
    with tempfile.TemporaryDirectory(prefix="verify-mcpb-") as scratch:
        try:
            verify(file, Path(scratch), lambda check: print(f"ok: {check}", flush=True), a.sha256)
        except CheckFailed as e:
            print(f"FAIL: {e.check}: {e.why}")
            return 1
        except (zipfile.BadZipFile, subprocess.TimeoutExpired, json.JSONDecodeError, KeyError) as e:
            print(f"FAIL: {type(e).__name__}: {e}")
            return 1
    return 0


if __name__ == "__main__":
    sys.exit(main())
