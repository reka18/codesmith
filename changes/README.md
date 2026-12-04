# Changelog fragments

Each pull request adds its changelog entry here as a file of its own,
instead of editing `CHANGELOG.md`, so open pull requests never conflict
over it ([D102](../docs/decisions/d102.md)).

- **One file per change,** named for it: `changes/headless-wizard.md`.
- **The entry, as it will read in the changelog:** one or more list items,
  each starting `- **What changed.**`, ending with its decision link when
  there is one, such as `([D102](docs/decisions/d102.md))`. No headings.
  Links are written from the repository root, as in `CHANGELOG.md`.
- **Changing an entry later:** edit its file. Its place doesn't move.

At a release, `scripts/changelog.py release VERSION` puts the fragments
in `CHANGELOG.md` under the version's heading, newest first, and deletes
them. `scripts/changelog.py preview` shows what that will be. CI runs
`scripts/changelog.py check`.
