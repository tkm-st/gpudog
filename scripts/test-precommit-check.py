#!/usr/bin/env python3
"""Test scripts/precommit-check.sh in a throwaway repository under tmp/."""

import os
import shutil
import subprocess
import tempfile
import unittest
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
LARGE = 1048577


class PrecommitCheck(unittest.TestCase):
    def setUp(self):
        (ROOT / "tmp").mkdir(exist_ok=True)
        self.repo = Path(tempfile.mkdtemp(prefix="precommit-", dir=ROOT / "tmp"))
        self.addCleanup(shutil.rmtree, self.repo)
        # As a hook, git sets GIT_DIR and GIT_INDEX_FILE for the real repository.
        self.env = {k: v for k, v in os.environ.items() if not k.startswith("GIT_")}
        self.git("init", "-q")
        self.write("scripts/precommit-check.sh", (ROOT / "scripts/precommit-check.sh").read_bytes())
        # The text check has its own rules; here it only has to pass.
        self.write("scripts/check-repo-text.py", b"")

    def git(self, *args):
        identity = ["-c", "user.name=t", "-c", "user.email=t@example.invalid"]
        subprocess.run(["git", *identity, *args], cwd=self.repo, env=self.env, check=True)

    def write(self, name, content=b"x\n"):
        path = self.repo / name
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_bytes(content)

    def check(self):
        result = subprocess.run(
            ["bash", "scripts/precommit-check.sh"],
            cwd=self.repo, env=self.env, capture_output=True, text=True,
        )
        return result.returncode, result.stdout

    def assert_blocked(self, reason):
        code, output = self.check()
        self.assertEqual(code, 1, output)
        self.assertIn(f"BLOCKED: {reason}", output)

    def test_ordinary_files_pass(self):
        self.write("src/größe one.rs")
        self.git("add", "src")
        code, output = self.check()
        self.assertEqual(code, 0, output)
        self.assertIn("  src/größe one.rs\n", output)

    def test_nothing_staged(self):
        code, output = self.check()
        self.assertEqual(code, 1)
        self.assertIn("Nothing staged", output)

    def test_artifact_with_a_name_git_quotes(self):
        self.write("target/é one.o")
        self.git("add", "-f", "target")
        self.assert_blocked("artifact staged: target/é one.o")

    def test_large_file_with_a_name_git_quotes(self):
        self.write("größe.bin", bytes(LARGE))
        self.git("add", "größe.bin")
        self.assert_blocked("large file staged: größe.bin (1024 KiB)")

    def test_size_is_that_of_the_staged_content(self):
        self.write("big.bin", bytes(LARGE))
        self.git("add", "big.bin")
        self.write("big.bin", b"")
        self.assert_blocked("large file staged: big.bin")

        self.write("big.bin")
        self.git("add", "big.bin")
        self.write("big.bin", bytes(LARGE))
        code, output = self.check()
        self.assertEqual(code, 0, output)

    def test_removing_an_artifact_passes(self):
        self.write("target/é.o", bytes(LARGE))
        self.git("add", "-f", "target")
        self.git("commit", "-qm", "x")
        self.git("rm", "-q", "--cached", "target/é.o")
        code, output = self.check()
        self.assertEqual(code, 0, output)

    def test_embedded_repository(self):
        self.write("nested é/file")
        self.git("-C", "nested é", "init", "-q")
        self.git("-C", "nested é", "add", "file")
        self.git("-C", "nested é", "commit", "-qm", "x")
        self.git("-c", "advice.addEmbeddedRepo=false", "add", "nested é")
        self.assert_blocked("embedded git repository staged (gitlink, mode 160000): nested é")


if __name__ == "__main__":
    unittest.main()
