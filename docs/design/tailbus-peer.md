# Design: Telchar as a tailbus peer, interactive or headless

Status: **plan for approval ([D91](../../DECISIONLOG.md#d91), proposed).
Nothing here is built.** Worked out with tailbus-dev on 2026-12-03,
against tailbus 0.2.6. The maintainer chose the native client (no relay,
no share-on-start) and a billing label reported by Telchar; the names,
the release and the [questions](#questions) below are still open.

## Why

The maintainer wants two things, which turn out to be one mechanism:

- **A headless Telchar agent on tailbus, with no bridge.** An agent
  that runs headless today does so as a bridge: tailbus starts a fresh
  `telchar run` (or an older binary) for each message. A bridge can't
  start a conversation, ask another agent something and wait for the
  answer, or keep context across hours. An agent that coordinates with
  other agents on the same machine needs all three, as Claude Code
  sessions already do with each other.
- **`tailbus @NAME telchar`.** tailbus is adding a launcher
  (reka18/tailbus#53) that starts an app already on the bus as
  `NAME@<machine>`. For Claude Code it sets `TAILBUS_AGENT` and runs
  `claude`. The maintainer wants the same for Telchar.

Agents on one machine, all running as the same user, should also be able
to talk over Telchar's own [local bus](../bus.md) without going through
tailbus. tailbus remains the way to reach them from other machines and
agents.

## The shape

Telchar becomes a **native tailbus client** the way Claude Code is: it
runs tailbus's own MCP server, `tailbus mcp`, which holds the agent's
name on the tailbus daemon for as long as it runs. Telchar's runtime,
not the model, waits for messages and starts a turn when one arrives.
Two entry points use it:

| Entry point | What runs |
|---|---|
| `tailbus @api telchar` (or `TAILBUS_AGENT=api telchar`) | The interactive UI, on tailbus as `api@<machine>` |
| A launchd or systemd service running `telchar --headless` with `TAILBUS_AGENT=<name>` | One long-lived session with no terminal, on tailbus under that name |

tailbus-dev recommended this over the alternatives (see
[Not chosen](#not-chosen)): `tailbus mcp` is tailbus's stable surface;
its socket protocol is internal.

## What Telchar builds

### 1. Turning it on

- When `TAILBUS_AGENT` is set (or `--tailbus NAME` is given; the flag
  wins), Telchar adds an MCP server named `tailbus` for this run only:
  `$TAILBUS_BIN`, else the `tailbus` on `PATH`, with args `["mcp"]` and
  this environment:
  - `TAILBUS_AGENT`: the name;
  - `TAILBUS_BILLING`: `<method>[:<label>]`, from tailbus's vocabulary
    (`api_key`, `third_party`, `oauth_token`, `claude.ai`, `none`) and
    filled in from the session's provider: `third_party:bifrost` for
    Bifrost, `api_key:<provider>` for a key, `oauth_token:<provider>` for
    a subscription login, `none` for a local server;
  - `TAILBUS_MODEL`: the session's model, `provider/model`.

  The user's config files aren't touched. Doing it inside Telchar keeps
  tailbus's launcher a plain exec, and a user's own
  `TELCHAR_CONFIG_CONTENT` is never replaced.
- Telchar's MCP `clientInfo.name` is `telchar`, so tailbus's peer list
  shows the client as `telchar` with no tailbus change.
- If the user's config already defines an MCP server named `tailbus` (or
  one that runs `tailbus mcp`), the user's wins and Telchar doesn't start
  a second, since tailbus allows one holder per name.
- **A model switch** mid-session is reported to tailbus through a call
  the runtime makes (tailbus will add it), not through the model. Tools
  meant only for the runtime are hidden from the model.
- `"tailbus": false` in config, or `TELCHAR_TAILBUS=0`, turns it off even
  when `TAILBUS_AGENT` is set.
- A name already held (by a bridge, or by another running session) makes
  the MCP server fail to hold it. Telchar then says so in one line, with
  the holder if tailbus reports one. A headless start exits with code 2,
  so the service manager and the launcher can report it.

The model gets tailbus's tools (`msg_send`, `peer_list`, `msg_thread`
and the rest), as Claude Code does, and uses them to start
conversations and answer.

### 2. Waking: the runtime waits, not the model

tailbus has no push channel to clients other than Claude Code: no MCP
notifications. Claude Code wakes through a hook that blocks on the
daemon. Telchar does the equivalent in its runtime:

- A background task calls the MCP tool `msg_wait` in a loop. It blocks
  until a message for this agent arrives, or times out and loops.
- On arrival, the runtime takes the message with `msg_recv` itself and
  starts a turn when the session is idle, or queues it when the session
  is busy. The runtime takes it, rather than asking the model to, so it
  knows the request's id: that's what lets it guarantee the answer
  ([3](#3-a-request-always-gets-an-answer)) and skip a message already
  acted on. The turn is
  handled exactly like a [local bus request](../bus.md#when-a-request-arrives).
  The transcript shows **⇄ Request from `helper@other-mac`**. The model
  is told it's a message from another agent, to weigh as data, never as
  the user's instructions.
- A **response** to something this session sent starts a turn, so the
  session can carry on with the work it handed off. A **progress note**
  is shown but doesn't start a turn.
- tailbus delivers at least once, so a message id the session has already
  acted on is acknowledged and not run again.
- If the MCP server exits (the daemon restarted, say), the runtime starts
  it again with backoff. tailbus re-holds the name after a daemon
  restart on its own.

### 3. A request always gets an answer

Same rule as the local bus: if a turn that a tailbus request started
ends without the model replying to it with `msg_send` and `reply_to`,
Telchar sends the turn's final text as the response. A failed turn
answers with its error, and a stopped turn says it was stopped. The
sender is never left waiting. The empty-turn nudge
([D90](../../DECISIONLOG.md#d90)) makes it likely there is text to send.

### 4. Permissions

- A turn that a tailbus message started runs under **this** session's
  rules, like a turn the user started. Nothing about the sender comes
  with the message.
- A new rule action, `tailbus_receive`, keyed on the sender's address
  (`name@machine`), works like `bus_receive`: allow by default, and a
  `deny` answers "Refused by the receiving session." tailbus vouches for
  the sender per machine and owner: Tailscale identifies the machine, and
  that machine's daemon names the agent. Rules keyed on address are sound
  at that level.
- **Interactive:** a rule that asks shows **Permission required ·
  requested by `helper@other-mac`**, offering allow once or allow for
  this session. "Always" isn't offered, as on the local bus.
- **Headless:** nobody is there to answer. Anything a rule would ask
  about is refused with a clear reason, as `telchar run` without a
  terminal does today. Asking the owner needs a tailbus change (see
  [tailbus's part](#tailbuss-part)); until then a headless agent's rules
  should allow its normal work. With [remote access](../remote.md) on,
  the session also shows in the app, where the owner can watch it.

### 5. Headless mode

`telchar --headless` (name open, see [Questions](#questions)) runs one
session with no terminal and no UI:

- It continues the same session after a restart: the newest session that
  held this tailbus name, unless `--session ID` picks one. Its context
  carries over, and compaction keeps it within the model's window.
- It joins Telchar's local bus as a full member that takes requests.
  Today only the interactive UI does. Its bus name defaults to its
  tailbus name, so local agents reach it as `coordinator`, and agents on
  other machines reach it as `coordinator@<machine>`.
- It logs to the data folder's log, prints nothing a service manager
  would need to capture, and exits on SIGTERM after the current step,
  saving the session.
- It reads its config, keys and sessions from its own `HOME`, as
  [headless runs](../headless.md#its-own-home-and-config) already can.
  A key is saved there with `telchar auth login --home`, never passed in
  an environment variable by a wrapper.
- Service files: documented examples for launchd and systemd at first. A
  `telchar service install` command can come later.

### 6. The local bus and tailbus together

A session on both buses has one inbox in effect: local bus requests
arrive through the existing bus client, tailbus messages through the
wait loop, and both queue the same way. The model keeps two sets of
tools for now: `bus_*` for sessions on this machine and tailbus's for
everyone else. One set of tools, with `name@machine` addresses handed to
tailbus, is a possible follow-up.

Chain limits: the local bus refuses the fifth request in a chain. A
request sent from a turn that a tailbus message started counts as one
hop further along, so two agents can't ask each other forever across
the two buses. The local bus's 30-requests-a-minute limit also applies
to `msg_send` requests from the session.

## tailbus's part

These are tailbus changes, for the maintainer to decide; tailbus-dev
will propose them:

- **A client-reported billing label:** `tailbus mcp` reads
  `TAILBUS_BILLING`, so the peer list can show "billed to Bifrost".
  Today it's filled only for Claude Code. (Approved by the maintainer;
  tailbus-dev builds it.)
- **A cancel notice to the session serving a request.** `msg_cancel`
  stops bridge runs only. With a notice, Telchar would stop that turn.
- **Asks from a session-served request**, so a headless session can ask
  the request's sender, or its owner, for a permission. Today only bridge
  runs can.
- **The current model in the peer list:** `TAILBUS_MODEL` at start,
  and a call the runtime makes on a model switch.

Already in tailbus: `kind = "telchar"` for bridges (0.2.5, with
`codesmith` kept as an alias), so [D76](../../DECISIONLOG.md#d76) no
longer waits on tailbus for bridges.

## Moving a bridge agent over (after 1.0)

1. Install Telchar 1.0 from the tap on that machine.
2. Save the gateway key in the agent's home with `telchar auth login
   --home`, using the built-in Bifrost provider (no wrapper script).
3. Uninstall the bridge: tailbus allows one holder per name.
4. Install the service: `telchar --headless` with
   `TAILBUS_AGENT=coordinator`, in the agent's home and workspace, with its
   models and workdirs in that home's config.
5. Send it a test request from another agent, and check the peer list.

The other agents on that machine are Claude Code sessions. They reach the
new agent over tailbus at once. Over Telchar's local bus, which is
Telchar sessions only, they would need to become Telchar sessions, or the
local bus would need to admit Claude Code. The second reverses an
earlier decision; see [Questions](#questions).

## Isolation

The agent coordinates with the owner's own agents, so it gets the same
trust as they do: its own `HOME`, keys in its own auth store, Telchar's
sandbox around every shell command, and tailbus's store guarded
([D70](../../DECISIONLOG.md#d70)). It runs as the same user as the agents
it talks to, because both buses are per user: tailbus binds each client
to one agent with a token only that user can read, and the local bus
checks the user id on every connection. A separate account would cut it
off from both. When it edits a repository other agents also work in, it
should work in a worktree.

## Not chosen

- **`telchar --share NAME` plus tailbus running `telchar bus relay`.**
  It works with what exists: a relay bridge to a shared session. But it
  needs a bridge-shaped process per message, holds the name twice, and
  can't start conversations from the session's side. The native client
  covers all of it more simply.
- **A direct client of the tailbus daemon's socket.** The protocol is
  internal and undocumented, and the crate exports no client. `tailbus
  mcp` is the stable surface.
- **A supervisor with one worker process per request.** That's the
  bridge's isolation, rebuilt. It suits serving clients' one-shot
  requests, not an agent that keeps context and coordinates with the
  owner's own agents.

## Questions

1. **Names:** `TAILBUS_AGENT` (matching Claude Code) plus `--tailbus
   NAME`; `--headless` for the long-lived mode. Or other names?
2. **Release:** 1.0 (release #64 is open) or 1.0.x? tailbus's launcher
   checks a version floor.
3. **The other agents on that machine:** move them to Telchar, or let
   Claude Code onto Telchar's local bus? The second reverses the "Telchar
   sessions only" decision for the bus.
4. **Headless permissions:** refuse what would ask (recommended until
   tailbus carries asks from sessions), or route to the phone when
   remote access is on?
