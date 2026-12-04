# tailbus

[tailbus](https://github.com/reka18/tailbus) carries messages between AI
agents on your tailnet. A tailbus **bridge** answers an agent's messages
by running a command once per message. Telchar can be that command in two
ways:

- **A headless agent**: every message gets a fresh `telchar run`, the
  way tailbus runs pi or Claude Code, with its own home, model and key.
- **A relay to a session you have open**: a Claude Code session sends to
  `reviewer@your-mac`, and the Telchar session you shared as `reviewer`
  does the work, with you watching, and answers.

`telchar bridge init NAME` sets up either one. The rest of this page is
what it does, and how to do the same [by hand](#by-hand).

Telchar can also be on tailbus itself, with no bridge:
[a session on tailbus](#a-session-on-tailbus-no-bridge).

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

When an agent working on a request your session sent (a headless
Telchar, or a tailbus bridge run) needs a permission or an answer, it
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

## Setting up a bridge: `telchar bridge init`

```sh
telchar bridge init coder
```

It asks, in the terminal:

1. **How it runs**: headless, or a relay to a session you shared with
   `/bus share NAME` (it asks for that name).
2. **The bridge's folder** (default `bridges/NAME` in Telchar's data
   folder, or `--dir DIR`): its `home`, `workspace` and `secrets`, each
   readable only by you. A folder that's already there is used only when
   you say so, and what's in it is kept, so running it again picks up
   where the last one left off.
3. For a headless bridge:
   - **Where the agent works**: a repository, or the bridge's own
     `workspace`. Your home folder and `/` are refused, as `telchar run`
     refuses them.
   - **A provider**, from the providers the bridge's home knows, with
     untested ones tagged as elsewhere.
     For [Bifrost](configuration.md#bifrost) it first asks for the
     gateway's URL, which goes in the bridge home's `telchar.json`
     (`providers.bifrost.settings.baseURL`); the virtual key then goes
     in `secrets` as `BIFROST_API_KEY`, and the models offered are the
     ones the gateway lists for that key, each with its own levels.
   - **A sign-in made for the bridge**: a key, pasted (it offers the
     provider's key page) or taken from an environment variable you name,
     and never shown; a Claude Code token for `claude-agent` (it runs
     `claude setup-token`, or takes a pasted one); or the provider's own
     OAuth, saved in the bridge home's auth store. A key or token goes in
     a file of its own under `secrets`, created 0600 and never through a
     symlink, which the bridge's `secrets` read. A key that's already
     there is kept unless you say otherwise. Logins that rest on files in
     your own home (Claude Code's own login, an AWS profile, Google's
     Application Default Credentials, the Azure CLI) aren't offered.
   - **A model**, newest first (type part of a name to narrow the list),
     then **an effort** from that model's own levels, or the provider's
     default. The levels become the bridge's `options.efforts`, so a
     request can name only one the model has.
4. **The owner**: who may send it messages, offered from tailbus's config.

Then it **tries the bridge exactly as tailbus will run it**: the same
program and arguments, in the same folder, with tailbus's cleared
environment (`HOME`, `PATH`, `TMPDIR`, a session database of its own)
and the secrets read from their files, and a test message on stdin. It
shows the answer, or why the run failed, with every secret taken out. A
relay's try sends a message to the shared session, so it asks first and
skips it unless you say yes.

Last, it prints the `[bridges.NAME]` table and asks whether to add it to
tailbus's config (`~/.config/tailbus/config.toml`, or where
`$TAILBUS_HOME` or `$XDG_CONFIG_HOME` puts it), and then whether to run
`tailbus bridge install NAME`. Nothing in that file changes without a
yes. A bridge of the same name that's already there is never changed:
replace it by hand. A config that's a symlink, or that isn't valid TOML,
is left alone too. Without a terminal, `bridge init` writes nothing.

The sign-in picker (`/login`, or `telchar auth login` in a terminal)
ends with **For a bridge or another home…**, which runs `bridge init`,
or one of the two logins below.

### Signing in for a bridge by hand

```sh
telchar auth login fireworks --home /Users/you/agent-home/home   # into that home's auth store
telchar auth login fireworks --to-file ~/.secrets/fireworks      # a key file for `secrets`
telchar auth login claude-agent --to-file ~/.secrets/claude      # a Claude Code token
```

`--home DIR` saves the login in that home's `auth.json`
(`DIR/.local/share/telchar`), where a run with `HOME=DIR` finds it, and
reads that home's config, not yours or a project's. The folder must
exist and can't be your own home. `--to-file PATH` writes the key, or for
`claude-agent` a Claude Code token, to `PATH` alone (0600), and prints the
`secrets` line that reads it, such as `FIREWORKS_API_KEY = "PATH"`. It
takes only a key or a token: an OAuth login, or a key that needs other
answers, goes in a home with `--home`. An existing file is replaced only
when you say so at a terminal; a symlink never is. Without a provider,
either flag opens the sign-in picker for that home or file.

## By hand

What `bridge init` sets up, done yourself. For a headless agent it writes
a short `kind = "telchar"` table, which takes its arguments, environment,
options and usage from tailbus's own defaults for Telchar; the full table
below spells out what those amount to.

`kind = "telchar"` needs tailbus 0.2.5 or later. Until then, `bridge init`
(which checks `tailbus --version`) writes the kind of Telchar's old name, <!-- REMOVE-IN-1.1 (D76) -->
`kind = "codesmith"`, beside `command` naming `telchar`: a table's own <!-- REMOVE-IN-1.1 (D76) -->
`command` overrides its kind's, so tailbus runs Telchar with the old <!-- REMOVE-IN-1.1 (D76) -->
defaults, and Telchar 1.0 reads their `CODESMITH_DB` as `TELCHAR_DB`. <!-- REMOVE-IN-1.1 (D76) -->
Change it to `kind = "telchar"` once your tailbus has it: Telchar 1.1
reads only the new names.

### A session you have open

1. In the Telchar session, share it:

   ```
   /bus share reviewer
   ```

2. Give tailbus a bridge that relays to it, in
   `~/.config/tailbus/config.toml`:

   ```toml
   [bridges.reviewer]
   owner = "you@example.com"
   command = "/opt/homebrew/bin/telchar"
   args = ["bus", "relay", "--to", "reviewer", "--from", "{SENDER}", "--id", "{ID}"]
   working_directory = "/Users/you/agent-home/workspace"
   home = "/Users/you/agent-home/home"
   path = "/opt/homebrew/bin:/usr/bin:/bin"
   timeout_secs = 3600
   ```

3. Start it: `tailbus bridge install reviewer`.

A message to `reviewer@your-mac` now goes through the relay to the session
on your screen. It shows as **⇄ Request from `helper@other-mac`**, runs
under that session's own permission rules, and asks you when a rule asks,
offering allow once or allow for this session (see
[permissions](bus.md#permissions)). Its answer is what the relay prints,
which tailbus sends back.

What the relay does:

- It reaches the bus through your user id, whatever `HOME` the bridge gives
  it, so the bridge's `home` stays separate from yours, as tailbus
  requires.
- `--id {ID}` makes a repeat of the same tailbus message (tailbus delivers
  at least once) get the first answer instead of running again.
- `--from {SENDER}` is the name the session sees the request from.
- `--timeout SECONDS` (default 3600) is how long it waits for the answer.
  Keep the bridge's `timeout_secs` at least as long.
- Progress notes the session sends go to the relay's stderr; tailbus
  bridges don't pass them on.

When the shared session isn't running, the relay refuses by default
("reviewer isn't running"). With `--offline run` it continues that session
in a headless `telchar run` instead, in its project folder and with the
config, keys and session store of the process that shared it. Nobody is
there to answer a permission prompt then, so anything a rule would ask about
is refused. Opening the session later shows the exchange.

tailbus copies a message's attachments into the bridge's run folder,
inside its store, and the message names them there. The shared session
isn't that run, so reading them asks and its sandboxed commands can't: the
store is [protected](#a-headless-agent) from the agent. Give a relay bridge
`attachments = "inline"`, which puts each text attachment's text in the
message.

Only sessions you shared can be reached, and `/bus unshare` closes one
again. A share outlives the session's process, so a closed session stays
reachable with `--offline run` until you unshare it.

### A headless agent

`telchar run` takes the message on stdin and prints its answer, which is
all a bridge needs. These options make it a good headless agent. `--effort`,
`--tools`, `--no-tools`, `--no-mcp` and `--usage-log` are new after 0.4.1,
and `bridge init`, `auth login --home` and `--to-file` after 0.5.1: check
yours with `telchar --version` and `telchar run --help`.

| Bridge setting | Telchar |
|---|---|
| Sessions kept apart (`{SESSION_DIR}`) | `TELCHAR_DB = "{SESSION_DIR}/telchar.db"` in the bridge's `env`: each run's sessions in its own database. |
| `session = "per-sender"`, `continue_args` | `["--continue"]`: continue the latest session in that database. |
| Model (`{MODEL}`) | `-m {MODEL}` |
| Effort (`effort_args`) | `["--effort", "{EFFORT}"]` |
| Tools (`tools_args`, `no_tools_args`) | `["--tools", "{TOOLS}"]`, and `["--no-tools", "--no-mcp"]` |
| MCP off (`no_mcp_args`) | `["--no-mcp"]` |
| The answer only (`args`) | `--output final`: stdout is the final answer, without the narration of the steps before it. tailbus's `telchar` kind passes it. |
| Usage (`[usage]`) | `--usage-log {SESSION_DIR}/usage.jsonl`: one JSON line per model step and tool call. |

```toml
[bridges.telchar]
owner = "you@example.com"
command = "/opt/homebrew/bin/telchar"
args = ["run", "--output", "final", "-m", "{MODEL}", "--usage-log", "{SESSION_DIR}/usage.jsonl"]
model = "anthropic/claude-sonnet-5-5"
working_directory = "/Users/you/agent-home/workspace"
home = "/Users/you/agent-home/home"
path = "/opt/homebrew/bin:/usr/bin:/bin"
session = "per-sender"
continue_args = ["--continue"]

[bridges.telchar.env]
TELCHAR_DB = "{SESSION_DIR}/telchar.db"

[bridges.telchar.secrets]
ANTHROPIC_API_KEY = "/Users/you/.secrets/anthropic"

[bridges.telchar.options]
tools = ["read", "grep", "glob", "shell", "edit", "write"]
tools_args = ["--tools", "{TOOLS}"]
no_tools_args = ["--no-tools", "--no-mcp"]
no_mcp_args = ["--no-mcp"]
efforts = ["low", "medium", "high", "max"]
effort_args = ["--effort", "{EFFORT}"]

[bridges.telchar.usage]
files = "**/usage.jsonl"
when = { type = "step" }
input = "input"
output = "output"
cache_read = "cache_read"
cache_write = "cache_write"
usd = "usd"
model = "model"
```

`--tools` offers only the tools named and denies every other one, MCP and
plugin tools included, past any rule in the bridge home's config. A run with
nobody at a terminal refuses whatever a rule would ask about, so give the
bridge home's `telchar.json` the rules the agent needs (`{"permissions":
[...]}`), or run with `--auto` to approve what no rule denies. The same goes
for a write the [sandbox](sandbox.md#when-the-sandbox-refuses-a-write)
refuses: without `--auto` the command isn't run again, and its output names
the folder to add to `sandbox.write` in the bridge home's config.

The bridge's `home` is Telchar's home for these runs: its config, keys and
sessions are the bridge's, not yours.

Give the bridge a `working_directory` that's a repository, or a folder of
its own. A run in your home folder or `/` is refused (nobody is there to
confirm it, and undo would have to snapshot all of it), even though the
bridge's `HOME` is another folder. A run in a folder outside any repository
prints a warning on stderr and goes ahead; `"repo_warning": false` in the
bridge home's `telchar.json` quiets it. A narrowed run (`--tools` or
`--no-tools`) never joins your [local bus](bus.md).

The agent can't read tailbus's own store (`~/.local/state/tailbus`, or
wherever `$TAILBUS_HOME` or `$XDG_STATE_HOME` puts it): it holds every
agent's messages, so its database, log, attachments and the other runs'
folders are [secret files](permissions.md#secret-files), and
[protected](sandbox.md#read) from the agent's commands. Reading them asks,
which a headless run refuses, unless it runs with `--auto`, which lets the
`read` tool through (the sandbox still refuses commands). The run's own
`TMPDIR` and the attachments its message names, which tailbus puts in that
folder, stay open to it. `tailbus` commands still reach the daemon through
its socket, but in the sandbox those that open the store's files
themselves fail: `tailbus call` printing a reply too long for a message
(tailbus keeps it as an attachment), `send` or `call` with `--attach` or a
message over 64 KiB, and reading the attachments that `inbox` or `recv`
name.

#### Attachments

tailbus copies a message's attachments into the run's `attachments`
folder and names them in the message's text. A file there is outside the
project, so the read tool asks before reading it, and a run with nobody
at a terminal refuses: the run is told about its brief and can't read
it. The fix is to hand the run each attachment with `-f PATH`, as
[`telchar run -f`](cli.md#telchar-run) takes a file: its text goes in the
message itself (an image, PDF or video is sent for the model to see), so
the run never has to read it. A file that can't be taken (missing, a
folder, a special file, over 20 MiB, or a
[secret file](permissions.md#secret-files)) stops the run with exit 1
and a message naming it, so the request fails rather than being done from
the message alone. Every agent is also told to stop when a brief or
attachment it was given can't be read.

tailbus 0.2.5 and later do this for you: the `telchar` kind passes each
attachment as `-f` with its copy's path (the kind's `attachment_args`,
`["-f", "{ATTACHMENT}"]`), and an
attachment over 20 MiB stays named in the message instead. On an older
tailbus, for text attachments, give the bridge

```toml
attachments = "inline"
```

which puts each text attachment's text in the message. One that isn't
text, or is over 8 MiB (tailbus's limit for inlining), is still named by
its path, and reading it is refused as above. Inlined text isn't checked
by Telchar: it's part of the message.

#### Signing in, the model and the effort

A run under a bridge sees none of your own sign-ins: only `HOME`, `PATH`,
`TMPDIR` and what the bridge's table sets. Give it a provider one of these
ways:

- **A key in `secrets`** (best): `FIREWORKS_API_KEY = "/Users/you/.secrets/fireworks"`
  reads the key from that file (yours, `chmod 600`) for each run and passes
  it as the provider's usual variable (`FIREWORKS_API_KEY`,
  `ANTHROPIC_API_KEY`, `MOONSHOT_API_KEY`, …). A new key needs no restart.
  `telchar auth login fireworks --to-file /Users/you/.secrets/fireworks`
  writes the file.
- **A key saved in the bridge's home**, once:
  `telchar auth login fireworks --home /Users/you/agent-home/home`. It
  goes in that home's `auth.json`, apart from yours.
- **Claude Code** (`claude-agent`): a `claude setup-token` token, in a
  file for `secrets` (`telchar auth login claude-agent --to-file PATH`,
  read as `CLAUDE_CODE_OAUTH_TOKEN`) or in the bridge's home
  (`--home DIR`), and `claude` on the bridge's `path`.

The model is `-m {MODEL}`: the bridge's `model`, or one a request picks from
`options.models` (anything else is refused before the run starts). Without
one, it's `"model"` in the bridge home's `telchar.json`. The effort is
`--effort {EFFORT}` from `options.efforts`, or fixed as the model's variant
(`provider/model#high`). A level the model doesn't have is refused before
any call; `telchar debug model PROVIDER/MODEL` lists its levels.

#### Trying it by hand

Run what the bridge will run, as it will run it, before installing the
bridge:

```sh
mkdir -p /tmp/bridge-home
# Not in your home folder: a run there with no terminal is refused.
cd /tmp/bridge-home
# Read the key before HOME changes: on the same line, `~` would already be
# the new HOME.
KEY=$(cat /Users/you/.secrets/fireworks)
echo "say hi" | HOME=/tmp/bridge-home FIREWORKS_API_KEY="$KEY" \
  telchar run --output final -m fireworks/accounts/fireworks/models/MODEL --effort high
```

With a Telchar from before `--effort`, put the effort in the model
instead, quoted so the shell leaves the `#` alone:
`-m 'fireworks/accounts/fireworks/models/MODEL#high'`.

It should print the model's answer and nothing else on stdout. An error
about a missing key means the bridge needs one of the sign-ins above; an
unknown model or effort is reported before anything is sent.

#### Auditing a run

A headless bridge run keeps its sessions in the database its
`TELCHAR_DB` names. With `{SESSION_DIR}/telchar.db`, that's in the
folder tailbus gives the run, not in the bridge home's data folder and not
in yours. Each `usage.jsonl` line has the run's `session` id (see
[the run's session id](cli.md#telchar-run)). To read the run, point
`TELCHAR_DB` at that file for just those commands, so your own sessions
stay where they are:

```sh
DB=/path/to/the/run/folder/telchar.db
TELCHAR_DB=$DB telchar debug paths                    # its db line: the path, "set by TELCHAR_DB"
TELCHAR_DB=$DB telchar session list --all --children  # the run's sessions, subagents under theirs
TELCHAR_DB=$DB telchar session export ses_01J... > run.json
```

The run copies its write-ahead log into `telchar.db` when it ends, so
the file alone can be copied elsewhere and read there. Reading never
creates a database: pointed at the wrong place, `session list` says
there's no session database at that path, rather than "No sessions."
