# Design: the session terminal from the phone

Status: **plan; the maintainer's decision of 2026-12-01
([D82](../../DECISIONLOG.md#d82)). Nothing here is built yet.**

This refines two sections of the remote access design,
[The remote terminal](remote.md#the-remote-terminal) and
[The unlock](remote.md#the-unlock). Everything they settle stays: the
terminal is the user's own shell, run as the user, in the session's
working folder, outside the session's permission rules; opening one needs
the unlock (a passkey with biometrics, or the password set with
`telchar remote password`); there are at most 4 per device and 16 per
machine; `remote.terminal` and `remote.terminal_unlock` keep their
meaning; and opening, attaching and closing are audited while what's
typed is not. This document adds what makes the terminal part of the
session: running a command from the composer, running a command the agent
suggested, the model reading what the user ran, and masked password entry.

## Why

A coding agent often ends with "run this". Running it yourself is the
right call when the command needs a password (`sudo`, an `ssh` key's
passphrase), touches something the agent shouldn't, or is something you
want to watch. Agents that offer a `!` shell prefix run the line without a
terminal, so `sudo` and `ssh` can't ask for a password, and the prefix
doesn't work at all from a remote session. Telchar can do better because
the phone already has a real terminal on the Mac behind an unlock.

## What the user sees

1. **A terminal per session.** Every session the phone has (the ones
   `/mobile` granted) has a terminal on the Mac. A terminal button in the
   session opens it full-screen for longer work. The first open of each
   terminal needs the unlock, as today.
2. **`$` in the composer.** A line that starts with `$` is a command for
   the session terminal, not a message to the model. When it's sent, the
   terminal slides down from the top, the command (without the `$`) is
   put at the shell's prompt, and it runs. If the session has no terminal
   open yet, the unlock comes first.
3. **Copy and ▶ Play on suggested commands.** Every command block in the
   agent's output gets two buttons. Copy copies it. Play copies it, slides
   the terminal down and puts the command at the prompt **without running
   it**. The user reads it, can edit it, and presses Enter. Nothing runs
   without the user.
4. **The model can read what was run.** The Mac keeps a terminal log for
   the session: each command, who ran it and when, its output and exit
   status. The model isn't sent this output. Its next turn gets one line
   saying the user ran commands, and it reads the log with a tool when it
   wants to ([The terminal log](#the-terminal-log)).
5. **Masked password entry.** When the program in the terminal turns echo
   off, as `sudo`, `ssh`, `read -s` and passphrase prompts do, the app
   shows a masked field. What's typed there goes only to the terminal, and
   since echo is off it's not in the output either, so it's never in the
   log.
6. **Don't record this command.** A per-command switch in the app keeps
   a command out of the log, before it runs or after.

The composer's `$`, the slide-down, Copy, Play and the masked field are
the app's. The Mac's part is the shell integration, the log, the tool,
the echo state and the paste rules below.

## How a command is found

To log "one record per command" the Mac has to know where a command
starts and ends.

- **Shell integration.** When the Mac starts a session terminal's shell
  it injects a prompt hook, without touching the user's own files: for
  zsh, a private `ZDOTDIR` whose files source the user's real ones and
  then add the hook; for bash, `--rcfile` with a file that sources
  `~/.bashrc` (or the login files) and then adds it; for fish,
  `--init-command`. The hook writes the shell-integration marks of
  OSC 133 (prompt start `A`, command start `B`, output start `C`, command
  end `D;<exit>`) plus a Telchar mark carrying the command line as the
  shell saw it, all tagged with a per-terminal random nonce passed in
  `TELCHAR_TERMINAL_MARK`. The Mac takes only marks with the right nonce
  and strips every mark from what the phone is sent.
- **Why the nonce.** A file printed with `cat` could contain OSC 133
  sequences. Without the nonce it could end a record early, start a fake
  one or put words in the "command" field. The nonce lives in the shell's
  environment, which a file being printed doesn't know.
- **Fallback.** A shell without integration (another shell, a hook the
  user's own files broke, or a shell on another machine reached with
  `ssh`) gives no marks. Output is then recorded as "output since the last
  record", cut when the model reads the log, when the phone attaches or
  detaches, and after 10 seconds without output; the command field says
  it's unknown. Inside an `ssh` session the whole session is one command
  (`ssh host`) as far as the Mac can tell, and its record holds the end of
  its output.
- **Full-screen programs.** Output while the alternate screen is on (DEC
  private modes 1049, 1047 and 47, as `vim`, `less`, `top` and `htop`
  use) isn't recorded. The record says a full-screen program ran, and for
  how long. What's printed after it leaves the alternate screen is
  recorded as usual.

## The terminal log

### What's in it

One record per command:

| Field | |
|---|---|
| `id` | Rises by one per session, from 1. |
| `time` | When the command started, and how long it ran. |
| `device` | The name of the device that ran it (the 64-character, cleaned name pairing keeps). |
| `command` | The command line from the shell's mark, or "unknown" without integration. |
| `output` | The output with control sequences taken out and carriage-return overwrites (progress bars) collapsed to their last state. |
| `exit` | The exit status from `D`, or none (still running, unknown, or the terminal closed first). |
| `notes` | "full-screen program ran", "output cut", and the like. |

Keystrokes are never recorded, only output. Input typed with echo off
isn't in the output, so it isn't in the log.

### Where it lives

- `terminal-log/<session id>/log.txt` under the data folder: plain text a
  person can read with `less`, a header line per record followed by its
  output.
- `terminal-log/<session id>/index.jsonl` beside it: each record's fields
  and its byte range in `log.txt`. The tool reads records through the
  index, so output text that looks like a header can't forge a record.
- The folder is 0700 and the files 0600, written by the process holding
  the session (which receives the terminal's output from the shell
  daemon).
- **Size.** Each record keeps at most the last 256 KiB of its output,
  saying how much came before. When `log.txt` passes 8 MiB it's rotated
  to `log.1.txt` (with its index), and an older `log.1.txt` is deleted,
  so a session's log is at most about 16 MiB. Both are settings
  ([Settings](#settings)).
- **Deleted with the session,** and with it any subagent's (subagents
  have no terminal of their own). `telchar session export` doesn't
  include it.

### How the model reads it

The model pulls; nothing is pushed.

- **The notice.** When the user has run commands that are recorded since
  the model's last turn, the next turn's prompt (from the terminal, a
  device or the bus) gets one line from Telchar, outside the user's text:
  `The user ran 2 commands in the session terminal (records 12–13). The
  terminal_log tool reads them.` It carries counts and ids only, never a
  command or its output. A command running when the turn starts is
  counted once it ends. Nothing starts a turn by itself: if the user runs
  commands and sends nothing, the model isn't asked anything.
- **The `terminal_log` tool.** Read-only, with:
  - `last`: the most recent N records (default 5, at most 50);
  - `since`: records after an id or an RFC 3339 time;
  - `id`: one record, with `offset` to page through a long output.

  It returns each record's fields and output. By default a call returns
  at most 16 KiB of output per record (its end, saying how much came
  before) and 64 KiB in all; both are settings, and `offset` reaches the
  rest. Output is untrusted data, wrapped as tool output always is.
- **Redaction when read.** Every record the tool returns passes through
  the redaction `telchar session export` and `/context-import` use: the
  credentials Telchar holds become `[redacted:credential]`, and
  secret-shaped text (private keys, prefixed keys, bearer tokens,
  `password=` values) becomes `[redacted:secret]`.
- **Which sessions have it.** The tool is offered in a session once it
  has had a session terminal, so the tool list doesn't change in sessions
  that never use one. A permission rule `terminal_log: deny` removes it.
  It reads only its own session's log.

**Why a tool, not the read tool on the file.** The read tool would need
the log's path let through the sandbox and past the file guards, and it
would hand the model the raw file. A tool of its own:
- reads only this session's log, by record, through the index, so no
  path and no sandbox exception are involved;
- is the one place redaction happens, so the model never gets raw
  output by this route;
- answers the questions the model actually has ("the last command", "what
  failed since 14:00") without paging through a file;
- can say which records the model has read, so the app can warn when a
  record the user wants forgotten was already read.

The log files themselves get the built-in guards the remote files have
([Protecting the remote files](remote.md#protecting-the-remote-files-from-the-agent)):
the agent's reads and writes of `terminal-log/` always ask, whatever saved
approvals say, so its shell or read tool can't quietly read the raw log.

**Why redact when read, not when written.** The raw log is the user's: an
accurate record of their own terminal at 0600, as useful as their shell
history for working out what happened, and redaction would damage it
(a redacted token looks like the real error). Redacting at read also uses
the patterns and held credentials of the moment, so a key added after
the command ran is still redacted, and a better pattern covers old
records too. There's one code path between the log and the model, which
is easy to test.

### Don't record this command

- **Before it runs:** a switch in the terminal bar (and on Play's and
  `$`'s preview) marks the next command as not recorded. The Mac writes no
  record for it, and the notice doesn't count it. Without shell
  integration it covers output until the next cut.
- **After it ran:** the app's menu on a finished command deletes its
  record from the log and index. If the model had already read it, the
  app says so; deleting doesn't take it out of the conversation.
- Both are audited (`terminal_record_skipped`, `terminal_record_deleted`)
  with the record id, never content.

## Running commands from the app

### `$` and Play

Both put text at the shell's prompt through a new `paste` message
([Protocol](#protocol)), never as raw keystrokes, so the Mac, not the app,
enforces that a paste doesn't run anything:

- Control characters are removed (C0 except tab and newline, C1, and
  `ESC`, so the text can't end bracketed paste early or move the cursor).
- When the shell has bracketed paste on (DEC private mode 2004, which
  zsh, bash 5.1+ and fish turn on at their prompt), the text goes inside
  the paste brackets, so newlines don't run it.
- When bracketed paste is off, a text with a newline is refused
  (`paste_multiline`), and the app offers Copy instead. A trailing newline
  is dropped either way.
- `$` then sends Enter as a separate keystroke, because the user pressed
  send. Play never does.

### Warnings

Before Play or `$`, the app shows the whole command, with zero-width and
text-direction characters shown, not hidden, and a warning for commands
that do the most harm in one line: `sudo`, `su`, `doas`, a download piped
to a shell (`curl … | sh`, `wget … | bash`), `rm -r`/`-rf`, `dd`,
`mkfs`, `chmod -R`/`chown -R` on `/` or `~`, writes to `/dev/`, and
`eval` of decoded text. The list is the app's, shared with the
machine as data so both sides test the same cases; the warning is a
prompt to read, not a block.

### Masked password entry

- The Mac reads the terminal's mode with `tcgetattr` on the master side
  after each read of output, and every 100 ms while a device is attached
  and nothing is read (Linux can also use `TIOCPKT`'s mode reports).
- **Echo off with canonical input on** (`ECHO` clear, `ICANON` set) is how
  `sudo`, `ssh`, `read -s` and most passphrase prompts read a secret. The
  Mac sends `echo: false`, and the app swaps the keyboard for a masked
  field: no autocorrect, suggestions or autofill, not in the composer's
  history, and screenshots blanked where the platform allows, as the
  askpass design's phone prompt does. Enter sends the field's contents
  and a newline as data, and the field closes.
- **Echo off with canonical input off** is a raw-mode program: the
  shell's own line editor, `vim`, `top`. That's not a password prompt, and
  the app keeps the normal keyboard.
- The app also has a manual "masked input" key for a program the rule
  misses.

## Protocol

These are additions to the [remote protocol](../remote-protocol.md);
clients ignore what they don't know, as always.

### On the terminal attach stream

From the Mac:

| Message | |
|---|---|
| `modes` | `{"echo": bool, "canonical": bool, "alt_screen": bool, "bracketed_paste": bool, "integration": bool}`. Sent right after attaching and whenever one changes. The app shows the masked field when `echo` is false and `canonical` true. |
| `command` | `{"state": "start", "record": 12, "command": "cargo test", "recorded": true}` and `{"state": "end", "record": 12, "exit": 0, "recorded": true}`, from shell integration. `recorded` is false for a command marked not to record. Without integration none are sent. |

From the app:

| Message | |
|---|---|
| `paste` | `{"text": "…"}`: put text at the prompt under the paste rules. Answered with `paste_result` `{"ok": true}` or `{"ok": false, "code": "paste_multiline"}`. At most 64 KiB. |
| `record` | `{"next": false}`: don't record the next command. `{"next": true}` takes it back. |

Keystrokes, the masked field included, go as data frames as today.

### Routes

- `DELETE /v1/sessions/{id}/terminal-log/{record}` deletes a record:
  204, or 200 `{"read_by_model": true}` when the model had read it; 404
  for one that isn't there. Works whether a terminal is attached or not.
- `GET /v1/sessions/{id}/terminal-log?since=<record>` lists records for
  the app's history view, raw (the user's own output, as the attached
  terminal already shows it), at most 64 KiB a page.

### Session events

| Type | Fields |
|---|---|
| `terminal_command` | `record`, `device`, `command`, `exit`, `recorded`: a command in the session terminal ended. The TUI shows it as a dim line (`$ cargo test · exit 0 · from <device>`), and other devices see it in the session. |
| `terminal_record_deleted` | `record`. |

The notice line the model gets is part of the stored user message as
a Telchar-written part (`terminal_notice: {records: [12, 13]}`), so the
transcript, the snapshot and a phone rebuilding the turn all show it the
same way.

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
`remote.terminal: false` turns terminals off. `$` and Play are only ways
to type into a terminal that's open; they add no route that runs a
command. The model has no way to type into the terminal, and there's no
route for one.

**What the model sees.** Only what it asks the tool for, redacted, plus a
line with counts. Never keystrokes, never the masked field, never a
record the user chose not to record. Output is untrusted data and is
treated as tool output, so text in it is not an instruction.

**What's logged where.**
- The terminal log: output of recorded commands, 0600, deleted with the
  session.
- The audit log: open, attach, close, unlock results, skipped and deleted
  records. Never keystrokes, commands or output.

**Threats.**

| Threat | Defence |
|---|---|
| A hostile suggested command (the model was misled by something it read) | Play never runs it: the Mac refuses a newline outside bracketed paste and strips control characters, so the user always presses Enter after seeing the whole command, with warnings for the most harmful shapes and hidden characters shown. |
| A paste that escapes bracketed paste (`ESC[201~` in the text) | `ESC` is removed on the Mac before the text reaches the terminal. |
| Printed output forging records | The nonce on marks, and the index's byte ranges. |
| The agent reading the raw log | The log's folder has the always-ask guards; the tool redacts. |
| The agent writing to the log to plant text | The same guards cover writes; the model has no route to the terminal. |
| A secret printed by a command (`cat .env`, `env`, `aws configure list`) | The honest limit: it's in the output, so it's in the raw log. Redaction when the model reads it is best effort: it catches credentials Telchar holds and known shapes, not every secret. The user saw the output first, and can delete the record before the model reads it or mark the command not to record before running it. |
| A password typed where echo is on (a fake prompt, or a program that doesn't turn echo off) | The masked field appears only from the terminal's real mode. Typing into a normal field echoes, so it's in the output and the log. The app's guide says so: if the field isn't masked, what you type is shown. |
| Someone over the user's shoulder | The masked field, with the protections the askpass phone prompt has. |
| A full screen of private data (a mail client, a password manager's TUI) | Alternate-screen content is never recorded. |
| The log on disk | 0600 in a 0700 folder, size-capped, rotated, deleted with the session, not in exports. |
| A device name crafted to read as an instruction | Records hold the cleaned, 64-character name pairing keeps, and the notice holds only counts and ids, never a name. |

## Relation to askpass

[D16](../../DECISIONLOG.md#d16) and [the askpass design](askpass.md)
cover passwords for commands **the model runs**: they have no terminal,
so Telchar asks through an askpass helper and seals the answer. That's
separate and still planned. This design covers commands **the user runs**
in a real terminal, where `sudo` and `ssh` read the password from the
terminal themselves and the masked field is enough.

## Tests

As for every remote phase, end to end over loopback iroh with relays off
and fake device keys, plus unit tests next to the code.

**Regression**
- The existing terminal tests pass unchanged: unlock, lockout, limits,
  `remote.terminal: false`, attach by another device.
- A session that never opens a terminal has no `terminal_log` tool, no
  notice and no `terminal-log/` folder.

**Records and boundaries**
- zsh, bash and fish each produce one record per command with the right
  command, exit status and output, and the user's rc files are sourced
  and left unchanged.
- A shell whose rc breaks the hook falls back to cut records; the
  command is "unknown".
- `vim` and `top` give a "full-screen program ran" note and none of their
  screen; output before and after is recorded.
- `ssh` to a loopback host is one record.
- Progress bars collapse to their last state.

**Negative and security**
- Output containing OSC 133 marks without the nonce, or with a wrong one,
  changes no record.
- Output containing a fake header line doesn't create a record the tool
  returns.
- `paste` with `ESC[201~`, `ESC`, C1 characters or a CR: none reach the
  terminal; a multi-line paste with bracketed paste off is refused, and
  with it on doesn't run.
- Play never sends Enter; `$` sends exactly one.
- A `sudo -k true` prompt in the terminal gives `echo: false, canonical:
  true`; the typed password is in no record, event, audit entry or tool
  result.
- The shell's own prompt (raw mode) never gives the masked state.
- A recorded `echo sk-…`, a held provider key and a PEM block come back
  redacted from the tool, and raw in `log.txt`.
- The agent's `read` and shell `cat` of `terminal-log/` always ask, even
  with saved approvals; its writes too.
- `terminal_log` can't read another session's log, by id or otherwise.
- A record marked not to record is never written; a deleted record is
  gone from the log, the index and the tool, and `read_by_model` is right.
- A device with no grant on the session gets 404 on the routes.
- `remote.terminal_log` in a project config has no effect.
- The notice has only counts and ids.

**Edge**
- A command still running when a turn starts is counted when it ends.
- The terminal closes mid-command: the record ends with no exit status.
- A record over `record_bytes` keeps its end and says how much was cut;
  `offset` pages through what's kept.
- Rotation at `file_bytes` keeps one old file and the tool reads across
  both.
- Deleting the session deletes the folder; a session deleted while a
  command runs leaves nothing behind.
- Two devices attached: both get `modes` and `command`, and a record names
  the device that sent the input which started the command.
- Non-UTF-8 output is recorded with replacement characters.

**Bounded property**
- For any output split into reads at random points, the records (command,
  output, exit) are the same as for one read.
- For any text, a `paste` puts nothing that isn't plain text, tab or (in
  bracketed paste) newline into the terminal.
- For any record set, `last`, `since` and `id` agree with each other, and
  no call returns over `read_bytes`.
- Redaction is idempotent: redacting a tool result again changes nothing.

**Stress**
- 10,000 commands and 100 MiB of output in one session: the log stays
  within its cap, the index stays consistent, and the tool answers within
  100 ms.
- `yes` running for a minute in a recorded terminal keeps memory bounded
  and the phone's stream within the existing 4 MiB lag limit.
- 16 terminals across 4 devices recording at once.
- Rapid echo toggling (a program flipping it every millisecond) doesn't
  flood the stream: `modes` is sent at most 20 times a second, always
  ending on the true state.

## Open questions

1. Should the TUI's own terminals, or `telchar serve`'s session
   terminals, write to the same log? The plan: not yet; the phone's
   session terminal only.
2. Should `terminal_log` be allowed without asking? The plan: yes, since
   the user chose to run and record the commands in this session, with
   `terminal_log: deny` to turn it off. Asking once per session is the
   alternative.
3. Should the notice also reach the model mid-turn (a command the user ran
   while the agent works), or only on the next prompt? The plan: next
   prompt only, so a turn's context doesn't change under it.
4. Should the log also expire with age (say 30 days), not only with the
   session?
5. Before building: confirm `tcgetattr` on the master side reports the
   slave's `ECHO` and `ICANON` on macOS as it does on Linux; if not, the
   shell daemon reads them from the slave side, which it holds open.
