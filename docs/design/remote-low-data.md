# Design: low data mode for a phone

Status: **approved by Ray on 2026-11-29
([D63](../../DECISIONLOG.md#d63), [D64](../../DECISIONLOG.md#d64)), and
built.** The app team confirmed each protocol choice, compression's
included.

A phone on a poor or metered connection should still be able to follow and
drive a session. The app does what it can alone: photos on tap
([light loading](../remote-protocol.md#light-loading)), history in pages,
fewer list checks. Three things need the machine. Each is asked for per
request and named in `GET /v1/machine`'s `features`, so a client that
doesn't ask gets exactly what it got before.

| Feature | What |
|---|---|
| `detail_low` | `?detail=low` on the event streams, the snapshot and `/messages`. |
| `tool_output` | `GET /v1/sessions/{id}/tools/{call_id}/output`. |
| `snapshot_limit` | `?limit=N` on the snapshot. |
| `compression` | Event streams as frames, each event compressed on its own, and coded answers on the two output routes. See [Compression](#compression). |

The protocol's text is in [the protocol](../remote-protocol.md#low-detail);
this says why it's shaped as it is. The requirements are L1 to L23 in
[remote-requirements.md](remote-requirements.md#l-low-data-mode).

## What costs data

In a turn, almost all of what a phone downloads is things it rarely
shows: a command's output as it streams and again whole when it ends, the
model's reasoning, and text in ten small events a second. A file read of
2,000 lines is sent in full to draw a card that shows a few of them.
Opening a session downloads its whole history, with every tool result.

So low detail leaves out what the phone doesn't show, cuts what it shows a
little of, and gives a way to fetch the rest when someone taps.

## The trimmed stream

`?detail=low` on `GET /v1/sessions/{id}/events` and `GET /v1/events`.

**Nothing is renumbered.** The owning process numbers a session's events
once, for everyone. The gateway trims each low stream on its way out, so
every event keeps the epoch, seq, ts and id it has in the full stream. A
low stream is the full one with events left out, cut or merged, and so it
has holes in seq. The client's rule doesn't change: the cursor is the last
id it received, and it applies what's above it. The app team checked
their cursor takes a hole as normal (it does for merged events already).

This is what makes the rest simple. Resuming works the same in both, with
the replay trimmed the same way as the live stream. A cursor from one
detail is good in the other. Two phones can follow one session at
different details. The owner doesn't know low detail exists.

**What's left out:** `tool_output`, `tool_progress`, `reasoning` and
`child_reasoning`.

**Thinking.** The phone still wants to show that the model is thinking.
The first `reasoning` event of a block is sent as `reasoning_start`, with
that event's seq and no text (`child_reasoning_start` for a subagent's).
There's no end event: the phone clears it at that agent's next `text`,
`tool_start` or `done`. A stream that starts inside a block sends the
marker again, since the gateway keeps nothing about a stream that ended;
the phone treats it as it does the first.

**Text** is held for up to half a second per block and sent as one event,
with the last seq and `merged_from`: the shape a replay's merged events
already have, so the phones' reducers take it as it is. Any other event
of the session sends held text first, so order is kept. Text shows up to
half a second later.

**A tool's result** (`tool_end.output`) over 40 lines or 4 KiB is cut to
its first 20 and last 20 lines, each side at most 2 KiB, with a marker
line between saying how much isn't there. It then says `"truncated": true`
and `"full_bytes"`. A cut that wouldn't be shorter isn't made.

**Everything else is as it is in the full stream,** permission requests
with their diffs and questions above all: nothing a person decides on is
cut. A `write` or `edit` call's `input` is whole too. It's often the
largest thing left, but the permission prompt needs its diff anyway;
revisit if it dominates.

### What this changes about rebuilding a turn

[D31](../../DECISIONLOG.md#d31) says a phone that reconnects mid-turn
rebuilds the turn exactly. With low detail that holds between low
clients: one that resumes ends with the same transcript as one that
watched the low stream live. It isn't the full transcript, on purpose.
The full one is in the snapshot once the turn ends, or in a full stream.
Full detail keeps D31 as it was. A phone that switches from low to full
mid-turn reloads the snapshot, since what low left out before its cursor
isn't sent again.

## A tool's output on demand

`GET /v1/sessions/{id}/tools/{call_id}/output?offset=N`, in pages of 64
KiB like a background command's output.

- **A finished call** gives its result's text: what a full `tool_end` has,
  which is what the model was given. A tool that caps its own output is
  capped here too; a background command's whole output stays at the jobs
  route. It's read from the session's stored history, so it works for a
  session nothing has open.
- **A running call** gives what it has streamed so far, from the owning
  process's copy of the running turn, and says `"running": true`. Its
  result can differ from what streamed (an exit status, a trimmed end), so
  offsets don't carry over: when `running` turns false, the phone reads
  again from 0.
- **A subagent's call** is named with `?child=<its session>`, as the
  event's `child` named it. The machine checks the child belongs to the
  session the device has a grant for, so the parameter can't reach
  another session's output.

Any grant reads it, as it reads the snapshot that has the same text.

**Cost on the machine.** A finished call is found by reading the
session's records (without the blob store's bytes) and looking for the
result with that id, on every page. That's the same read a snapshot
does. If it shows up as slow on long sessions, the store can index
results by call id.

## The recent-history snapshot

`GET /v1/sessions/{id}?limit=N` gives the newest N messages (0 to 500)
with `more`, so opening a session doesn't download all of it. Older ones
come from `/messages?before=`. `limit=0` gives the session's state alone:
a cheap refresh. The cursor is the same whatever the limit, so a running
turn still comes from the stream.

`?detail=low` on the snapshot and on `/messages` cuts each tool result as
the stream cuts `tool_end`, and gives a reasoning part as `{"bytes": N}`,
without its text or the provider's state (a signature, encrypted
reasoning), which can be large and which a phone never uses. A running
turn's `partial` is cut the same way.

`limit`, `media=meta` and `detail=low` combine in any order.

## Compression

**The rule (D64): one compression unit never holds more than one event,
or what one event would carry.** A single compressed stream would mix
what the session shows with text someone else may have written (a web
page, a file in a repository), and the sizes of what's sent are visible
to the relay and the network: the CRIME and BREACH kind of leak. Ray
doesn't accept that, opt-in or not.

What follows from it, as built (the wire format is in
[the protocol](../remote-protocol.md#compression)):

- **Event streams as frames instead of SSE** when the client asks
  (`Accept: application/x-codesmith-events-1`): a flags byte, a 3-byte
  length and a payload, each event one zstd frame of its own. The encoder
  keeps nothing between events, so an event's bytes are the same wherever
  it comes in a stream; a test holds that. SSE with base64 inside was the
  other way to do it. It keeps one parser, and gives a third of the gain
  back on the text events that are most of a low stream; the app team
  chose frames.
- **A fixed dictionary.** An event is mostly its envelope: keys, and ids
  the last event had too. Compressed alone it barely shrinks. The
  dictionary is 8 KiB, trained with zstd's trainer on made-up events that
  the real numbering code put in their envelopes (so the keys are in the
  order real events have them), with made-up ids and words. Nothing from
  a session is in it. It's a file in the repository with its hash in the
  protocol, and the apps pin a copy. The media type's `-1` versions it
  with the framing: a new dictionary is a new type.
- **A client refuses** unknown flag bits, a length over 1 MiB, and a zstd
  frame that doesn't say its size or says more than 1 MiB, before
  decoding. So a frame can't make a phone allocate more than an event's
  limit.
- **Whole answers** are compressed (`Accept-Encoding`, zstd or gzip) only
  where the answer is one call's output: the tool output route above and
  the jobs output route. That's the unit a `tool_end` event is.
- **The snapshot, `/messages`, the list and the diff aren't compressed.**
  Each mixes sources. Per part, the unit is small and the gain is about
  half after base64; `limit` and low detail cut far more. The app team
  will measure on a phone before asking for more.

zstd and flate2 were already in the build, so this adds no dependency.

### What it saves

Measured in the tests, on made-up content, which compresses better than
real prose and code will:

| | As SSE | As frames |
|---|---|---|
| The scripted test turn, full detail (77 events) | 25,271 bytes | 7,251 (29%) |
| The same turn, low detail (17 events) | 10,035 bytes | 2,601 (26%) |
| A text delta (the fixture's) | about 200 bytes | 79 |
| Half a second of merged text (the fixture's) | about 270 bytes | 124 |

Low detail and frames together carry that turn in a tenth of what the
full SSE stream takes. On events the dictionary wasn't trained on, frames
are 41% of the JSON's size with the dictionary and 69% without it. A page
of terminal output shrinks by 8 times or more.

## Tests

- **The cut:** bounded property tests over random text (lines, long
  lines, multi-byte characters): the result is never longer than the
  original, each side is within its limit, the head is a prefix and the
  tail a suffix, and it's valid UTF-8.
- **The stream:** each left-out type; the marker once per block, per
  agent, and again on a resume; merged text with its seqs, flushed by
  other events and by the clock; holes; a cut `tool_end`; many sessions
  on `GET /v1/events`; a resumed low stream ends with the transcript of a
  live one, cut at every point; an event that's already been cut at
  1 MiB.
- **The output route:** a stored result in pages, across multi-byte
  characters; a running call, then its result; a subagent's call; another
  session's id as `child` (404); an undone turn (404); a closed session;
  bad offsets.
- **The snapshot:** every `limit`, `more`, the cursor unchanged, with a
  running turn, with `media=meta` and `detail=low`, bad values (400).
- **Security:** no grant is 404 on every new route and parameter; a
  `child` outside the session is 404; low detail never trims a
  permission request or a question.
- **Stress:** a turn of thousands of events through a low stream, and a
  slow reader that's dropped and resumes.
- **End to end:** the real binary, a phone following in low detail, then
  fetching a call's whole output.
- **Frames:** a frame's layout; every made-up event round trips, however
  the stream's bytes are cut into reads; an event's bytes don't depend on
  what came before it, including after a planted guess at a secret;
  everything a client must refuse, with a frame that says it decodes to
  more than the limit; random bytes never panic the reader; the
  dictionary's hash; the shared fixture.
- **Coded answers:** only the two output routes, only when asked, only
  when it helps; every other route with `Accept-Encoding` comes plain; a
  request with `Content-Encoding` is refused.
