# Design: the session terminal from the phone

Status: **plan; the maintainer's decision of 2026-12-01
([D82](../../DECISIONLOG.md#d82)), narrowed the same day, with the app
team's review points that still apply folded in and the maintainer's
answers to its questions recorded ([Decisions](#decisions)). Nothing here
is built yet.**

This refines two sections of the remote access design,
[The remote terminal](remote.md#the-remote-terminal) and
[The unlock](remote.md#the-unlock). Everything they settle stays: the
terminal is the user's own shell, run as the user, in the session's
working folder, outside the session's permission rules; opening one needs
the unlock (a passkey with biometrics, or the password set with
`telchar remote password`); there are at most 4 per device and 16 per
machine; `remote.terminal` and `remote.terminal_unlock` keep their
meaning; the routes and the attach stream are the ones it names; and
opening, attaching and closing are audited while what's typed is not.

This document adds three things: a session terminal the phone can reach
in one gesture, a Copy button on the agent's commands, and a log of what
the user ran in the session's terminals that the model can read when it
wants to.

## Why

A coding agent often ends with "run this". Running it yourself is the
right call when the command needs a password (`sudo`, an `ssh` key's
passphrase), touches something the agent shouldn't, or is something you
want to watch. Agents that offer a `!` shell prefix run the line without a
terminal, so `sudo` and `ssh` can't ask for a password, and the prefix
doesn't work at all from a remote session. The phone already has a real
terminal on the Mac behind an unlock, so `sudo` and `ssh` ask as they
would anywhere.

## What the user sees

1. **Copy on every command block** in the agent's output.
2. **A tab at the top of the session screen.** Dragging it down opens the
   session's terminal (with the unlock the first time, as today). The user
   pastes the command with the phone's own paste, can edit it, and presses
   Enter. Nothing runs without the user, because nothing is typed for
   them.
3. **The model can read what was run.** The Mac keeps a log of the
   commands and output of the session's terminals. The model isn't sent
   the output. It gets a short line saying the user ran commands (during
   the turn if one is running, otherwise with the next message), and it
   reads them with a tool when it wants to.

That's the whole phone UI. There's no command prefix in the composer, no
button that types into the terminal, and no special password field.

### The terminal view

- **An existing emulator.** The app renders the terminal with an existing
  emulator component, for example SwiftTerm on iOS, the Apache-2.0
  Termux `terminal-view` and `terminal-emulator` libraries on Android, or
  xterm.js in a web view. The app team picks. Telchar uses the pty and
  shell machinery it already has; no new terminal emulator is written on
  either side.
- **Passwords.** A terminal shows only what the program sends back. When
  `sudo`, `ssh`, `read -s` or a passphrase prompt turns echo off, what the
  user types isn't echoed, so it isn't on the screen, and it isn't in the
  output or the log.
- **The keyboard.** The terminal view turns off autocorrect, predictive
  text and keyboard learning, so a password typed there isn't learned or
  suggested later.
- **Screens.** The terminal view is hidden in app-switcher snapshots on
  iOS and sets `FLAG_SECURE` on Android. No notification shows terminal
  activity.
- **Pasting.** The phone's paste goes into the terminal as the emulator
  pastes on any desktop: inside bracketed-paste brackets when the shell
  has turned that on (zsh, bash 5.1+ and fish do at their prompt), so a
  pasted newline doesn't run anything. The user presses Enter.

## The session terminal

- **One per session.** A session has at most one session terminal at a
  time, shared by every device with a grant on the session. It's marked
  in `GET /v1/sessions/{id}/terminals` with `"session_terminal": true`,
  and it's the one the tab opens. It's opened with
  `POST /v1/sessions/{id}/terminals {"session_terminal": true}`, which is
  409 `terminal_exists` while one runs (the app attaches to it instead).
- **Every session terminal is recorded.** All terminals that belong to a
  session write to that session's log and get the shell integration
  below: the phone's session terminal and any other terminal a device
  opens in the session (up to the limits), terminals the TUI opens in the
  session, and `telchar serve`'s session terminals
  (`POST /sessions/{id}/terminals`). A terminal that belongs to no session
  (serve's `POST /pty`) isn't recorded.
- **Unlocked means attached.** A device *has the session's terminals
  unlocked* while it holds an attach stream to any terminal in the
  session, got with the unlock (or, for the device that opened it, by
  reattaching, as [T10](remote-requirements.md) allows). Anything that
  shows a command's text or output needs this; a device that only has a
  grant gets counts. An unlocked terminal is a full shell as the user,
  which could read the log files anyway, so one unlock covers the log of
  all the session's terminals.

## How a command is found

- **Shell integration.** When the Mac starts a session terminal's shell
  it injects a prompt hook, without touching the user's own files: for
  zsh, a private `ZDOTDIR` whose files source the user's real ones and
  then add the hook; for bash, `--rcfile` with a file that sources
  `~/.bashrc` (or the login files) and then adds it; for fish,
  `--init-command`. The hook writes the shell-integration marks of
  OSC 133 (prompt start `A`, input start `B`, output start `C`, command
  end `D;<exit>`) plus a Telchar mark carrying the command line as the
  shell saw it, all tagged with a per-terminal random nonce passed in
  `TELCHAR_TERMINAL_MARK`. The Mac takes only marks with the right nonce
  and strips every mark from what the phone is sent.
- **Why the nonce.** A file printed with `cat` could contain OSC 133
  sequences. Without the nonce it could end a record early, start a fake
  one or put words in the command field. The nonce lives in the shell's
  environment, which a file being printed doesn't know.
- **Fallback.** A shell without integration (another shell, a program
  that isn't a shell, or a hook the user's own files broke) gives no
  marks. Output is then recorded as
  "output since the last record", cut when the model reads the log, when
  a device attaches or detaches, and after 10 seconds without output; the
  command is `null`.
- **Inside `ssh`.** The whole `ssh` session is one command as far as the
  Mac can tell, and its record holds the end of its output.
- **Full-screen programs.** Output while the alternate screen is on (DEC
  private modes 1049, 1047 and 47, as `vim`, `less`, `top` and `htop`
  use) isn't recorded. The record says a full-screen program ran, and for
  how long.

## The terminal log

### What's in it

One record per command:

| Field | |
|---|---|
| `id` | Rises by one per session, from 1. |
| `started`, `duration_ms` | When the command started, and how long it ran. |
| `terminal`, `session_terminal` | The terminal it ran in (its pty id), and whether that's the session terminal the phone's tab opens. |
| `source` | Where the input that started it came from: `"device"`, `"tui"`, `"serve"` (a local server client), or `null` when nothing was attached. |
| `device` | For `"device"`, the name of the device (the 64-character, cleaned name pairing keeps); otherwise `null`. |
| `command` | The command line from the shell's mark, or `null` without integration. |
| `output` | The output as text: control sequences taken out, carriage-return overwrites (progress bars) collapsed to their last state, invalid UTF-8 replaced with U+FFFD (lossy; the log is text, not bytes). |
| `exit` | The exit status from `D`, or `null` (unknown, or the terminal closed first). |
| `notes` | `"full_screen"`, `"output_cut"` and the like. |

Keystrokes are never recorded, only output. Input typed with echo off
isn't in the output, so it isn't in the log. A running command's record
is held in memory (its last `record_bytes`) and written, with its id,
when it ends, so ids follow the order commands end in, across all the
session's terminals.

### Where it lives

- `terminal-log/<session id>/log.txt` under the data folder: plain text a
  person can read with `less`, a header line per record followed by its
  output.
- `terminal-log/<session id>/index.jsonl` beside it: each record's fields
  and its byte range in `log.txt`. The tool and the route read records
  through the index, so output that looks like a header can't forge a
  record.
- The folder is 0700 and the files 0600, written by the process holding
  the session (which gets the terminal's output from the shell daemon).
- **Size.** Each record keeps at most the last 256 KiB of its output,
  saying how much came before. When `log.txt` passes 8 MiB it's rotated
  to `log.1.txt` (with its index) and an older `log.1.txt` is deleted, so
  a session's log is at most about 16 MiB. Both are
  [settings](#settings).
- **How long it's kept.** A record is deleted when its session is deleted
  or 30 days after it ended, whichever comes first. Age is per record: a
  long session loses its oldest records day by day and keeps the recent
  ones. Expired records are never returned by the tool or the route, and
  the process holding the session removes them from the files when it
  starts and then hourly (rewriting `log.txt` and its index without them,
  or deleting a rotated file whose records have all expired). The size
  caps and rotation above still apply, so a record can go sooner. Deleting
  the session deletes the folder, also while a command runs.
- **Not exported.** `telchar session export` doesn't include it.

### How the model reads it

The model pulls the output; it's only told, briefly, that commands ran.

#### The notice

A command counts for the notice when its record is written (when it
ends). The model hears about it in one of two places:

- **During a turn.** When recorded commands end while a turn runs, a
  notice is added to the turn at the next safe point: a step boundary,
  after every tool call of the model's last response has returned and
  before the next request to the model. It's never added inside a tool
  call or while a response streams. It goes in as a Telchar text part
  after that step's tool results, in the same message, so the request
  stays valid for every provider and the earlier messages (and their
  prompt cache) don't change.
- **Between turns.** When no turn runs, or the turn ends (a final
  response, an error or a cancel) before a safe point takes them, the
  notice goes with the next user message, from the TUI, a device or the
  bus, outside the user's text. Nothing starts a turn by itself.

The text is exactly one line:

```
[telchar] The user ran 2 commands in this session's terminals (records 12-13). The terminal_log tool reads them.
```

- One command: `ran 1 command`, `(record 12)`, `reads it`.
- Ids are listed as ranges and single ids, comma-separated, in order:
  `(records 12-13, 15)`. A gap appears when the model already read a
  record with `terminal_log` before the notice; such records are left
  out.
- During a turn the line starts `[telchar] While you worked, the user
  ran …`, and is otherwise the same.
- It carries counts and ids only, never a command, its output, a
  terminal name or a device name.

**Coalescing.** At most one notice per step boundary, covering every
record written since the last notice (or, for the first one, since the
model last heard). A command that ends while the model streams or a tool
runs waits for the next boundary with the others; it never gets a notice
of its own.

**Rate limit.** In one turn, a mid-turn notice is added only when at
least 30 seconds have passed since the turn's last one, and at most 5 are
added. Records that miss a boundary because of either limit roll into the
next notice that's allowed, or into the next user message. Neither number
is a setting.

#### The `terminal_log` tool

- **What it reads.** Read-only, with:
  - `last`: the most recent N records (default 5, at most 50);
  - `since`: records after an id or an RFC 3339 time;
  - `id`: one record, with `offset` to page through a long output.

  It returns each finished record and says when a command is still
  running. By default a call returns at most 16 KiB of output per record
  (its end, saying how much came before) and 64 KiB in all; both are
  settings. Output is untrusted data, wrapped as tool output always is.
- **Redaction when read.** Every record the tool returns passes through
  the redaction `telchar session export` and `/context-import` use: the
  credentials Telchar holds become `[redacted:credential]`, and
  secret-shaped text (private keys, prefixed keys, bearer tokens,
  `password=` values) becomes `[redacted:secret]`.
- **It doesn't ask.** `terminal_log` runs without a permission prompt:
  it's read-only, it reads only its own session's records, and it redacts
  what it returns. A permission rule `terminal_log: deny` removes it.
- **Which sessions have it.** The tool is offered in a session once one
  of its terminals has written a record, so the tool list doesn't change
  in sessions that never use one.

**Why a tool, not the read tool on the file.** The read tool would need
the log's path let through the sandbox and past the file guards, and it
would hand the model the raw file. A tool of its own reads only this
session's log, by record, through the index; it's the one place
redaction happens; and it answers the questions the model has ("the last
command", "what failed since 14:00") without paging through a file.

The log files get the built-in guards the remote files have
([Protecting the remote files](remote.md#protecting-the-remote-files-from-the-agent)):
the agent's reads and writes of `terminal-log/` always ask, whatever saved
approvals say, so its shell or read tool can't quietly read the raw log.

**Why redact when read, not when written.** The raw log is the user's: an
accurate record of their own terminal at 0600, and redaction would damage
it (a redacted token looks like the real error). Redacting at read also
uses the patterns and held credentials of the moment, so a key added
after the command ran is still redacted. There's one code path between
the log and the model, which is easy to test.

## Protocol

Additions to the [remote protocol](../remote-protocol.md); clients ignore
what they don't know. They go into that document when the terminal is
built.

### Features

`GET /v1/machine`'s `features` gains `terminal` (terminals and the attach
stream, as [T2](remote-requirements.md) names them, with the session
terminal marker) and `terminal_log` (the log routes and
`terminal_activity`; absent when `remote.terminal_log.enabled` is false).

### The attach stream

`GET /v1/terminals/{pty}/attach` upgrades to frames laid out as event
frames are: a type byte, a flags byte (bit 0: the payload is a zstd
frame; other bits 0), a 3-byte big-endian length (at most 65,536), and
the payload.

| Type | Name | Way | Payload |
|---|---|---|---|
| `0x01` | `data` | both | Bytes: output from the Mac, keystrokes and pastes from the app. |
| `0x02` | `resize` | app → Mac | JSON `{"cols": 120, "rows": 40}`. |
| `0x03` | `cursor` | Mac → app | JSON `{"cursor": N}`: the output position after the replay. |
| `0x04` | `exit` | Mac → app | JSON `{"code": 0}`; the stream ends. |

A frame of an unknown type is ignored. A frame over the length limit, or
a flags byte with other bits set, ends the stream.

- **Order.** The Mac sends the replay (`data`), then `cursor`, then live
  output, all on the one stream. Everything after `cursor` is new since
  the replay; the app draws the replay before anything live.
- **Reconnect and the replay cap.** An attach replays at most the last
  256 KiB of output (`?replay=N` asks for less, `0` for none), however
  much the terminal keeps, so a flood of output doesn't make every
  reattach large. To see what ran while it was away, the app reads the
  log route from the last record it saw.
- **Low data.** `?compress=1` asks for the Mac's `data` frames as zstd,
  level 3, no dictionary, each frame on its own with nothing carried
  over, as [D64](../../DECISIONLOG.md#d64) requires; a frame compression
  wouldn't shrink goes as it is. The app's frames are never compressed.
  A low-data client also asks for a small replay (`?replay=32768`), as
  [D63](../../DECISIONLOG.md#d63)'s low data mode does for events.

### The log route

Needs the session's terminals unlocked by the device (an attach stream
held to one of them); otherwise 401 `unlock_required` with a challenge for purpose
`log`, which joins `open` and `attach` in the unlock's signed string,
under the same lockout.

```
GET /v1/sessions/{id}/terminal-log?after=<record>&limit=<n>
```

```json
{"records": [{"id": 12, "started": "2026-12-01T14:03:22Z", "duration_ms": 812,
              "terminal": "pty_4", "session_terminal": true, "source": "device",
              "device": "Phone", "command": "cargo test", "exit": 0, "notes": [],
              "output": "…", "output_offset": 0, "output_bytes": 2048, "output_cut_bytes": 0}],
 "next": 13, "running": false}
```

- `after` is a record id (default 0); `limit` is 1 to 50 (default 20).
  `next` is the `after` for the next page, or `null` at the end.
- `output` is the stored text, unredacted (control sequences stripped,
  invalid UTF-8 replaced): the user's own output, as the terminal showed
  it.
- A page holds at most 64 KiB of output. A record that doesn't fit comes
  alone, with the end of its output and `output_offset` saying where that
  starts; `GET /v1/sessions/{id}/terminal-log/{record}?offset=N` pages
  through it.
- `running` says a command is running now; its record is listed once it
  ends.

### Session events

Every device with a grant gets, on the session's event stream:

| Type | Fields |
|---|---|
| `terminal_activity` | `pending`: recorded commands the model hasn't been told about yet; `running`: how many commands run in the session's terminals now. Counts only: no command text, output, record id or device name. |
| `terminal_notice` | `records`: the ids a mid-turn notice named, sent when it's added to the turn. |

The TUI shows a dim line for each recorded command
(`$ cargo test · exit 0 · from Phone`, or `from the TUI`, `from serve`).
It's display-only: not stored in the session and not sent to devices.

### The notice in messages

The notice is part of the stored message it went into, so the
transcript, the snapshot and a phone rebuilding the turn agree:

- **`user_message` event:** a field `terminal_notice: {"records": [12, 13]}`,
  absent when there's none. `text` is unchanged.
- **Mid-turn:** the `terminal_notice` event above, and the message
  holding that step's tool results gets the part.
- **Snapshot and `/messages`:** the message has a part
  `{"type": "terminal_notice", "records": [12, 13], "during_turn": false}`
  after its text and attachments (a user message) or after its tool
  results (mid-turn, with `during_turn: true`).

### Errors

| Code | Status | |
|---|---|---|
| `terminal_exists` | 409 | The session terminal the tab opens already runs in the session. |
| `not_found` | 404 | No such record, or a session the device has no grant for (existing code). |
| `unlock_required`, `unlock_failed`, `unlock_locked` | 401, 401, 429 | As for opening, on the log routes (purpose `log`). |
| `bad_request` | 400 | A bad `after`, `limit`, `offset` or `replay`. |

## Settings

Read only from the user's global config, as every `remote.*` setting is:

```jsonc
"remote": {
  "terminal": true,
  "terminal_unlock": true,
  "terminal_log": {
    "enabled": true,              // false: nothing is recorded, and no tool or notice
    "record_bytes": "256KiB",     // kept per command
    "file_bytes": "8MiB",         // before rotation; one rotated file is kept
    "read_record_bytes": "16KiB", // per record in one tool call
    "read_bytes": "64KiB"         // in all, in one tool call
  }
}
```

## Security

**Who can open it.** Unchanged: a device paired with a grant on the
session, with an unlock on every open; a different device attaching
unlocks with purpose `attach`; 10 failures lock it for 5 minutes;
`remote.terminal: false` turns terminals off. Nothing new types into the
terminal: the user pastes and presses Enter. The model has no way to type
into it, and there's no route for one.

**Who sees what was run.** Command text and output reach a device only
through the unlock: its attach stream or the log routes. A device with
only a grant sees counts and the notice's record ids.

**What the model sees.** Only what it asks the tool for, redacted, plus a
line with counts and ids, during the turn or with the next message.
Never keystrokes. Output is untrusted data, treated as tool output, so
text in it is not an instruction. The notice's text is fixed by Telchar
and holds only numbers, so a command can't put words into it.

**What's logged where.** The terminal log holds the output of the
commands run in the session's terminals, 0600, deleted with the session
or after 30 days. The audit log holds
open, attach, close and unlock results; never keystrokes, commands or
output.

| Threat | Defence |
|---|---|
| A device with a grant but no unlock reading output | Text and output go only to unlocked devices; events carry counts. |
| A hostile suggested command (the model was misled by something it read) | Nothing runs it but the user: they paste it, see it whole at their prompt, and press Enter. A pasted newline doesn't run it while bracketed paste is on. |
| Printed output forging records | The nonce on marks, and the index's byte ranges. |
| The agent reading the raw log, or writing to it | The always-ask guards on `terminal-log/`; the tool redacts; the model has no route to the terminal. |
| A secret printed by a command (`cat .env`, `env`) | The honest limit: it's in the output, so it's in the raw log. Redaction when the model reads it is best effort: it catches credentials Telchar holds and known shapes, not every secret. |
| A password typed where echo is on (a fake prompt) | It's shown, as in any terminal, so it's in the output and the log. The app's guide says: if what you type shows, it's not a password prompt. |
| Keyboards, the app switcher, notifications | Autocorrect, prediction and learning off in the terminal view; hidden from snapshots and `FLAG_SECURE`; no terminal notifications. |
| Compression revealing output | Each `data` frame is compressed on its own (D64); the app's frames never are. |
| A full screen of private data | Alternate-screen content is never recorded. |
| The log on disk | 0600 in a 0700 folder, size-capped, rotated, each record deleted after 30 days or with the session, not in exports. |
| Commands flooding the model's context mid-turn | One notice per step boundary, at most one per 30 seconds and 5 per turn, one line each with no output. |

## Release

The session terminal ships in the same release as
[D16](../../DECISIONLOG.md#d16), passwords for the model's own commands
([the askpass design](askpass.md)). The two cover different commands and
don't share a path:

- **This terminal is for commands the user runs.** It's a real terminal,
  so `sudo` and `ssh` read the password from it themselves, with echo
  off. Telchar never handles the password.
- **D16 is for commands the model runs.** They have no terminal, so
  Telchar asks through an askpass helper, in the TUI or on the phone, and
  seals the answer for that one helper.

Shipping them together gives one answer to "the agent needs a password":
the model's own command asks through D16, and a command the user would
rather run themselves goes through Copy and the terminal. This document
doesn't change D16's design.

## Tests

As for every remote phase, end to end over loopback iroh with relays off
and fake device keys, plus unit tests next to the code.

**Regression**
- The existing terminal tests pass unchanged: unlock, lockout, limits,
  `remote.terminal: false`, attach by another device.
- A session whose terminals never write a record has no `terminal_log`
  tool, no notice and no `terminal-log/` folder; a serve terminal that
  belongs to no session (`POST /pty`) is never recorded.
- The phone's session terminal, another device terminal, a TUI terminal
  and a serve session terminal in one session all write to its one log,
  with ids in the order commands end and the right `terminal`, `source`
  and `device`.

**Records and boundaries**
- zsh, bash and fish each give one record per command with the right
  command, exit status and output, and the user's rc files are sourced
  and left unchanged.
- A shell whose rc breaks the hook falls back to cut records with
  `command: null`.
- `vim` and `top` give a `full_screen` note and none of their screen.
- `ssh` to a loopback host is one record.
- Progress bars collapse to their last state; invalid UTF-8 becomes
  U+FFFD.

**Negative and security**
- A device with a grant and no attach gets 401 `unlock_required` on the
  log routes, and `terminal_activity` carries no text; an `attach` unlock
  doesn't pass for `log`.
- Output with OSC 133 marks without the nonce, or with a wrong one,
  changes no record; a fake header line creates no record.
- `sudo -k true` in the session terminal: the typed password is in no
  record, event, audit entry or tool result.
- A recorded `echo sk-…`, a held provider key and a PEM block come back
  redacted from the tool, and raw from the log route and in `log.txt`.
- The agent's `read` and shell `cat` of `terminal-log/` always ask, even
  with saved approvals; its writes too.
- `terminal_log` can't read another session's log; a device with no grant
  gets 404.
- `remote.terminal_log` in a project config has no effect.
- The notice has only counts and ids, matches the exact text for one
  command, several, and ids with a gap, and a command line or output
  crafted to look like a notice changes nothing in it.
- `terminal_log` runs with no permission prompt under default rules;
  with `terminal_log: deny` it isn't offered.

**The notice during a turn**
- A command that ends while a tool runs is noticed at the next step
  boundary, after the tool results, never inside the tool call; one that
  ends while a response streams is noticed after the response's tool
  calls return.
- Three commands ending in one step give one notice naming all three.
- Commands ending at every step of a long turn give at most one notice
  per 30 seconds and at most 5 in the turn; the rest go in the next
  allowed notice or with the next user message, none lost or repeated.
- A turn that ends with a final response, an error or a cancel leaves its
  pending records for the next user message.
- A record the model already read with `terminal_log` is left out of the
  next notice.
- The provider request with a mid-turn notice is valid for every built-in
  provider, and the messages before it are byte-for-byte unchanged.
- The stored part, the `terminal_notice` event and the snapshot agree.

**Edge**
- A command still running when a turn starts, or at a step boundary, is
  counted when it ends.
- The terminal closes mid-command: the record ends with `exit: null`.
- A record over `record_bytes` keeps its end and says how much was cut;
  `offset` pages through it, in the tool and the route.
- Rotation keeps one old file, and the tool and route read across both.
- Deleting the session deletes the folder, also while a command runs.
- With a fake clock, a record is gone from the tool and the route the
  moment it's 30 days old, and from the files at the next sweep, while
  newer records in the same file stay; a rotated file whose records have
  all expired is deleted; a record pushed out by the size cap goes
  sooner.
- Two devices attached: a record names the device whose input started
  the command.
- Reattach: the replay is at most 256 KiB (or `?replay=`), `cursor`
  follows it, and the log route from the last record seen fills the gap.
- `?compress=1`: every compressed frame decodes alone.

**Bounded property**
- For any output split into reads at random points, the records are the
  same as for one read.
- For any record set, `last`, `since` and `id` agree with each other and
  with the route's pages, and no call returns more than its limit.
- For any bytes, the attach-frame parser ends the stream or yields
  frames; it never panics or reads past a length.
- Redaction is idempotent.

**Stress**
- 10,000 commands and 100 MiB of output in one session: the log stays
  within its cap, the index stays consistent, and the tool answers within
  100 ms.
- `yes` for a minute in the session terminal: memory stays bounded, each
  reattach stays within the replay cap, and the stream within the
  existing 4 MiB lag limit.
- 16 terminals across 4 devices, one session terminal per session,
  recording at once.

## Decisions

The maintainer answered the design's questions on 2026-12-01:

1. All of a session's terminals write to its terminal log: the phone's,
   the TUI's and `telchar serve`'s session terminals
   ([The session terminal](#the-session-terminal)).
2. `terminal_log` runs without asking: it's read-only, reads only its
   session's records and redacts on read
   ([The `terminal_log` tool](#the-terminal_log-tool)).
3. The model hears about commands mid-turn too: a short notice with
   counts only, at the next safe point between steps, coalesced and rate
   limited; with the next user message when no turn runs
   ([The notice](#the-notice)).
4. Records are deleted when the session is deleted or after 30 days,
   whichever comes first, by each record's age; rotation and size caps
   still apply ([Where it lives](#where-it-lives)).
5. D16 ships in the same release as the terminal ([Release](#release)).
