#!/usr/bin/env python3
"""Tests for scripts/changelog.py, each in a throwaway git repository."""

import os
import subprocess
import sys
import tempfile
import unittest

# Never write __pycache__ into the repository.
sys.dont_write_bytecode = True
sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
import changelog  # noqa: E402

HEAD = """# Changelog

Intro.

"""
OLD = """## 0.8.0 — 2026-11-27

- **Old.** Released before.
"""
LOG = """# Decision log

<a id="d100"></a>
### D100. A (2026-12-03)

<a id="d101"></a>
### D101. B (2026-12-04)
"""


class Repo:
    def __init__(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.root = self.tmp.name
        env = {k: v for k, v in os.environ.items() if not k.startswith("GIT_")}
        env.update(
            GIT_CONFIG_GLOBAL=os.devnull,
            GIT_CONFIG_NOSYSTEM="1",
            GIT_AUTHOR_NAME="t",
            GIT_AUTHOR_EMAIL="t@example.invalid",
            GIT_COMMITTER_NAME="t",
            GIT_COMMITTER_EMAIL="t@example.invalid",
        )
        self.env = env
        self.git("init", "-q")
        self.t = 1_700_000_000

    def git(self, *args, when=None):
        env = dict(self.env)
        if when is not None:
            env["GIT_AUTHOR_DATE"] = env["GIT_COMMITTER_DATE"] = f"@{when} +0000"
        subprocess.run(["git", *args], cwd=self.root, env=env, check=True, capture_output=True)

    def write(self, rel, text):
        p = os.path.join(self.root, rel)
        os.makedirs(os.path.dirname(p), exist_ok=True)
        with open(p, "w", encoding="utf-8") as f:
            f.write(text)

    def read(self, rel):
        with open(os.path.join(self.root, rel), encoding="utf-8") as f:
            return f.read()

    def commit(self, *rels):
        self.t += 100
        self.git("add", *rels)
        self.git("commit", "-q", "-m", "x", when=self.t)

    def check(self):
        return changelog.fragment_problems(self.root) + changelog.decision_problems(self.root)


class ChangelogTest(unittest.TestCase):
    def setUp(self):
        self.r = Repo()
        self.r.write("CHANGELOG.md", HEAD + OLD)
        self.r.write("DECISIONLOG.md", LOG)
        self.r.commit("CHANGELOG.md", "DECISIONLOG.md")

    def tearDown(self):
        self.r.tmp.cleanup()

    def test_fragments_are_newest_first_by_when_git_first_saw_them(self):
        # Names sort the other way round, so order can only come from git.
        self.r.write("changes/b-older.md", "- **Older.** First.\n")
        self.r.commit("changes/b-older.md")
        self.r.write("changes/a-newer.md", "- **Newer.** Second.\n")
        self.r.commit("changes/a-newer.md")
        # Editing the older one later doesn't move it.
        self.r.write("changes/b-older.md", "- **Older.** First, edited.\n")
        self.r.commit("changes/b-older.md")
        self.r.write("changes/c-uncommitted.md", "- **Newest.** Not committed.\n")
        self.assertEqual(
            changelog.ordered(self.r.root), ["c-uncommitted.md", "a-newer.md", "b-older.md"]
        )

    def test_release_folds_fragments_and_unreleased_then_deletes_the_fragments(self):
        self.r.write("CHANGELOG.md", HEAD + "## Unreleased\n\n- **Pending.** From before.\n\n" + OLD)
        self.r.write("changes/x.md", "- **X.** Line one\n  continued.\n")
        self.r.write("changes/README.md", "How to write one.\n")
        changelog.release(self.r.root, "1.0.0", "2026-12-05")
        got = self.r.read("CHANGELOG.md")
        self.assertEqual(
            got,
            HEAD
            + "## 1.0.0 — 2026-12-05\n\n- **X.** Line one\n  continued.\n- **Pending.** From before.\n\n"
            + OLD,
        )
        self.assertFalse(os.path.exists(os.path.join(self.r.root, "changes/x.md")))
        self.assertTrue(os.path.exists(os.path.join(self.r.root, "changes/README.md")))

    def test_release_without_an_unreleased_section_goes_above_the_last_release(self):
        self.r.write("changes/x.md", "- **X.** Only.\n")
        changelog.release(self.r.root, "1.0.0", "2026-12-05")
        self.assertEqual(self.r.read("CHANGELOG.md"), HEAD + "## 1.0.0 — 2026-12-05\n\n- **X.** Only.\n\n" + OLD)

    def test_release_with_nothing_to_release_fails_and_changes_nothing(self):
        with self.assertRaises(SystemExit):
            changelog.release(self.r.root, "1.0.0", "2026-12-05")
        self.assertEqual(self.r.read("CHANGELOG.md"), HEAD + OLD)

    def test_bad_fragments_are_reported(self):
        self.r.write("changes/empty.md", "  \n")
        self.r.write("changes/prose.md", "Just words.\n")
        self.r.write("changes/heading.md", "- **Y.** ok\n## 1.0.0\n")
        self.r.write("changes/good.md", "- **Z.** Fine.\n")
        self.r.write("changes/notes.txt", "ignored: not markdown\n")
        problems = self.r.check()
        self.assertEqual(len(problems), 3, problems)
        for name in ["empty.md", "prose.md", "heading.md"]:
            self.assertTrue(any(name in p for p in problems), (name, problems))

    def test_decision_files_from_d102_are_checked(self):
        self.r.write("docs/decisions/d102.md", "# D102. Fragments (2026-12-04)\n\nText.\n")
        self.r.write("docs/decisions/README.md", "Index.\n")
        self.assertEqual(self.r.check(), [])

    def test_bad_decision_files_are_reported(self):
        cases = {
            "d101.md": "# D101. Taken (2026-12-04)\n",  # in the log, and before files start
            "d103.md": "# D104. Wrong id (2026-12-04)\n",
            "d105.md": "No heading\n",
            "fragments.md": "# D106. Badly named\n",
        }
        for name, text in cases.items():
            self.r.write(f"docs/decisions/{name}", text)
        problems = self.r.check()
        for name in cases:
            self.assertTrue(any(name in p for p in problems), (name, problems))

    def test_a_late_decision_in_the_log_or_a_repeated_id_is_reported(self):
        self.r.write("DECISIONLOG.md", LOG + '\n<a id="d102"></a>\n### D102. Late\n\n<a id="d100"></a>\n### D100. Again\n')
        problems = self.r.check()
        self.assertTrue(any("D102 belongs in" in p for p in problems), problems)
        self.assertTrue(any("D100 appears twice" in p for p in problems), problems)

    def test_two_branches_adding_fragments_never_conflict(self):
        self.r.git("checkout", "-q", "-b", "one")
        self.r.write("changes/one.md", "- **One.**\n")
        self.r.commit("changes/one.md")
        self.r.git("checkout", "-q", "-")
        self.r.git("checkout", "-q", "-b", "two")
        self.r.write("changes/two.md", "- **Two.**\n")
        self.r.commit("changes/two.md")
        self.r.git("merge", "-q", "--no-edit", "one")  # raises on a conflict
        self.assertEqual(changelog.fragments(self.r.root), ["one.md", "two.md"])

    def test_main_check_returns_one_on_problems_and_zero_when_clean(self):
        devnull = open(os.devnull, "w")
        old = sys.stderr
        sys.stderr = devnull
        try:
            self.assertEqual(changelog.main(["x", "check"], self.r.root), 0)
            self.r.write("changes/bad.md", "nope\n")
            self.assertEqual(changelog.main(["x", "check"], self.r.root), 1)
            self.assertEqual(changelog.main(["x"], self.r.root), 2)
            self.assertEqual(changelog.main(["x", "release"], self.r.root), 2)
        finally:
            sys.stderr = old
            devnull.close()


if __name__ == "__main__":
    unittest.main()
