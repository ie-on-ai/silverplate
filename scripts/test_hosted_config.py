"""Tests for hosted-config.py: run with `python3 -I scripts/test_hosted_config.py`."""
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path

SCRIPT = Path(__file__).resolve().parent / "hosted-config.py"
DEFAULT = ["ai-habits", "ai-habits-en", "plain-en", "markup"]
NAMED = []
# Kept private: never in the hosted checker or the public copy.
PRIVATE = ["core", "core-en", "formal-register", "public"]


def git(repo, *args):
    subprocess.run(["git", "-C", str(repo), "-c", "user.name=t", "-c", "user.email=t@example.com",
                    "-c", "commit.gpgsign=false", *args], check=True, capture_output=True)


class HostedConfig(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.addCleanup(self.tmp.cleanup)
        self.root = Path(self.tmp.name)
        self.repo = self.root / "packs-repo"
        for pid in DEFAULT + NAMED + PRIVATE + ["manners"]:
            d = self.repo / "packs" / pid
            d.mkdir(parents=True)
            (d / "pack.toml").write_text(f'id = "{pid}"\n')
            (d / "terms.csv").write_text("term,gloss\nx,y\n")
        (self.repo / "readers" / "executive").mkdir(parents=True)
        (self.repo / "readers" / "executive" / "terms.csv").write_text("term,gloss\n")
        (self.repo / ".gitignore").write_text("scratch.csv\n.DS_Store\n")
        subprocess.run(["git", "init", "-q", str(self.repo)], check=True)
        git(self.repo, "add", "-A")
        git(self.repo, "commit", "-q", "-m", "init")
        self.out = self.root / "out"

    def run_script(self):
        return subprocess.run([sys.executable, "-I", str(SCRIPT), "--packs-repo", str(self.repo),
                               "--out", str(self.out)], capture_output=True, text=True)

    def short(self):
        return subprocess.run(["git", "-C", str(self.repo), "rev-parse", "--short", "HEAD"],
                              capture_output=True, text=True, check=True).stdout.strip()

    def test_copies_only_the_free_packs(self):
        r = self.run_script()
        self.assertEqual(r.returncode, 0, r.stderr)
        got = sorted(p.name for p in (self.out / "packs").iterdir())
        self.assertEqual(got, sorted(DEFAULT + NAMED))
        self.assertFalse((self.out / "readers").exists())
        self.assertFalse((self.out / "personal").exists())
        self.assertTrue((self.out / "packs" / "ai-habits" / "terms.csv").is_file())

    def test_ignored_files_do_not_go_out(self):
        (self.repo / "packs" / "ai-habits" / "scratch.csv").write_text("secret,row\n")
        (self.repo / "packs" / "ai-habits" / ".DS_Store").write_text("x")
        r = self.run_script()
        self.assertEqual(r.returncode, 0, r.stderr)
        names = sorted(p.name for p in (self.out / "packs" / "ai-habits").iterdir())
        self.assertEqual(names, ["pack.toml", "terms.csv"])

    def test_config_lists_them_in_order(self):
        r = self.run_script()
        self.assertEqual(r.returncode, 0, r.stderr)
        lines = (self.out / "config.toml").read_text().splitlines()
        self.assertEqual(lines[0], "# The free packs of the hosted checker, built by "
                         f"scripts/hosted-config.py from the packs repo at {self.short()}.")
        self.assertEqual(lines[1], "default_packs = [" + ", ".join(f'"packs/{p}"' for p in DEFAULT) + "]")
        self.assertEqual(lines[2], 'named_packs = []')

    def test_refuses_uncommitted_changes(self):
        (self.repo / "packs" / "ai-habits" / "terms.csv").write_text("term,gloss\nz,z\n")
        r = self.run_script()
        self.assertEqual(r.returncode, 1)
        self.assertIn("uncommitted changes", r.stderr + r.stdout)
        self.assertFalse(self.out.exists())

    def test_refuses_a_missing_pack(self):
        subprocess.run(["rm", "-r", str(self.repo / "packs" / "plain-en")], check=True)
        git(self.repo, "add", "-A")
        git(self.repo, "commit", "-q", "-m", "drop")
        r = self.run_script()
        self.assertEqual(r.returncode, 1)
        self.assertIn("plain-en", r.stderr + r.stdout)
        self.assertFalse(self.out.exists())

    def test_refuses_symlinks(self):
        (self.repo / "packs" / "ai-habits" / "link.csv").symlink_to("terms.csv")
        git(self.repo, "add", "-A")
        git(self.repo, "commit", "-q", "-m", "link")
        r = self.run_script()
        self.assertEqual(r.returncode, 1)
        self.assertIn("symlink", r.stderr + r.stdout)
        self.assertFalse(self.out.exists())

    def commit_pack(self, pid, files):
        for name, text in files.items():
            (self.repo / "packs" / pid / name).write_text(text, encoding="utf-8")
        git(self.repo, "add", "-A")
        git(self.repo, "commit", "-q", "-m", "notes")

    def test_internal_notes_are_dropped(self):
        self.commit_pack("ai-habits-en", {
            "pack.toml": '# Batch d (piece 3), drafted 2026-12-08 under the clean room.\nname = "ai-habits-en"\n',
            "terms.csv": "# Batch d, approved by the maintainer 2026-12-06.\nterm,gloss,source\nx,y,z\n",
        })
        r = self.run_script()
        self.assertEqual(r.returncode, 0, r.stderr)
        pack = self.out / "packs" / "ai-habits-en"
        self.assertEqual((pack / "pack.toml").read_text(), 'name = "ai-habits-en"\n')
        self.assertEqual((pack / "terms.csv").read_text(), "term,gloss,source\nx,y,z\n")

    def test_sources_become_plain_credits(self):
        self.commit_pack("ai-habits-en", {"terms.csv": (
            "term,regex,gloss,action,source\n"
            'empty frame,,drop it,replace,"Batch d 2026-12-08 (AI-writing habits: empty frames; idea from Wikipedia ""Signs of AI writing"" (CC BY-SA): '
            'the note on didactic disclaimers, and blader/humanizer (MIT, category level)), own words"\n'
            'set opening,,state it,replace,"Batch b 2026-12-03 (AI-writing habits: set openings; example from the piece 3 design §7.6), own words"\n'
            'double passive,,active,replace,"Batch b 2026-12-06 (AI-writing habits: double passive; ideas from ZeroCho TV vGgIX9S-aaA and epoko77-ai/im-not-ai (MIT)), own words"\n'
            'utilize,,use,replace,"Batch d 2026-12-08 (plain English: simple words; idea from the US Federal Plain Language Guidelines, plainlanguage.gov, US government work), own words"\n')})
        self.commit_pack("markup", {"terms.csv": (
            "term,regex,gloss,action,source,audience,scope\n"
            "reference entry,x,,keep,Maintainer 2026-11-30 SP-REG-1 (reference entries stay in the work's language),,\n")})
        r = self.run_script()
        self.assertEqual(r.returncode, 0, r.stderr)
        rows = (self.out / "packs" / "ai-habits-en" / "terms.csv").read_text().splitlines()
        self.assertEqual(rows[1], 'empty frame,,drop it,replace,"AI-writing habits: empty frames; ideas from Wikipedia ""Signs of AI writing"" (CC BY-SA) and blader/humanizer (MIT)"')
        self.assertEqual(rows[2], "set opening,,state it,replace,AI-writing habits: set openings")
        self.assertEqual(rows[3], "double passive,,active,replace,AI-writing habits: double passive; ideas from ZeroCho TV and epoko77-ai/im-not-ai (MIT)")
        self.assertEqual(rows[4], "utilize,,use,replace,plain English: simple words; ideas from the US Federal Plain Language Guidelines (US government work)")
        markup = (self.out / "packs" / "markup" / "terms.csv").read_text().splitlines()
        self.assertEqual(markup[1], "reference entry,x,,keep,reference entries stay in the work's language,,")

    def test_a_leftover_internal_note_fails(self):
        self.commit_pack("ai-habits", {"guide.md": "### AI 글투\n\n- Approved by the maintainer on 2026-12-06.\n"})
        r = self.run_script()
        self.assertEqual(r.returncode, 1)
        self.assertIn("packs/ai-habits/guide.md", r.stderr)
        self.assertFalse(self.out.exists())

    def test_refuses_an_existing_out(self):
        self.out.mkdir()
        r = self.run_script()
        self.assertEqual(r.returncode, 2)

    def test_copies_voice_csvs_without_comments(self):
        vdir = self.repo / "voice"
        vdir.mkdir()
        (vdir / "ko.csv").write_text("# comment\ncluster,term,regex,note\nko/use,쓰다,,plain\nko/use,활용하다,,formal\n", encoding="utf-8")
        (vdir / "en.csv").write_text("# comment\ncluster,term,regex,note\nen/use,use,,plain\nen/use,utilize,,formal\n", encoding="utf-8")
        git(self.repo, "add", "-A")
        git(self.repo, "commit", "-q", "-m", "voice")
        r = self.run_script()
        self.assertEqual(r.returncode, 0, r.stderr)
        self.assertEqual((self.out / "voice" / "ko.csv").read_text(encoding="utf-8"),
                         "cluster,term,regex,note\nko/use,쓰다,,plain\nko/use,활용하다,,formal\n")
        self.assertEqual((self.out / "voice" / "en.csv").read_text(encoding="utf-8"),
                         "cluster,term,regex,note\nen/use,use,,plain\nen/use,utilize,,formal\n")

    def test_refuses_voice_symlink_and_leftover_note(self):
        vdir = self.repo / "voice"
        vdir.mkdir()
        (vdir / "en.csv").write_text("cluster,term,regex,note\nen/use,use,,plain\nen/use,utilize,,formal\n", encoding="utf-8")
        (vdir / "link.csv").symlink_to("en.csv")
        git(self.repo, "add", "-A")
        git(self.repo, "commit", "-q", "-m", "voice link")
        r = self.run_script()
        self.assertEqual(r.returncode, 1)
        self.assertIn("symlink", r.stderr)
        self.assertFalse(self.out.exists())
        (vdir / "link.csv").unlink()
        (vdir / "en.csv").write_text("cluster,term,regex,note\nen/use,use,,approved by maintainer 2026-12-01\nen/use,utilize,,formal\n", encoding="utf-8")
        git(self.repo, "add", "-A")
        git(self.repo, "commit", "-q", "-m", "voice note")
        r = self.run_script()
        self.assertEqual(r.returncode, 1)
        self.assertIn("voice/en.csv", r.stderr)
        self.assertFalse(self.out.exists())


if __name__ == "__main__":
    unittest.main()
