# Notes for AI agents working on Telchar

- **Why things are the way they are:** read [`DECISIONLOG.md`](DECISIONLOG.md)
  first, then the decisions from D102 on in
  [`docs/decisions/`](docs/decisions/README.md). Every decision has a stable id (`#d15`) and links to its design doc in
  [`docs/design/`](docs/design/) or its pull request. Changelog entries link to
  the decisions behind them.
- **Before changing behaviour a decision covers,** check whether the change
  contradicts it. If it does, the decision has to change first, and that's the
  maintainer's call.
- **Contributing:** [`CONTRIBUTING.md`](CONTRIBUTING.md) covers tests, docs,
  the changelog and the decision log. Never edit `CHANGELOG.md` or add to
  `DECISIONLOG.md` in a pull request: a changelog entry is a file in
  [`changes/`](changes/README.md), a new decision a file in
  `docs/decisions/` ([D102](docs/decisions/d102.md)). User documentation is in [`docs/`](docs/).
