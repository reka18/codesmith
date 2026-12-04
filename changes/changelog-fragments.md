- **Changelog entries and new decisions are files of their own.** A pull
  request adds its changelog entry in `changes/` and a decision from D102
  on in `docs/decisions/`, so open pull requests no longer conflict over
  `CHANGELOG.md` and `DECISIONLOG.md`. `scripts/changelog.py` folds the
  entries into the changelog at a release and checks both in CI.
  ([D102](docs/decisions/d102.md))
