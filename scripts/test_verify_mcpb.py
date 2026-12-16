"""Tests for verify-mcpb.py: run with `python3 -I scripts/test_verify_mcpb.py`."""
import hashlib
import importlib.util
import stat
import subprocess
import tempfile
import unittest
import zipfile
from pathlib import Path

SCRIPT = Path(__file__).resolve().parent / "verify-mcpb.py"


def load():
    spec = importlib.util.spec_from_file_location("verify_mcpb", SCRIPT)
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    return module


class Scratch(unittest.TestCase):
    def setUp(self):
        self.verify = load()
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.root = Path(tmp.name)

    def archive(self, entries):
        """A zip of (name, mode, bytes) entries; the mode is the full Unix mode."""
        path = self.root / "file.mcpb"
        with zipfile.ZipFile(path, "w") as z:
            for name, mode, data in entries:
                info = zipfile.ZipInfo(name)
                info.external_attr = mode << 16
                z.writestr(info, data)
        return path


class Unpack(Scratch):
    """The file may have been downloaded: nothing in it may land outside the folder."""

    def refused(self, name, mode=stat.S_IFREG | 0o644):
        out = self.root / "out"
        with self.assertRaises(self.verify.CheckFailed) as raised:
            self.verify.unpack(self.archive([("manifest.json", stat.S_IFREG | 0o644, b"{}"),
                                             (name, mode, b"x")]), out)
        self.assertIn("unsafe entry", str(raised.exception))
        # Nothing was written, not even the entries before the bad one.
        self.assertFalse(out.exists() and any(out.iterdir()))

    def test_an_entry_above_the_folder_is_refused(self):
        self.refused("../outside.txt")
        self.refused("lists/../../outside.txt")

    def test_an_entry_with_a_full_path_is_refused(self):
        self.refused("/tmp/outside.txt")

    def test_a_link_is_refused(self):
        self.refused("lists/link", stat.S_IFLNK | 0o777)

    def test_files_unpack_with_their_permissions_and_no_more(self):
        out = self.root / "out"
        self.verify.unpack(self.archive([
            ("server/silverplate", stat.S_IFREG | 0o755, b"program"),
            ("lists/config.toml", stat.S_IFREG | 0o644, b"x"),
            ("server/odd", stat.S_IFREG | stat.S_ISUID | 0o755, b"y"),
        ]), out)
        mode = lambda name: stat.S_IMODE((out / name).stat().st_mode)
        self.assertEqual(mode("server/silverplate"), 0o755)
        self.assertEqual(mode("lists/config.toml"), 0o644)
        self.assertEqual(mode("server/odd"), 0o755)


class Checksum(Scratch):
    def setUp(self):
        super().setUp()
        self.file = self.root / "silverplate.mcpb"
        self.file.write_bytes(b"the file")
        self.digest = hashlib.sha256(b"the file").hexdigest()

    def test_the_file_beside_it_is_compared(self):
        Path(f"{self.file}.sha256").write_text(f"{self.digest}  silverplate.mcpb\n")
        self.assertEqual(self.verify.check_checksum(self.file, None), "ok")
        Path(f"{self.file}.sha256").write_text(f"{'0' * 64}  silverplate.mcpb\n")
        with self.assertRaises(self.verify.CheckFailed):
            self.verify.check_checksum(self.file, None)

    def test_a_digest_given_is_compared(self):
        self.assertEqual(self.verify.check_checksum(self.file, self.digest.upper()), "ok")
        with self.assertRaises(self.verify.CheckFailed):
            self.verify.check_checksum(self.file, "0" * 64)

    def test_nothing_to_compare_with_is_a_skip_not_an_ok(self):
        self.assertEqual(self.verify.check_checksum(self.file, None), "skip")


@unittest.skipUnless(Path("/usr/bin/sandbox-exec").exists(), "the network sandbox is macOS only")
class ClosedNetwork(unittest.TestCase):
    def test_a_program_that_tries_the_network_is_stopped(self):
        verify = load()
        command = ["/usr/bin/sandbox-exec", "-p", verify.NO_NETWORK]
        tried = subprocess.run([*command, "/usr/bin/nc", "-z", "-w", "2", "127.0.0.1", "9"],
                               capture_output=True)
        self.assertEqual(tried.returncode, -9, tried)
        quiet = subprocess.run([*command, "/bin/echo", "fine"], capture_output=True)
        self.assertEqual((quiet.returncode, quiet.stdout), (0, b"fine\n"))


if __name__ == "__main__":
    unittest.main()
