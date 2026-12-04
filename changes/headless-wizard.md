- **`telchar headless`: a dashboard and a wizard for headless agents.**
  `telchar headless` lists this machine's agents (whether each runs, its
  model, its folder and how it signs) and starts, stops, changes or
  removes them (its service, and its folder only when asked), with a
  view of each one's log. `telchar headless NAME`, or no agents yet,
  opens the wizard: name, repository, provider and sign-in (a key pasted
  or from a variable, a Claude Code token, Bifrost's URL and key, or
  OAuth, into the agent's own auth store), model and effort, agent and
  mode, what it may do without asking (with deny rules offered, and the
  MCP servers and skills it gets, their secrets copied only when asked),
  and git identity and signing. Nothing is written until the review,
  which shows the files and the command its service runs; saving
  installs and starts the service and sends the agent a test request. It
  needs a terminal, and exits with status 2 without one. See
  [Setting one up](docs/headless-agents.md#setting-one-up-telchar-headless).
  ([D101](DECISIONLOG.md#d101))
- **A headless agent can sign with a key of its own.** The wizard makes a
  new signing subkey of your key in your GPG home (your pinentry asks),
  or imports a key file, and moves only that key into the agent's GPG
  home without a passphrase, after a signed test commit with no terminal
  shows it works. The default is still no key: it commits unsigned and
  you sign. ([D101](DECISIONLOG.md#d101))
