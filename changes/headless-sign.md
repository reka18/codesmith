- **`telchar headless sign NAME` signs a headless agent's work.** For an
  agent that commits unsigned in worktrees of your repository: it finds
  each branch against its base (reporting, not signing, dirty worktrees,
  leftover files, empty, pushed and merging branches), shows the plan
  (commits, `diff --stat`, the scan for `--forbid` terms and AI
  attribution, the exact message), gets the go-ahead, squashes each
  branch (`-m`, `--message-file` or the editor; `--keep` keeps the
  commits), re-signs every commit as you with one sign-off in place of
  the agent's, verifies signature, key, identity and sign-off (putting
  every branch back on any failure), and prints the push and PR commands
  without running them. `--preview` shows the plan and changes nothing.
  `NAME` is a headless agent: its repository, worktrees folder and saved
  signing profile are used (flags, `--repo` and `--worktrees` override
  them), and an agent that signs with its own key is refused. See
  [signing an agent's work](docs/headless.md#signing-an-agents-work-telchar-headless-sign).
  ([D101](DECISIONLOG.md#d101))
- **A model may run `telchar headless sign`; your answer to its prompt
  approves the plan.** It always asks a person, in every agent and under
  `--auto` (which asks on the terminal or the session's prompt, or
  refuses with nobody to ask), and the prompt shows the signing plan, on
  a phone too. Approving gives that one plain command a single-use
  approval bound to the plan: a wrapper, a list of commands, a changed
  branch or message, a reused or made-up approval, or a missing sandbox
  means it refuses and changes nothing. A `telchar --headless` agent
  never gets one, and Claude Code's own Bash tool (D96) gets none either.
  ([D101](DECISIONLOG.md#d101))
