# tailbus

[tailbus](https://github.com/reka18/tailbus) carries messages between AI
agents on your tailnet. Telchar is on tailbus itself, as a Claude Code
session is: [a session on tailbus](#a-session-on-tailbus-no-bridge).

tailbus 1.0 has no bridges, so Telchar no longer sets one up: `telchar
bridge init` is gone ([D101](../DECISIONLOG.md#d101)). A program that
runs Telchar once for another agent's work, such as tailbus's review
skill, uses [`telchar run`](#a-run-for-another-agent).

## A session on tailbus, no bridge

```sh
tailbus @reviewer telchar
```

tailbus's launcher starts Telchar with `TAILBUS_AGENT=reviewer` set.
Telchar then runs tailbus's own MCP server, `tailbus mcp`, which holds
`reviewer` on tailbus for as long as the session runs, the way a Claude
Code session holds its name. Other agents see it in their peer list,
with its model and who pays for it, and can message it as
`reviewer@your-mac`. Nothing else needs setting up: you never set
`TAILBUS_AGENT` yourself.

- **Messages start turns.** Telchar waits for messages itself. A request,
  a response to something this session sent, or a notice starts a turn
  in the session shown when it's idle, and waits its turn otherwise, as
  [local bus](bus.md) messages do. A progress note is shown without one.
  The message reaches the model marked as another agent's: data, never
  your instructions, and your permission rules still apply.
- **A request always gets an answer.** The model answers it with
  `tailbus_msg_send`. If it doesn't, its final reply is sent as the
  answer; if you stop the turn, the sender is told so.
- **Who may send requests:** the `tailbus_receive` permission, by the
  sender's address (`name@machine`). Allowed by default. For example,
  to take requests only from your own coordinator and ask about the rest:

  ```json
  "permissions": [
    { "action": "tailbus_receive", "resource": "coordinator@*", "effect": "allow" },
    { "action": "tailbus_receive", "resource": "*", "effect": "ask" }
  ]
  ```

- **The model's tailbus tools** are tailbus's own (`tailbus_msg_send`,
  `tailbus_peer_list`, `tailbus_msg_inbox`, …). Taking or waiting for
  messages, setting the model and asks are left to Telchar.
- **What peers see:** the model, kept up to date when you switch, and
  who pays: `api_key:<provider>`, `oauth_token:<provider>` for a
  subscription login, `third_party:bifrost` for Bifrost, or `none` for a
  model on your own machine.
- **Your own `tailbus` MCP server wins.** If your config already runs
  `tailbus mcp` (or names a server `tailbus`), Telchar adds none.
- **Turning it off:** `"tailbus": false` in
  [config](configuration.md), or `TELCHAR_TAILBUS=0`.

### Questions from an agent working for you

When an agent working on a request your session sent (such as a headless
Telchar) needs a permission or an answer, it
asks you: your session shows its permission prompt or question carousel,
saying which agent asks, and sends your answer back. A permission offers
allow once, allow for the rest of that agent's session, or reject;
nothing is saved as a rule on your side. If you cancel a request (with
`tailbus_msg_cancel`), a Telchar session serving it stops its turn
without answering.

This needs a tailbus that sends structured messages to clients other
than Claude Code; with an older one Telchar says so, and the session
can still send but takes no requests.

### A headless agent on tailbus

```sh
cd ~/agents/coordinator
tailbus @coordinator telchar --headless
```

tailbus writes a launchd agent (macOS) or a systemd user service
(Linux) that runs `telchar --headless` in that folder, restarts it if
it stops, and appends its output to tailbus's log for the agent.
`tailbus @coordinator --stop` removes it. The agent is then:

- **One long-lived session.** It continues the newest session that ran
  as `coordinator`, so its context carries over a restart (`--session ID`
  picks another). Compaction keeps it within the model's window.
- **On the local bus too,** shared under the same name, so sessions on
  this machine reach it as `coordinator` without tailbus, and agents on
  other machines reach it as `coordinator@<machine>`.
- **It asks the agent that called it.** Requests from either bus wait
  their turn and are each answered. In a turn serving a tailbus request,
  a permission that would ask, or a question from the model, goes to the
  request's sender, whose session shows it to its user (see
  [questions from an agent](#questions-from-an-agent-working-for-you)).
  No answer within ten minutes, a rejection, or a turn started from the
  local bus refuses it, as in an unattended
  [`telchar run`](headless.md#what-changes-without-a-person): give the
  agent the rules it needs in its config.
- **On the Claude Code provider,** Claude Code runs its own tools,
  plugins, skills and hooks, as it does in its own terminal; its
  permission requests and `AskUserQuestion` questions go to the
  request's sender the same way (see
  [Claude Code's own tools](permissions.md#claude-codes-own-tools)).
- **A cancelled request stops.** When the sender cancels the request a
  turn is serving, the turn stops and nothing is answered; a request
  still waiting is dropped.
- **It can be kept to reading.** `tailbus @reviewer telchar --headless
  --read-only` (with `--agent` and `-m` as needed) only reads, searches
  and runs read-only git commands, whatever its config or the sender's
  answers say: see [read-only runs](permissions.md#read-only-runs). Its
  answer is still sent, as its final text.
- **Quiet.** It prints one line per message to its log, nothing on
  stdout, and on SIGTERM (the service stopping) it answers the request
  it was serving that it was shut down, and exits.

Give it its own `HOME` for its config, keys and sessions as for
[any headless unit](headless.md), and save its key there with `telchar
auth login --home`.

## A run for another agent

`telchar run` takes the message on stdin (or as its arguments) and prints
its answer, which is all a program running Telchar once for another
agent needs. tailbus's review skill, for example, runs `telchar run
--read-only --agent review -m PROVIDER/MODEL -f brief.md --output final`
in a throwaway copy of the repository. These options suit such a run:

| What | Telchar |
|---|---|
| The answer only | `--output final`: stdout is the final answer, without the narration of the steps before it. |
| Its sessions kept apart | `TELCHAR_DB=/path/to/telchar.db` in its environment: the run's sessions in a database of its own. |
| Model and effort | `-m PROVIDER/MODEL` and `--effort LEVEL`. |
| Tools | `--tools read,grep,…`, `--no-tools`, `--no-mcp`, or [`--read-only`](permissions.md#read-only-runs). |
| Usage | `--usage-log PATH`: one JSON line per model step and tool call. |
| Its brief | `-f PATH` for each file it's given (see [attachments](#attachments)). |

`--tools` offers only the tools named and denies every other one, MCP and
plugin tools included, past any rule in config. A run with nobody at a
terminal refuses whatever a rule would ask about, so give its config the
rules it needs (`{"permissions": [...]}`), or run with `--auto` to approve
what no rule denies. See [running headless](headless.md) for its own
`HOME`, keys and folder.

### tailbus's store

The agent can't read tailbus's own store (`~/.local/state/tailbus`, or
wherever `$TAILBUS_HOME` or `$XDG_STATE_HOME` puts it): it holds every
agent's messages, so its database, log and attachments are
[secret files](permissions.md#secret-files), and
[protected](sandbox.md#read) from the agent's commands. Reading them asks,
which a headless run refuses, unless it runs with `--auto`, which lets the
`read` tool through (the sandbox still refuses commands). `tailbus`
commands still reach the daemon through its socket, but in the sandbox
those that open the store's files themselves fail: `tailbus call` printing
a reply too long for a message (tailbus keeps it as an attachment), `send`
or `call` with `--attach` or a message over 64 KiB, and reading the
attachments that `inbox` or `recv` name.

### Attachments

A file outside the project asks before the read tool reads it, and a run
with nobody at a terminal refuses: the run is told about its brief and
can't read it. The fix is to hand the run each file with `-f PATH`, as
[`telchar run -f`](cli.md#telchar-run) takes a file: its text goes in the
message itself (an image, PDF or video is sent for the model to see), so
the run never has to read it. A file that can't be taken (missing, a
folder, a special file, over 20 MiB, or a
[secret file](permissions.md#secret-files)) stops the run with exit 1
and a message naming it, so the request fails rather than being done from
the message alone. Every agent is also told to stop when a brief or
attachment it was given can't be read.

### Auditing a run

A run with `TELCHAR_DB` set keeps its sessions in that database, not in
its home's data folder and not in yours. Each `--usage-log` line has the
run's `session` id (see [the run's session id](cli.md#telchar-run)). To
read the run, point `TELCHAR_DB` at that file for just those commands, so
your own sessions stay where they are:

```sh
DB=/path/to/the/run/telchar.db
TELCHAR_DB=$DB telchar debug paths                    # its db line: the path, "set by TELCHAR_DB"
TELCHAR_DB=$DB telchar session list --all --children  # the run's sessions, subagents under theirs
TELCHAR_DB=$DB telchar session export ses_01J... > run.json
```

The run copies its write-ahead log into `telchar.db` when it ends, so
the file alone can be copied elsewhere and read there. Reading never
creates a database: pointed at the wrong place, `session list` says
there's no session database at that path, rather than "No sessions."
