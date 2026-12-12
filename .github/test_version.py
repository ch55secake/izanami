"""Exercise the release script against local Git histories."""
import os
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path


class ReleaseVersion(unittest.TestCase):
    def setUp(self):
        repo = tempfile.TemporaryDirectory()
        self.addCleanup(repo.cleanup)
        self.root = repo.name
        self.env = dict(os.environ, GIT_CONFIG_GLOBAL=os.devnull, GIT_CONFIG_NOSYSTEM="1")
        self.git("init", "-q", "-b", "main")
        self.git("config", "user.name", "Release fixture")
        self.git("config", "user.email", "fixture@example.org")
        self.commit("chore: initialise")

    def git(self, *args):
        subprocess.run(["git", *args], cwd=self.root, env=self.env, check=True)

    def commit(self, title):
        self.git("commit", "-q", "--allow-empty", "-m", title)

    def assert_tag(self, tag):
        script = Path(__file__).resolve().with_name("version.py")
        output = subprocess.check_output(
            [sys.executable, script], cwd=self.root, env=self.env, text=True
        )
        self.assertEqual(output, f"tag={tag}\n")

    def test_initial_release_and_no_republication(self):
        self.assert_tag("v0.1.0")
        self.git("tag", "v0.1.0")
        self.commit("docs: explain installation")
        self.assert_tag("")

    def test_highest_change_since_latest_stable_tag_wins(self):
        self.git("tag", "v0.9.0")
        self.commit("feat: add reports")
        self.git("tag", "v0.10.0")
        self.commit("perf(scan): reuse blobs")
        self.git("tag", "v0.11.0-rc.1")
        self.assert_tag("v0.10.1")
        self.commit("feat(cli): import reports")
        self.commit("fix: correct a line number")
        self.assert_tag("v0.11.0")
        self.commit("refactor(db)!: change storage")
        self.assert_tag("v1.0.0")

    def test_unmerged_tags_do_not_change_the_base(self):
        self.git("tag", "v1.2.3")
        self.git("switch", "-q", "-c", "other")
        self.commit("feat!: experiment")
        self.git("tag", "v2.0.0")
        self.git("switch", "-q", "main")
        self.commit("fix(cli): handle empty input")
        self.assert_tag("v1.2.4")


if __name__ == "__main__":
    unittest.main()
