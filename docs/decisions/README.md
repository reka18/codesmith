# Decisions from D102 on

Each decision from D102 on is a file of its own here, `dNNN.md`, so two
open pull requests never conflict over the decision log. D1 to D101 are
in [`DECISIONLOG.md`](../../DECISIONLOG.md), and links to them
(`DECISIONLOG.md#d15`) keep working.

A decision file:

```markdown
# D102. Title (YYYY-MM-DD)

Planned / Built / Proposed. The decision, who made it and when.

- What was decided, point by point.

Design: link, if there is one.

- **Why:** the reason.
```

- **Its id** is the next free one: the highest here, plus one. If two pull
  requests take the same id, CI says so (`scripts/changelog.py check`) and
  the later one renumbers.
- **Link to it** as `[D102](docs/decisions/d102.md)` from the repository
  root (`../decisions/d102.md` from `docs/`).
- **A decision that replaces an older one** says so in both: in the older
  one's entry or file, a line saying what superseded it.
