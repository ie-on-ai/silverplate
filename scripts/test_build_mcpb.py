"""Tests for build-mcpb.py: run with `python3 -I scripts/test_build_mcpb.py`."""
import importlib.util
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path

SCRIPT = Path(__file__).resolve().parent / "build-mcpb.py"
HOMEPAGE = "https://example.com/silverplate"


def load():
    spec = importlib.util.spec_from_file_location("build_mcpb", SCRIPT)
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    return module


class Manifest(unittest.TestCase):
    def setUp(self):
        self.build = load()

    def manifest(self, tools=(), desktop_floor="1.2.3"):
        return self.build.manifest("0.1.0", list(tools), desktop_floor, HOMEPAGE)

    def test_manifest_runs_the_server_with_the_lists_folder(self):
        m = self.manifest()
        self.assertEqual(m["server"], {
            "type": "binary",
            "entry_point": "server/silverplate",
            "mcp_config": {
                "command": "${__dirname}/server/silverplate",
                "args": ["mcp", "--lists-dir", "${__dirname}/lists"],
            },
        })
        self.assertEqual(m["compatibility"], {"platforms": ["darwin"], "claude_desktop": ">=1.2.3"})
        self.assertEqual((m["manifest_version"], m["name"], m["version"]), ("0.3", "silverplate", "0.1.0"))
        self.assertEqual(m["homepage"], HOMEPAGE)
        self.assertEqual(m["license"], "MIT")

    def test_version_comes_from_cargo_toml(self):
        with tempfile.TemporaryDirectory() as tmp:
            cargo = Path(tmp) / "Cargo.toml"
            cargo.write_text('[package]\nname = "x"\nversion = "9.8.7"\n', encoding="utf-8")
            self.assertEqual(self.build.cargo_version(cargo), "9.8.7")

    def test_the_publisher_is_fixed(self):
        self.assertEqual(self.manifest()["author"], {"name": "IE on AI"})

    def test_the_floor_is_left_out_when_unknown(self):
        m = self.manifest(desktop_floor=None)
        self.assertEqual(m["compatibility"], {"platforms": ["darwin"]})

    def test_the_floor_is_given_never_read_from_this_computer(self):
        # A floor read from the build computer would lock out every user one release behind.
        self.assertIsNone(self.build.parse_args(["--lists", "x"]).desktop_floor)
        given = self.build.parse_args(["--lists", "x", "--desktop-floor", "1.2.3"])
        self.assertEqual(given.desktop_floor, "1.2.3")
        self.assertFalse(hasattr(self.build, "desktop_version"))

    def test_tools_are_copied_as_given(self):
        tools = [{"name": "check_text", "description": "Check a draft."},
                 {"name": "list_packs", "description": "List the packs."}]
        self.assertEqual(self.manifest(tools)["tools"], tools)


class PrivatePaths(unittest.TestCase):
    """The program is published: it must not carry the builder's folders."""

    def setUp(self):
        self.build = load()
        self.home = Path("/opt/builder")
        self.root = self.home / "src" / "silverplate"

    def test_the_build_maps_the_builders_folders_away(self):
        flags = self.build.rustflags(self.home, self.root, "").split()
        self.assertEqual(flags, ["--remap-path-prefix=/opt/builder=/home",
                                 "--remap-path-prefix=/opt/builder/src/silverplate=/silverplate"])

    def test_flags_already_set_are_kept(self):
        flags = self.build.rustflags(self.home, self.root, "-C target-cpu=apple-m1")
        self.assertTrue(flags.startswith("-C target-cpu=apple-m1 --remap-path-prefix="), flags)

    def test_cargo_and_rustup_folders_outside_the_home_are_mapped_away_too(self):
        env = {"CARGO_HOME": "/scratch/cargo", "RUSTUP_HOME": "/scratch/rustup"}
        folders = self.build.builder_folders(self.home, self.root, env)
        self.assertEqual([str(f) for f, _ in folders],
                         ["/opt/builder", "/scratch/cargo", "/scratch/rustup", "/opt/builder/src/silverplate"])
        flags = self.build.rustflags(self.home, self.root, "", env).split()
        self.assertIn("--remap-path-prefix=/scratch/cargo=/cargo", flags)
        self.assertIn("--remap-path-prefix=/scratch/rustup=/rustup", flags)
        # The repo is last: the last prefix that matches a path is the one used.
        self.assertEqual(flags[-1], "--remap-path-prefix=/opt/builder/src/silverplate=/silverplate")

    def test_unset_or_empty_cargo_and_rustup_folders_are_left_out(self):
        folders = self.build.builder_folders(self.home, self.root, {"CARGO_HOME": ""})
        self.assertEqual([str(f) for f, _ in folders], ["/opt/builder", "/opt/builder/src/silverplate"])

    def test_a_program_holding_the_builders_home_is_refused(self):
        with tempfile.TemporaryDirectory() as tmp:
            program = Path(tmp) / "program"
            program.write_bytes(b"\x00code\x00/opt/builder/.cargo/registry/src/x.rs\x00")
            with self.assertRaises(self.build.Failed) as raised:
                self.build.check_no_private_path(program, [self.home])
            self.assertIn("1 time", str(raised.exception))
            # The message names the count, never the folder: it may be printed in public.
            self.assertNotIn("builder", str(raised.exception))
            program.write_bytes(b"\x00code\x00/home/.cargo/registry/src/x.rs\x00")
            self.build.check_no_private_path(program, [self.home])


class Usage(unittest.TestCase):
    def run_script(self, *args):
        return subprocess.run([sys.executable, "-I", str(SCRIPT), *args], capture_output=True, text=True)

    def test_both_list_sources_are_refused(self):
        r = self.run_script("--packs-repo", "x", "--lists", "y")
        self.assertEqual(r.returncode, 2, r.stderr)
        self.assertIn("--packs-repo", r.stderr)
        self.assertIn("--lists", r.stderr)

    def test_a_lists_folder_needs_its_config(self):
        with tempfile.TemporaryDirectory() as tmp:
            r = self.run_script("--lists", tmp)
        self.assertEqual(r.returncode, 2, r.stderr)
        self.assertIn("config.toml", r.stderr)


class Notices(unittest.TestCase):
    def test_the_licence_files_go_into_the_extension(self):
        build = load()
        with tempfile.TemporaryDirectory() as tmp:
            root, stage = Path(tmp, "repo"), Path(tmp, "stage")
            root.mkdir()
            stage.mkdir()
            (root / "LICENSE").write_text("MIT\n", encoding="utf-8")
            (root / "CONTENT-LICENSE.md").write_text("CC BY 4.0\n", encoding="utf-8")
            build.copy_notices(root, stage)
            self.assertEqual((stage / "LICENSE").read_text(encoding="utf-8"), "MIT\n")
            self.assertEqual((stage / "CONTENT-LICENSE.md").read_text(encoding="utf-8"), "CC BY 4.0\n")

    def test_the_libraries_notices_go_into_the_extension(self):
        build = load()
        with tempfile.TemporaryDirectory() as tmp:
            build.third_party_notices(build.ROOT, Path(tmp))
            text = (Path(tmp) / "THIRD-PARTY-LICENSES.md").read_text(encoding="utf-8")
            self.assertIn("# Third-party licenses", text)
            self.assertIn("## serde ", text)
            self.assertNotIn("## silverplate", text)

    def test_a_missing_licence_file_stops_the_build(self):
        build = load()
        with tempfile.TemporaryDirectory() as tmp:
            with self.assertRaises(build.Failed):
                build.copy_notices(Path(tmp), Path(tmp))


if __name__ == "__main__":
    unittest.main()
