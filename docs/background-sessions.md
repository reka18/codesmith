# Background sessions

Background sessions keep running when no terminal or editor has them
open, so your phone can start a session, or reopen one you closed, while
you're away from the Mac ([D92](../DECISIONLOG.md#d92)).


## `telchar configure`

```sh
telchar configure
```

A dashboard in the terminal where you set up what the phone may do. The
first time, it offers to install the host's **login service**: a launchd
agent on macOS (`~/Library/LaunchAgents/com.skepticdogsoftware.telchar.host.plist`),
a systemd user service on Linux (`~/.config/systemd/user/telchar-host.service`).
It runs `telchar __host` at login, and again if it fails. It gets the
`PATH` of the terminal you installed it from, so background sessions find
the same tools a terminal session does.

The dashboard shows and changes:

- **Host:** installed or not, running or not. Enter installs it, `r`
  restarts it (background sessions keep running), `u` uninstalls it (the
  background sessions running stop, and it says so first).
- **Folders:** where the phone may start sessions, each under your home
  folder (not the home folder itself). A session may start in a listed
  folder or any folder under one. Tab completes as you type a folder; `d`
  removes one. With none listed, the phone can't start sessions.
- **Model** and **Agent:** what a session the phone starts begins with.
  Type to filter the list; the first choice leaves it to Telchar's
  default.
- **Limit:** how many background sessions may run at once (`-` and `+`,
  1 to 50, 5 at first).
- **Running:** the background sessions running now: title, folder, the
  phone that started it (or "this Mac"), and for how long. Enter
  attaches (saying how to detach first, as `telchar attach` does), `s`
  stops one.

Changes are saved as you make them, in `hosting.json` in the data folder
(readable only by you). `q` closes the dashboard; the host keeps
running. Only the dashboard writes `hosting.json`; no agent can.

Listed folders are checked again at every start, symlinks resolved, so a
folder that later becomes a symlink out of your home folder allows
nothing.

## The host

A background session runs in the **host**: Telchar's own tmux, on a
private socket, with Telchar's own config. It's the tmux that ships with
Telchar (`../libexec/telchar/tmux` beside the binary); it never reads your
`~/.tmux.conf`, never shows up in a tmux you run, and never touches one.
Each background session is the ordinary Telchar UI, running in the
session's folder.

The host keeps a list of its background sessions in the state folder
(`host/sessions.json`), so after a restart, a reboot or a logout it
reopens the ones that were running. A session you stopped stays stopped.
Background sessions never stop on their own.

The host's process is `telchar __host`, which the login service runs
(`telchar configure` installs it). Its output goes to `host/host.log` in
the state folder.

## `telchar attach`

```sh
telchar attach            # list the background sessions, pick one
telchar attach ses_1a2b   # straight in (the start of the id is enough)
```

You get the session's own Telchar UI, as a terminal would show it.

- **Ctrl-] detaches** and leaves the session running. Telchar says so
  before attaching (`Attaching to "fix the login page". Ctrl-] detaches;
  the session keeps running.`), its footer shows `ctrl+] detach` the whole
  time, and after you detach it says how to come back.
- **`/exit` (or `exit`) stops the session,** as it closes any session. The
  host drops it from its list, so it isn't reopened.
- Every Telchar key works as usual inside: nothing is taken for tmux but
  Ctrl-]. The mouse works too (wheel, drag to select).
- Attaching to a session that's also open in another terminal works; the
  two take turns, as two terminals on one session always do.

## On the phone

With the host installed and running, and at least one folder allowed in
`telchar configure`, the phone can:

- **Start a session** in an allowed folder or any folder under one (the
  app browses them), optionally with a first message. It starts with the
  dashboard's model and agent, and shows on that phone at once. Your
  other phones see it once you type `/mobile` in it.
- **Reopen** a closed session the phone already has, whatever its folder.
- **Stop** a background session. A session open in a terminal or editor
  isn't stopped from the phone.

Past the limit, starting or reopening is refused, and the phone says how
many run. Each start and reopen posts a notification on the Mac ("My
iPhone started a session in ~/code/app"), and starts, reopens, stops and
refusals go in the remote-access audit log.

The gateway asks the host over the host's own socket, in its private
folder; the host decides, by the allowed folders as they are at that
moment, and starts the session with the host's environment. The wire is
in [the remote protocol](remote-protocol.md#background-sessions).

## What no agent can change

The hosting settings, the host's list and folder, its login service and
Telchar's own tmux are never changed by an agent's tools or commands,
even with approval: a phone-started session's questions are answered from
the phone, so a request that asks wouldn't be enough to keep a phone from
widening its own reach. See [Permissions](permissions.md#the-hosts-files).
