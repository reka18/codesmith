#!/usr/bin/env python3
"""Tests for scripts/ci-skip.sh (D103), each in a throwaway git repository.

The checks of the branch's previous commit come from a file
(CI_SKIP_CHECKS_FILE), so nothing talks to GitHub.
"""

import os
import subprocess
import sys
import tempfile
import unittest

sys.dont_write_bytecode = True
SCRIPT = os.path.join(os.path.dirname(os.path.abspath(__file__)), "ci-skip.sh")
PASSED = "Linux x86_64 success\nLinux arm64 success\nmacOS arm64 success\n"


class Repo:
    def __init__(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.root = self.tmp.name
        self.env = {k: v for k, v in os.environ.items() if not k.startswith("GIT_")}
        self.env.update(
            GIT_CONFIG_GLOBAL=os.devnull,
            GIT_CONFIG_NOSYSTEM="1",
            GIT_AUTHOR_NAME="t",
            GIT_AUTHOR_EMAIL="t@example.invalid",
            GIT_COMMITTER_NAME="t",
            GIT_COMMITTER_EMAIL="t@example.invalid",
        )
        self.git("init", "-q", "-b", "main")
        self.write("a.txt", "a\n")
        self.commit("base")

    def git(self, *args, check=True):
        return subprocess.run(
            ["git", *args], cwd=self.root, env=self.env, check=check, capture_output=True, text=True
        ).stdout.strip()

    def write(self, rel, text):
        p = os.path.join(self.root, rel)
        os.makedirs(os.path.dirname(p), exist_ok=True)
        with open(p, "w") as f:
            f.write(text)

    def commit(self, msg):
        self.git("add", "-A")
        self.git("commit", "-q", "-m", msg)
        return self.git("rev-parse", "HEAD")

    def branch_with_main_moved(self, main_file="m.txt", branch_file="b.txt"):
        """A branch with one commit, main with one more, both from base."""
        self.git("checkout", "-q", "-b", "feature")
        self.write(branch_file, "branch\n")
        tip = self.commit("feature work")
        self.git("checkout", "-q", "main")
        self.write(main_file, "main\n")
        self.commit("main moves")
        self.git("checkout", "-q", "feature")
        return tip

    def decide(self, head="HEAD", base="main", checks=PASSED):
        f = os.path.join(self.root, ".checks")
        with open(f, "w") as fh:
            fh.write(checks)
        env = dict(self.env, CI_SKIP_CHECKS_FILE=f)
        r = subprocess.run(
            ["sh", SCRIPT, head, base], cwd=self.root, env=env, capture_output=True, text=True
        )
        self.assert_ok = r.returncode
        return r.stdout.strip(), r.stderr.strip()


class CiSkipTest(unittest.TestCase):
    def setUp(self):
        self.r = Repo()

    def tearDown(self):
        self.r.tmp.cleanup()

    def test_a_clean_merge_of_main_into_a_passing_branch_skips(self):
        self.r.branch_with_main_moved()
        self.r.git("merge", "-q", "--no-edit", "main")
        out, err = self.r.decide()
        self.assertEqual(out, "skip", err)

    def test_a_branch_whose_previous_commit_failed_runs(self):
        self.r.branch_with_main_moved()
        self.r.git("merge", "-q", "--no-edit", "main")
        for checks in [
            "Linux x86_64 success\nLinux arm64 failure\nmacOS arm64 success\n",
            "Linux x86_64 success\nLinux arm64 success\n",  # one missing
            "Linux x86_64 success\nLinux arm64 success\nmacOS arm64 null\n",  # still running
            "",
            "Linux x86_64 successful\nLinux arm64 success\nmacOS arm64 success\n",  # no partial match
        ]:
            out, err = self.r.decide(checks=checks)
            self.assertEqual(out, "run", (checks, err))

    def test_a_conflict_resolved_by_hand_runs(self):
        self.r.branch_with_main_moved(main_file="same.txt", branch_file="same.txt")
        self.r.git("merge", "-q", "--no-edit", "main", check=False)
        self.r.write("same.txt", "resolved\n")
        self.r.commit("merge main, resolved")
        out, err = self.r.decide()
        self.assertEqual(out, "run", err)
        self.assertIn("conflicts", err)

    def test_a_clean_merge_with_an_extra_edit_runs(self):
        self.r.branch_with_main_moved()
        self.r.git("merge", "-q", "--no-commit", "main")
        self.r.write("sneaky.rs", "fn x() {}\n")
        self.r.git("add", "-A")
        self.r.git("commit", "-q", "-m", "merge main")
        out, err = self.r.decide()
        self.assertEqual(out, "run", err)
        self.assertIn("differs from a clean merge", err)

    def test_an_ordinary_commit_runs(self):
        self.r.branch_with_main_moved()
        self.r.write("c.txt", "more\n")
        self.r.commit("more work")
        out, err = self.r.decide()
        self.assertEqual(out, "run", err)

    def test_merging_something_not_on_main_runs(self):
        self.r.branch_with_main_moved()
        self.r.git("checkout", "-q", "-b", "other", "main~1")
        self.r.write("o.txt", "other\n")
        self.r.commit("other branch")
        self.r.git("checkout", "-q", "feature")
        self.r.git("merge", "-q", "--no-edit", "other")
        out, err = self.r.decide()
        self.assertEqual(out, "run", err)
        self.assertIn("isn't on main", err)

    def test_a_merge_whose_first_parent_is_main_runs(self):
        # Main merged with the branch the other way round (parents swapped).
        tip = self.r.branch_with_main_moved()
        self.r.git("checkout", "-q", "main")
        self.r.git("merge", "-q", "--no-edit", tip)
        out, err = self.r.decide(base="main")
        self.assertEqual(out, "run", err)

    def test_an_octopus_merge_runs(self):
        self.r.branch_with_main_moved()
        self.r.git("checkout", "-q", "-b", "x", "main~1")
        self.r.write("x.txt", "x\n")
        self.r.commit("x")
        self.r.git("checkout", "-q", "feature")
        self.r.git("merge", "-q", "--no-edit", "main", "x")
        self.assertEqual(len(self.r.git("rev-list", "--parents", "-n", "1", "HEAD").split()), 4)
        out, err = self.r.decide(base="main")
        self.assertEqual(out, "run", err)
        self.assertIn("isn't a merge of two commits", err)

    def test_bad_arguments_run(self):
        for args in [[], ["HEAD"], ["nope", "main"], ["HEAD", "nope"]]:
            r = subprocess.run(
                ["sh", SCRIPT, *args], cwd=self.r.root, env=self.r.env, capture_output=True, text=True
            )
            self.assertEqual(r.returncode, 0)
            self.assertEqual(r.stdout.strip(), "run", (args, r.stderr))

    def test_without_a_repository_name_or_checks_file_it_runs(self):
        self.r.branch_with_main_moved()
        self.r.git("merge", "-q", "--no-edit", "main")
        env = {k: v for k, v in self.r.env.items() if k not in ("GITHUB_REPOSITORY", "CI_SKIP_CHECKS_FILE")}
        r = subprocess.run(
            ["sh", SCRIPT, "HEAD", "main"], cwd=self.r.root, env=env, capture_output=True, text=True
        )
        self.assertEqual(r.stdout.strip(), "run", r.stderr)

    def test_a_merge_after_an_earlier_skipped_merge_still_skips(self):
        # Two clean merges in a row: the first one's checks passed by skipping.
        self.r.branch_with_main_moved()
        self.r.git("merge", "-q", "--no-edit", "main")
        self.r.git("checkout", "-q", "main")
        self.r.write("m2.txt", "again\n")
        self.r.commit("main moves again")
        self.r.git("checkout", "-q", "feature")
        self.r.git("merge", "-q", "--no-edit", "main")
        out, err = self.r.decide()
        self.assertEqual(out, "skip", err)


if __name__ == "__main__":
    unittest.main()
