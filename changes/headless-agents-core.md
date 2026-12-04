- **Headless agents' foundations: their folder, answers, runner and
  login service.** Each agent lives in `agents/NAME` in the data folder
  (its `home`, `workspace`, `secrets`, `worktrees` and `agent.log`, all
  owner-only and never written through a symlink), with its answers in
  `agent.json`; saving them writes its own config, `AGENTS.md` and git
  config. `telchar __agent NAME`, what its launchd or systemd login
  service runs, gives it its own `HOME`, `GNUPGHOME` when it has a key
  and the saved `PATH`, clears `TAILBUS_AGENT`, and runs the headless
  session on the local bus whatever config or `TELCHAR_BUS` say. The
  `telchar headless` wizard that sets them up is coming. See
  [Headless agents](docs/headless-agents.md). ([D101](DECISIONLOG.md#d101))
- **No agent can change the headless agents' folders or services, even
  when allowed.** `agents/` (but each agent's `workspace` and
  `worktrees`) and the agents' login services join the hosting files
  every route protects, Claude Code's own tools included. These files are
  now checked before any rule, so a rule allowing every edit, or
  `--auto`, no longer lifts the protection of the hosting settings
  either. ([D101](DECISIONLOG.md#d101))
- **A headless agent answers only your foreground sessions.** Sessions
  say what kind they are when they join the local bus (interactive,
  background, headless or run), and a request to a headless agent from
  anything but an interactive session or a background session the phone
  started is refused with the reason.
  ([D101](DECISIONLOG.md#d101))
