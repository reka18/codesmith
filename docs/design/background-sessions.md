# Design: background sessions the phone can start and reopen

Status: **plan, approved by the maintainer on 2026-12-03
([D92](../../DECISIONLOG.md#d92)), with his answers under
[Decided](#decided-2026-12-03). Nothing here is built yet.** The
maintainer settled the brief with the mobile app's team on 2026-12-03 and
confirmed it's his; this is Telchar's side.

## Why

A session lives only while a Telchar process on the Mac holds it: the
TUI, `telchar serve`, or an editor over ACP. So the phone can follow and
drive a session you have open, but it can't reopen one you closed, or
start a new one when you're away from the Mac. The maintainer wants both,
with the Mac's owner deciding, at the Mac, where the phone may start
work.

## What the user sees

1. **`telchar configure`**, a dashboard in the terminal. The first time,
   it offers to install the **host**: a launchd agent (a systemd user
   service on Linux) that starts at login and keeps background sessions
   running. Installing it asks, and says what it installs and how to
   remove it. Closing the dashboard leaves the host running. The dashboard
   shows and edits:
   - **Allowed folders,** where the phone may start sessions: an explicit
     list, each under the home folder, added with path completion. Only
     the dashboard edits it.
   - **Defaults** for a session the phone starts: the model and the agent.
   - **The limit** on background sessions running at once (default 5).
   - **Running background sessions,** live: title, folder, who started it
     (the phone's name, or "reopened"), for how long, and whether a turn
     is running, with **attach** and **stop**.
   - **The host:** installed or not, running or not, with install,
     uninstall and restart.
2. **`telchar attach`** lists the background sessions to pick from, and
   `telchar attach <session>` goes straight in. You get the session's
   ordinary Telchar UI. Detaching leaves it running. tmux is never named.
   **How to detach is always shown:**
   - before attaching, `telchar attach` (and the dashboard) prints
     `Attaching to "<title>". Ctrl-] detaches; the session keeps running.`;
   - while attached, the Telchar UI's own footer says `ctrl+] detach`
     (a background session's UI always shows it, since you only see it
     when attached), and `/help` lists it;
   - after detaching: `Detached. "<title>" keeps running: telchar attach
     <id> to go back.`
3. **On the phone** (with the feature on and the host running):
   - **New session:** pick an allowed folder or any folder under one
     (the app browses them), optionally type a first message. It starts with the dashboard's model and agent, and shows on
     the phone at once.
   - **Reopen** a closed session the phone already has, whatever its
     folder.
   - **Stop** a background session: it closes, and the phone shows it
     closed.
   - Past the limit, starting or reopening is refused with a clear error.
4. **At the Mac:** a notification each time a phone starts or reopens a
   session ("My iPhone started a session in ~/code/app"), and entries in
   the audit log for every start, reopen, stop and refusal.

Background sessions never stop on their own: not when idle, not when the
phone disconnects. They stop when you stop them (dashboard, phone,
`/exit` in an attached session), or when the host stops.

## How it works

### The host

`telchar __host`, run by the service, is one process per user. It:

- runs Telchar's own **tmux** on a private socket in Telchar's runtime
  folder (`-S <runtime>/host/tmux.sock`, the folder 0700), with Telchar's
  own config (`-f`, never the user's `~/.tmux.conf`): no status line, no
  prefix key, mouse off ([never capture the mouse](mouse.md)), true color
  on, `TERM=tmux-256color`, a large history, and one root-table key,
  **Ctrl-]**, that detaches (Telchar's UI doesn't use it, so every Telchar
  key, Ctrl-b included, works as in a terminal);
- starts each background session as a tmux session named by the Telchar
  session id, running the ordinary TUI (`telchar --session <id>` in the
  session's folder, or a new session with the defaults), so attaching
  shows exactly what a terminal would;
- answers the gateway over its own private socket (same token and user
  check as the gateway's control socket): `start`, `open`, `stop`, `list`;
- counts its running sessions against the limit, and refuses past it;
- keeps the list of background sessions in its state file, and after a
  restart, a reboot or a logout reopens the ones that were running; one
  you stopped stays stopped;
- posts the Mac notification (`osascript -e 'display notification …'`
  on macOS; `notify-send` on Linux when it's installed).

The TUI inside tmux is an ordinary Telchar process: it registers its
session with the gateway as an owner, as every TUI does, so the phone
follows and drives it with no new code on that path. The host only starts,
lists and stops them.

**Why tmux and not a headless host:** attaching should give the real UI,
with its scrollback, permission dialogs and keys, and a session should
keep running when the user detaches or closes the terminal. tmux is the
mature way to do exactly that; Telchar's UI isn't a client/server
program, and making it one is a much bigger change.

### Telchar's own tmux

- **Built in Telchar's release** for each platform (macOS arm64 and
  x86_64, Linux x86_64 and arm64) by `scripts/build-tmux.sh`, from pinned
  sources checked by SHA-256: tmux 3.8 with libevent linked in statically;
  on macOS jemalloc too (tmux recommends it there) and the system's
  ncurses; on Linux ncurses too, fully static. Licences (ISC, BSD-3,
  BSD-2, MIT-style) are in `THIRD-PARTY-NOTICES.md`, which ships in every
  tarball.
- **Installed beside Telchar,** at `../libexec/telchar/tmux` relative to
  the binary, the same place for every install: `~/.local/libexec/telchar/
  tmux` (`install.sh`, `telchar upgrade`), the keg's `libexec/telchar`
  (Homebrew), `/usr/libexec/telchar/tmux` (apt). On macOS it's signed and
  notarized with Telchar (`sign-macos.sh`), and `sign-release.sh` checks
  its Developer ID signature as it does the binary's.
- **Trusted because the install was:** it comes in the same tarball as the
  binary, which the install checked (`SHA256SUMS`, minisign). (A hash
  compiled into Telchar was the plan, but signing on the mini changes the
  bytes after the build.) Before running it, Telchar checks it's its own
  file: a regular file, owned by you or root, writable by nobody else.
  `TELCHAR_TMUX` names another tmux, for development.
- **Never on `PATH`, never the user's tmux:** the private socket means a
  tmux the user runs can't see these sessions, and these never touch
  theirs. No Homebrew.

### The gateway's side

- The feature is offered (`sessions_host` in `features`) when the host is
  installed and running and `telchar configure` has been run; otherwise
  the routes answer `hosting_off`.
- The gateway forwards start, open and stop to the host, and grants a
  session the phone started to that phone, in the same transaction as the
  start.
- **[D81](../../DECISIONLOG.md#d81) amended:** a phone sees the sessions
  you showed it with `/mobile`, **plus the sessions it started itself**.
  Other terminal sessions stay hidden. A session one phone started isn't
  shown to your other phones until you type `/mobile` in it, as now.

### The allowed folders

- Kept in `hosting.json` in the data folder (0600), written only by
  `telchar configure`. Each entry is canonical, under the home folder,
  and not the home folder itself; a symlink is resolved when added and
  checked again at every start.
- **No agent can change it, and no phone can approve a change:** writing
  `hosting.json`, the host's state, or the host service file is a hard
  deny for every agent's tools, never asked (asking isn't enough: a
  phone-started session's prompts are answered from the phone, so an
  "ask" would let the phone widen its own reach). The shell check covers
  it as far as it covers any path, best effort. There's no route to read
  or change it but `GET /v1/machine`'s read-only list.
- **A start may be in a listed folder or any folder under one.** It
  checks the requested folder against the list as it is then: its
  canonical path (symlinks resolved) must be inside a listed folder's
  canonical path, so a symlink can't lead out of one. Browsing (below)
  follows the same rule.
  Reopening a session the phone already has doesn't check the list: the
  maintainer allowed reopening "whatever its folder".

### What a phone-started session may do

Everything any session may do under its agent's rules, with the phone as
the only one there to answer: permission prompts and questions go to the
phone (and to the terminal of anyone attached), and the phone can answer
"once", "for this session" or "no", never "always", as today. Secret
files still ask, paths outside the folder still ask, and hard denies stay
denies.

## The wire

Feature `sessions_host`. Additions to the [remote protocol](../remote-protocol.md):

- `GET /v1/machine` adds `hosting` when the feature is on:

  ```json
  "hosting": {"folders": ["~/code/app", "~/code/site"], "limit": 5, "running": 2,
              "model": "provider/model", "agent": "build"}
  ```

  `folders` are shown with `~` for the home folder and sent back as
  shown.
- `GET /v1/hosting/folders?path=~/code/app` lists the folders directly
  inside `path`, which must be a listed folder or under one:

  ```json
  {"path": "~/code/app", "folders": ["docs", "src"]}
  ```

  Sorted; hidden folders (starting with `.`) and symlinks that resolve
  outside the listed folder are left out; at most 500, with
  `"truncated": true` past that. Errors: `folder_not_allowed`,
  `folder_gone`, `hosting_off`.
- `POST /v1/sessions` `{"directory": "~/code/app/src", "text": "…"}` (a
  listed folder or one under it; `text`
  optional; photos as in [Sending photos](../remote-protocol.md#sending-photos)
  later). Answers `201` with the session as `GET /v1/sessions` lists it,
  already granted to this device; its events start on `GET /v1/events`
  with `session_granted`. A first message runs as if sent with
  `POST /v1/sessions/{id}/messages`.
- `POST /v1/sessions/{id}/open`: reopens a closed session this device has.
  `200` with the session. Already running: `200`, nothing changes.
- `POST /v1/sessions/{id}/stop`: stops a background session this device
  has. `200`. A session open in a terminal or editor rather than the host
  isn't stopped from the phone: `not_background`.
- Errors (in the usual error shape):

  | Code | Status | When |
  |---|---|---|
  | `hosting_off` | 409 | `telchar configure` never run, or the host isn't installed or running. |
  | `folder_not_allowed` | 403 | Not a listed folder or under one (or no longer under the home folder). |
  | `folder_gone` | 410 | The folder, or a reopened session's folder, doesn't exist. |
  | `limit_reached` | 429 | The host already runs the limit. The message names it. |
  | `not_background` | 409 | Stop on a session not hosted by the host. |
  | `not_found` | 404 | No such session, or not granted to this device (as today). |

- Audit entries, with the device: `session_started` (folder),
  `session_reopened`, `session_stopped`, `session_refused` (the code).

## Building it

In stages, each a PR, each labelled until it's ready:

1. Telchar's tmux in the release (build, sign, notarize, install,
   hash check), with tests that it never reads the user's tmux config or
   socket.
2. The host and its service, `telchar attach`, and the hard deny on the
   hosting files.
3. `telchar configure`.
4. The gateway routes, the D81 amendment, notifications and audit.

## Decided (2026-12-03)

The maintainer approved the design and answered:

1. **Subfolders too:** the phone may start a session in a listed folder
   or any folder under one, and the app browses them
   (`GET /v1/hosting/folders`).
2. **Reopen after a reboot or logout:** the host reopens the background
   sessions that were running; one you stopped stays stopped.
3. **Ctrl-] detaches.** (Ctrl-b d was considered: Ctrl-b is already a
   Telchar key, for moving left, paging and moving commands to the
   background, so as tmux's prefix it would have needed pressing twice
   in attached sessions.)
4. **Attaching to a session open elsewhere** works, one turn at a time,
   as two terminals do now (as proposed).
