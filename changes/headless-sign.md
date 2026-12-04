- **`telchar headless sign` signs a headless agent's work.** For an
  agent that commits unsigned in worktrees of your repository: it finds
  each branch against its base (reporting, not signing, dirty worktrees,
  leftover files, empty, pushed and merging branches), shows the commits
  and diff, scans them for `--forbid` terms and AI attribution, asks you
  on the terminal, squashes each branch with a message you edit
  (`--keep` keeps the commits), re-signs every commit as you with one
  sign-off in place of the agent's, verifies signature, key, identity and
  sign-off (putting every branch back on any failure), and prints the
  push and PR commands without running them. Until named agents arrive,
  it takes `--repo` and `--worktrees`. See
  [signing an agent's work](docs/headless.md#signing-an-agents-work-telchar-headless-sign).
  ([D101](DECISIONLOG.md#d101))
- **`telchar headless` always asks a person.** A model's shell running
  any `telchar headless` command asks in every agent, and no rule, saved
  approval or "always" answer lifts it. `--auto` (in `telchar run`, the
  interactive UI and `serve`) no longer approves it: it asks on the
  terminal or the session's prompt, or refuses it with nobody to ask.
  ([D101](DECISIONLOG.md#d101))
