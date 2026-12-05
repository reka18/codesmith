# Telchar user guide

New here? Start with [Getting started](getting-started.md).

## Using Telchar

- [Getting started](getting-started.md): install, choose a model, first
  session.
- [The interactive UI](interactive-ui.md): keys, slash commands, pickers,
  `@` mentions, attachments, dialogs.
- [Command line](cli.md): every subcommand and flag.
- [Running headless](headless.md): Telchar with nobody to answer it (CI,
  cron, scripts): its own home and config, signing
  commits, folders, the step limit, secrets, exit codes, and a checklist.
- [Headless agents](headless-agents.md): agents of your own that run at
  login and work for your foreground sessions over the local bus, set up
  with `telchar headless`, its wizard and dashboard (D101).
- [Sessions](sessions.md): continuing, undo and redo, export and import,
  compaction, statistics, worktrees.
- [Tools](tools.md): what the agent can do, including images and PDFs.

## Configuring it

- [Configuration](configuration.md): files and precedence, every key,
  providers and models (options and variants), instructions, environment
  variables.
- [Permissions](permissions.md): the rule model, shell checks, paths outside
  the project, defaults per agent and saved approvals.
- [Sandbox](sandbox.md): the operating-system sandbox under the agent's shell
  commands, its settings, and what to do when it refuses something.
- [Agents and subagents](agents-and-subagents.md): built-in agents, your own
  agents, delegation.
- [Skills and commands](skills-and-commands.md): reusable instructions and
  prompt templates.
- [Language servers and formatters](language-servers-and-formatters.md).

## Extending and integrating

- [MCP servers](mcp.md): tools, Code Mode, OAuth, resources, prompts, events.
- [Code review](code-review.md): `/calibrate` and `/review`.
- [Automations](automations.md): scheduled and event-driven runs.
- [The local bus](bus.md): sessions on one machine asking each other for
  help.
- [tailbus](tailbus.md): a Telchar session on tailbus, reached by other
  agents on your tailnet (`tailbus @NAME telchar`), and `telchar run` for
  another agent's work.
- [Background sessions](background-sessions.md): sessions that keep
  running with no terminal open, `telchar configure` and `telchar attach`.
- [Remote access](remote.md): pairing a phone with a session (in
  development), and its [protocol](remote-protocol.md).
- [Editors (ACP)](editors-acp.md): Zed and other ACP clients.
- [Local server](local-server.md): the HTTP API.
- [Plugins](plugins.md): native Rust plugins.

## When something goes wrong

- [Troubleshooting](troubleshooting.md).

## For maintainers

- [Releasing](../RELEASING.md).
- [Provider protocol tests](../crates/telchar-ai/PARITY.md).
