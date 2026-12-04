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
  started is refused with the reason. That holds for every
  `telchar --headless`, so a `telchar run` can no longer send one work.
  ([D101](DECISIONLOG.md#d101))
- **A headless agent's asks go to the session that sent the request.** A
  permission that would ask, or a question its model asks, is shown in
  that session as its usual prompt or carousel, saying which agent asks
  (on a phone with control of a background session too), and the answer
  goes back over the local bus. No answer in time
  (`remote.prompt_timeout`), the sender leaving or the agent stopping
  refuses, and the model is told why. Two new local bus message kinds,
  `ask` and `answer`, carry them; a model can't send them and `bus_wait`
  never returns them. See [Headless agents](docs/headless-agents.md#its-asks).
  ([D101](DECISIONLOG.md#d101))
- **A headless agent's grant "for this session" is its sender's.** A
  permission one session allows for the session (or "always") covers that
  session's later requests only; another session's identical request
  still asks it. ([D101](DECISIONLOG.md#d101))
- **A request to a headless agent can be called off.** A new
  `bus_cancel` tool (gated like `bus_send`) calls off a request the
  session sent, and stopping a turn (Esc or Ctrl-C) calls off that turn's
  unanswered requests to headless agents, listing them; earlier turns'
  go on. Either sends a new `cancel` message, which only the request's
  sender can send: the agent drops the request if it hasn't started it,
  or stops its turn where it is (nothing is undone) and withdraws an open
  ask, and answers nothing. A `bus_wait` timing out calls nothing off.
  ([D101](DECISIONLOG.md#d101))
- **`telchar --headless` takes `--auto`**, approving what no rule denies
  instead of asking the sender, as a `telchar headless` agent with asks
  `auto` does. ([D101](DECISIONLOG.md#d101))
