- **Claude Code runs its own tools on the Claude Code provider.** Its
  built-in tools, your plugins, skills, hooks, MCP servers, subagents,
  slash commands, CLAUDE.md files and permission rules work as in its own
  terminal. Where it would ask you, Telchar shows the request in its
  permission dialog (terminal, phone, or headless as an ask to the
  request's sender), and its questions as Telchar's questions; its tool
  calls show as tool rows and are kept in the history. Telchar checks
  only that no call changes the host's files, with a hook Claude Code
  runs before any rule; a Claude Code that doesn't confirm the hook gets
  Telchar's tools, with a notice. Claude Code reads its own CLAUDE.md
  files, so Telchar doesn't add them a second time. `"settings":
  {"tools": "telchar"}` on the `claude-agent` provider keeps Telchar's
  tools. See
  [Claude Agent](docs/configuration.md#claude-agent-your-claude-code-login)
  and [permissions](docs/permissions.md#claude-codes-own-tools).
  ([D96](DECISIONLOG.md#d96))
