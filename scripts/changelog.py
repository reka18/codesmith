#!/usr/bin/env python3
"""Changelog fragments and decision files (D102).

Each pull request adds its changelog entry as a file of its own in
`changes/`, and a decision from D102 on as `docs/decisions/dNNN.md`, so
two open pull requests never edit the same lines.

    scripts/changelog.py check              # CI: fragments and decisions are well formed
    scripts/changelog.py preview            # the next release's entries, newest first
    scripts/changelog.py release VERSION [DATE]
        # fold the fragments into CHANGELOG.md under "## VERSION — DATE"
        # (with what's left under "## Unreleased") and delete them

Fragments are ordered newest first by the time git first saw them (a
fragment git doesn't know yet counts as newest), then by name.
"""

import datetime
import os
import re
import subprocess
import sys

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
CHANGES = "changes"
DECISIONS = os.path.join("docs", "decisions")
# Decisions before this id stay in DECISIONLOG.md; this one and later are
# files of their own.
FIRST_FILE_DECISION = 102
README = "README.md"


def fragments(root):
    d = os.path.join(root, CHANGES)
    if not os.path.isdir(d):
        return []
    return sorted(
        f for f in os.listdir(d) if f.endswith(".md") and f != README and not f.startswith(".")
    )


def added_at(root, path):
    """When git first saw `path` (seconds), or None for a file it doesn't know."""
    try:
        out = subprocess.run(
            ["git", "log", "--diff-filter=A", "--format=%ct", "--", path],
            cwd=root,
            capture_output=True,
            text=True,
            check=True,
        ).stdout.split()
    except (OSError, subprocess.CalledProcessError):
        return None
    return int(out[-1]) if out else None


def ordered(root):
    """Fragment names, newest first."""
    names = fragments(root)
    times = {n: added_at(root, os.path.join(CHANGES, n)) for n in names}
    newest = max([t for t in times.values() if t is not None], default=0) + 1
    return sorted(names, key=lambda n: (-(times[n] if times[n] is not None else newest), n))


def read(root, rel):
    with open(os.path.join(root, rel), encoding="utf-8") as f:
        return f.read()


def fragment_problems(root):
    out = []
    for n in fragments(root):
        rel = os.path.join(CHANGES, n)
        text = read(root, rel)
        if not text.strip():
            out.append(f"{rel}: empty")
        elif not text.lstrip().startswith("- "):
            out.append(f"{rel}: must start with a list item (\"- **What changed.** ...\")")
        elif re.search(r"^#", text, re.M):
            out.append(f"{rel}: no headings; the release adds the version heading")
    return out


def log_ids(root):
    return [int(m) for m in re.findall(r'<a id="d(\d+)"></a>', read(root, "DECISIONLOG.md"))]


def decision_problems(root):
    out = []
    logged = log_ids(root)
    seen = {}
    for i in logged:
        if i in seen:
            out.append(f"DECISIONLOG.md: D{i} appears twice")
        seen[i] = "DECISIONLOG.md"
    late = [i for i in logged if i >= FIRST_FILE_DECISION]
    for i in late:
        out.append(
            f"DECISIONLOG.md: D{i} belongs in {DECISIONS}/d{i}.md "
            f"(decisions from D{FIRST_FILE_DECISION} on are files of their own)"
        )
    d = os.path.join(root, DECISIONS)
    files = sorted(os.listdir(d)) if os.path.isdir(d) else []
    for f in files:
        if f == README or f.startswith("."):
            continue
        rel = os.path.join(DECISIONS, f)
        m = re.fullmatch(r"d(\d+)\.md", f)
        if not m:
            out.append(f"{rel}: name it dNNN.md, after its id")
            continue
        i = int(m.group(1))
        if i < FIRST_FILE_DECISION:
            out.append(f"{rel}: D{i} is in DECISIONLOG.md; files start at D{FIRST_FILE_DECISION}")
        if i in seen:
            out.append(f"{rel}: D{i} is taken (also in {seen[i]}); use the next free id")
        seen[i] = rel
        first = read(root, rel).lstrip().splitlines()[:1]
        if not first or not re.match(rf"# D{i}\. \S", first[0]):
            out.append(f"{rel}: must start with \"# D{i}. Title (YYYY-MM-DD)\"")
    return out


def entries(root):
    parts = [read(root, os.path.join(CHANGES, n)).strip() for n in ordered(root)]
    return "\n".join(p + "\n" for p in parts if p)


UNRELEASED = re.compile(r"^## Unreleased\n", re.M)
NEXT_HEADING = re.compile(r"^## ", re.M)


def release(root, version, date):
    changelog = read(root, "CHANGELOG.md")
    new = entries(root)
    m = UNRELEASED.search(changelog)
    if m:
        start = m.end()
        nxt = NEXT_HEADING.search(changelog, start)
        end = nxt.start() if nxt else len(changelog)
        old = changelog[start:end].strip("\n")
        body = "\n".join(x for x in [new.strip("\n"), old] if x)
        head = changelog[: m.start()]
        tail = changelog[end:]
    else:
        nxt = NEXT_HEADING.search(changelog)
        cut = nxt.start() if nxt else len(changelog)
        body = new.strip("\n")
        head, tail = changelog[:cut], changelog[cut:]
    if not body:
        raise SystemExit("nothing to release: no fragments and no Unreleased entries")
    section = f"## {version} — {date}\n\n{body}\n\n"
    with open(os.path.join(root, "CHANGELOG.md"), "w", encoding="utf-8") as f:
        f.write(head.rstrip("\n") + "\n\n" + section + tail.lstrip("\n"))
    for n in fragments(root):
        os.remove(os.path.join(root, CHANGES, n))


def main(argv, root=ROOT):
    if len(argv) < 2:
        print(__doc__.strip(), file=sys.stderr)
        return 2
    cmd = argv[1]
    if cmd == "check":
        problems = fragment_problems(root) + decision_problems(root)
        for p in problems:
            print(p, file=sys.stderr)
        return 1 if problems else 0
    if cmd == "preview":
        sys.stdout.write(entries(root))
        return 0
    if cmd == "release" and len(argv) in (3, 4):
        date = argv[3] if len(argv) == 4 else datetime.date.today().isoformat()
        release(root, argv[2], date)
        return 0
    print(__doc__.strip(), file=sys.stderr)
    return 2


if __name__ == "__main__":
    sys.exit(main(sys.argv))
