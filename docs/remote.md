# Remote access from a phone

> **In development.** This is being built and is not in a release yet. It
> ships in a later release. What this page
> describes is what's built so far: pairing a phone, managing paired
> devices, and watching and driving sessions from the phone. Remote
> terminals and push notifications come next.

Remote access lets you pair a phone with Telchar by scanning a QR code.
Skeptic Dog's Telchar app is the first client; the
[protocol](remote-protocol.md) is public, so anyone can write another.

- [Before you start](#before-you-start)
- [Pairing a phone](#pairing-a-phone)
- [The confirmation](#the-confirmation)
- [Devices and revoking](#devices-and-revoking)
- [The gateway](#the-gateway)
- [Settings](#settings)
- [What a phone can and can't do yet](#what-a-phone-can-and-cant-do-yet)
- [Security](#security)
- [Building without it](#building-without-it)

## Before you start

Nothing about remote access touches the network until you opt in. No
socket opens and no relay is contacted until you run `/mobile`,
`telchar remote pair` or `telchar remote start`, or set
`"remote": {"enabled": true}` yourself. Those first three set it for you,
and say so.

Pairing a phone is like handing it your keyboard: a phone with control of a
session will be able to do nearly anything you can do in it. Pair only
phones you hold, and compare the check code every time.

## Pairing a phone

In a session, type `/mobile`. Or, from a shell:

```sh
telchar remote pair --session SESSION_ID
```

Telchar starts its gateway if it isn't running, waits up to five seconds
for its relay, and shows:

- a QR code to scan with the app;
- this machine's name, the session, and the relay;
- the `telchar://pair?…` link as text, for a phone that can't scan;
- a countdown. The code in the QR lasts three minutes, then a new one
  shows, until you close the dialog with `q` or Esc. `c` copies the link,
  where your terminal allows it.

In iTerm2, WezTerm, kitty and Ghostty the QR code is an image, 24 columns
wide and about 12 rows high. Everywhere else it's drawn with text, about
65 columns by 33 lines, so make the window that big: inside tmux, screen,
zellij or an editor's terminal (Neovim, Vim, Emacs), which don't pass
images through well; in Apple's Terminal; in a window narrower than 24
columns; and in any terminal Telchar doesn't recognise from its `TERM` and
`TERM_PROGRAM` variables ([D78](../DECISIONLOG.md#d78)). Over ssh, kitty
and Ghostty still get an image, because `TERM` crosses ssh, while iTerm2
and WezTerm get text, because `TERM_PROGRAM` doesn't.

| Command | Offers the phone |
|---|---|
| `/mobile` | Control of this session. |
| `/mobile all` | Every session on this machine, now and future. |
| `telchar remote pair --session ID` | Control of that session. |
| `telchar remote pair --all` | Every session on this machine. |
| `telchar remote pair` | Nothing yet: the phone is paired, and you grant it sessions later. |

There's no watch-only pairing: a paired phone controls the sessions it's
granted ([D62](../DECISIONLOG.md#d62)). `/mobile watch` and
`telchar remote pair --watch` say so and do nothing.

Each code works once. Opening `/mobile` somewhere else replaces the code
showing here: one pairing dialog runs at a time.

## The confirmation

When the phone scans the code, the terminal asks:

```
Allow "My iPhone" (ios, f8820d751e) to control "fix-the-login-page"?
Check code on the phone: 779 852 318 371
[y] yes   [a] all sessions on this machine   [n] no
(1:29 left) Answer:
```

The phone shows the same 12-digit check code. **Compare them before you
answer.** If they differ, the phone asking isn't the one in your hand:
answer `n`.

- `y` or `yes`, then Enter, gives the phone control of the session.
- `a` gives it every session on this machine, now and future, and asks
  again: you must type `all`.
- `n`, Enter alone, Esc, anything else (`w` included: it was "watch
  only" in development builds), or no answer within 90 seconds refuses.

Keys pressed in the moment the question appears are ignored, so a key
meant for something else can't answer it. A phone that's already paired is
marked `(paired device)` and gets only the new grant.

The answer is read from your terminal itself, never from piped input: a
`y` piped into `telchar remote pair`, or a run with no terminal (as the
agent's own commands are), refuses before anything starts.

## Devices and revoking

```sh
telchar remote devices          # paired devices and their grants
telchar remote devices --all    # revoked ones too
telchar remote revoke DEVICE    # its id, a prefix of it, or its name
```

In a session, `/mobile devices` and `/mobile revoke DEVICE` do the same.
Revoking a device unpairs it and closes its connections at once. To use it
again, pair it again.

## The gateway

The gateway, `telchar __remoted`, is the part a phone connects to. It's
the same program as Telchar, one per user on each machine. It runs while
a device is paired and `remote.enabled` is on, or while a pairing dialog is
open, and stops a minute after there's nothing to do.

| Command | |
|---|---|
| `telchar remote start` | Starts the gateway (and turns `remote.enabled` on). |
| `telchar remote stop` | Stops it. |
| `telchar remote status [--json]` | Whether it's running, its relay, its direct addresses and connections, and how many devices are paired. |
| `telchar remote id` | This machine's node id (it makes the machine key the first time). |

`/mobile status`, `/mobile id` and `/mobile stop` do the same in a session.

The gateway opens no listening TCP port. A phone reaches it by its node id,
through a relay or straight over your network or tailnet. When Telchar is
upgraded, the new version's gateway takes over from the old one.

## Settings

Remote access is set only in your own global config
(`~/.config/telchar/telchar.json`). A `remote` key anywhere else (a
per-repo file in `projects/`, `$TELCHAR_CONFIG`,
`$TELCHAR_CONFIG_CONTENT`) is ignored, and `telchar debug config` warns
about it, so a project can never turn remote access on or change its
relay.

```jsonc
"remote": {
  "enabled": false,       // set by /mobile, `telchar remote pair` and `start`
  "relay": "default",     // "default", a relay URL of your own, or "none"
  "prompt_timeout": "30m" // how long a prompt a phone may answer waits; 0 for ever
}
```

| Key | Default | |
|---|---|---|
| `enabled` | `false` | The gateway runs only while this is on. Turning it off stops a running gateway within a few seconds. |
| `relay` | `"default"` | `"default"` is Skeptic Dog's relays (`relay-us.codesmith.skepticdogsoftware.com`; more regions to come). n0's public relays are never used by default. A URL (`https://…`) uses that one relay. `"none"` uses direct addresses only: your LAN and tailnet. |

| `prompt_timeout` | `"30m"` | In a session a phone has control of, how long a permission request or question waits for an answer from anywhere before it's refused (`"90s"`, `"2h"`, …; `0` waits for ever). In `telchar serve`, it replaces the 30-second refusal of prompts no client sees. |

A wrong value is an error, not a fallback, so a typo can't send traffic
somewhere you didn't mean.

The design's other settings (`notify`, `push_endpoint`, `terminal`,
`terminal_unlock`) come with the features they control.

## What a phone can and can't do yet

**It can follow sessions.** A paired phone sees the sessions it has a grant for
(this one, or every one with `/mobile all`) and follows them live: your
prompts, as you type them in the terminal, the model's answer as it
streams, each tool call and its output, permission requests and questions
and how they were answered, and when a turn ends. If the phone loses its
connection in the middle of a turn, it picks up where it left off, with
nothing missing or twice.

A session you have open in Telchar (the TUI, `telchar serve`, or an
editor over ACP) shows live. One that's open nowhere shows as closed: the
phone can read its history but nothing new happens in it. The phone sees
it come alive when you open it again.

**It can drive them.** A grant is control of the session: there's no
watch-only grant. In a session that's open somewhere, the phone can:

- **Send a message,** which runs in the session as if you'd typed it
  there, with the same agent, permission rules and sandbox. The terminal
  shows it as `📱 From <phone's name>`. While a turn runs, the phone has to
  wait for it to end; nothing is queued.
- **Run slash commands:** your custom commands, MCP servers' prompts,
  `/review` and the other native commands, and `/compact`. A command that
  runs shell commands to fill in its prompt asks for them as usual. The
  terminal's own commands (`/exit`, `/sessions`, `/mobile` and the rest)
  never run from a phone: that text goes to the model as a message.
- **Stop the running turn,** as Esc does.
- **Answer permission requests and questions.** They show on the terminal
  and the phone at once, and the first answer wins. When the phone
  answers first, the terminal's dialog closes and says so; keys pressed in
  the 300 ms after a dialog appears or closes are ignored, so a key meant
  for one never answers the next. A phone answers "once", "for this
  session" or "no", never "always", which saves a rule and stays at the
  terminal. It can allow reads of secret files that always ask, as you
  can. An edit's request shows the phone its diff.
- **Switch the agent, model and effort.** A change made during a turn
  applies when the turn ends.
- **Send photos with a message,** up to three, JPEG or PNG, 5 MiB each
  (the app turns other formats into JPEG). The machine removes a photo's
  location and other metadata, turns it upright, and keeps it in
  `remote-uploads` in the data folder (only readable by you, never in the
  project) until the message goes, for at most an hour. The model gets it
  as it gets a pasted image, made to fit the `media.image` limits; a model
  that can't see images is told so. The terminal shows it as
  `[Photo <name>, <width>×<height>]` under the phone's text, an editor
  over ACP as an image in the prompt, and `telchar serve`'s clients in
  the stored message. A message can be photos alone, with no text: nothing
  is written in for it.
- **Load a session light.** The app can open a session with its images
  described (type, size, name) instead of carried, and fetch each one
  when it shows it: photos, images pasted at the terminal, and tools'
  images alike.
- **Use less data.** On a poor or metered connection the app can ask
  for less: no command output or reasoning as it streams, text twice a
  second instead of ten times, long results cut to their start and end,
  and only the newest messages when it opens a session. A result's whole
  output is fetched when you open it. Permission requests, their diffs
  and questions are never cut. The app can also have each event and each
  page of output compressed. Events are compressed one at a time, never
  as a stream, so what one holds can't be worked out from the size of
  another.
- **Undo and redo the latest turn,** as `/undo` and `/redo` do, while the
  session is idle. The terminal says the phone did it. An editor's session
  (ACP) is undone in the editor, not from a phone.
- **See what the session changed:** the latest turn's changes or the
  whole session's, as a diff from its snapshots, even for a session that
  isn't open. Secret files such as `.env` are named but never shown.
- **See the session's running commands,** read a background command's
  output, stop one, or move the running turn's commands to the background.

Each phone's read state (which sessions it has read up to where) is kept
in `remote.db`, so it survives reinstalling the app.

Everything a phone does goes in the machine's audit log (in `remote.db`),
never what it said.

**It can't yet:** open terminals or get push notifications. Those come
next. A phone will never run shell commands outside a turn, fork, delete
or archive sessions, see your environment, or edit your saved permission
rules.

How each process finds the gateway: while `remote.enabled` is on and the
gateway runs, every Telchar you have open registers its sessions with it
over its private socket (with the same token and user check as
`telchar remote` uses), and tries again every few seconds, so a gateway
started later, by `/mobile` elsewhere, finds them.

## Security

- **Keys.** The machine key is `remote-key` in the data folder
  (`~/.local/share/telchar`), only readable by you. Each phone has its
  own key; a device's id is the key its connection proved, never what it
  says about itself.
- **The code.** It's 16 random bytes, valid for three minutes and for one
  claim. A phone that makes more than five bad claims in a minute is locked
  out for five minutes, and its claims while locked can't use up the live
  code.
- **The check code** has 12 digits, so someone who sees your QR code can't
  make a key that matches the code you'll compare within its three
  minutes.
- **From the agent.** The agent runs commands as you, so the remote files
  are guarded: reading or writing `remote-key`, `remote.db` or the
  gateway's folder always asks, whatever you've allowed before. Its
  `telchar remote` commands always ask too, except `id` and `status`.
- **The gateway's socket** is yours alone: in a private folder, checked
  for your user id, with a token only you can read.
- **Names.** A device's name is cut to 64 characters, with control and
  text-direction characters removed, so it can't disguise the prompt.

## Building without it

Remote access is the `remote` cargo feature, on by default. Build without
it with:

```sh
cargo build --release --no-default-features
```

Such a build has no `telchar remote` command, `/mobile` says it's
missing, and no networking code for it is compiled in. The guards on the
remote files stay, in case another build left them.
