# Background sessions

Background sessions keep running when no terminal or editor has them
open, so your phone can start a session, or reopen one you closed, while
you're away from the Mac ([D92](../DECISIONLOG.md#d92)).

> Being built in stages. This page describes what's in place so far:
> Telchar's own tmux, the host and `telchar attach`. Setting the host up
> (`telchar configure`) and the phone's part come next.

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

The host's process is `telchar __host`, which the login service runs.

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

A background session shows on the phone with `owner: "background"` in
[the remote protocol](remote-protocol.md#sessions), so the app can offer
Stop. Starting and reopening sessions from the phone come with the next
stage.

## What no agent can change

The hosting settings, the host's list and folder, its login service and
Telchar's own tmux are never changed by an agent's tools or commands,
even with approval: a phone-started session's questions are answered from
the phone, so a request that asks wouldn't be enough to keep a phone from
widening its own reach. See [Permissions](permissions.md#the-hosts-files).
