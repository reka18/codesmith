# Requirements: remote access from a phone

Status: **agreed with the Telchar team on 2026-11-26, with Ray's
answers to the open questions recorded.** Nothing here is built yet, and
nothing will be until Ray approves building. The app team confirmed every **Changed** item and
added the requirements marked **(app)**, which the phones already depend on.

This is the checklist Telchar must meet for remote access. The reasons and
details are in [remote.md](remote.md); the app team's original request is
telcharmobile-dev's upstream brief of 2026-11-25. Each requirement has an
id, so commits, tests and messages can refer to it. Where a requirement
differs from the brief, it's marked **Changed** and says how. The app team
must confirm each of those before building starts.

Words: **must** is required for the phase to ship. A **device** is a paired
phone or other client. The **gateway** is `telchar __remoted`.

## G. General

| Id | Requirement |
|---|---|
| G1 | Nothing opens a socket, contacts a relay or calls a push endpoint until the user runs `/mobile` or `telchar remote start` (**changed** 2026-12-01, [D81](../../DECISIONLOG.md#d81): there's no `telchar remote pair`), or sets `remote.enabled: true`. A test checks this with the network blocked. |
| G2 | Remote access is behind the cargo feature `remote`. It's on in release builds, and the workspace builds and passes its tests without it. |
| G3 | Telchar contains no payment, subscription or licence logic. |
| G4 | The protocol is public: `docs/remote-protocol.md` describes every route, status, event and signed byte string, and `docs/remote-protocol.schema.json` gives a JSON Schema for every body. |
| G5 | Every `remote.*` setting is read only from the user's global config. A `remote` key in a project config has no effect and gets a warning. |
| G6 | **Changed** 2026-11-29 ([D50](../../DECISIONLOG.md#d50)). `/mobile` may ship in a release once one Skeptic Dog relay exists (G7). `relay-us` is live, and that's enough; other regions, `relay-eu` first, are added to the default list when they exist. |
| G7 | **Changed** (brief: n0's preset is the default). `remote.relay: "default"` means Skeptic Dog's relays only, never n0's public ones. Development builds may use n0's preset. A relay URL means that one relay; `"none"` means direct addresses only. |

## I. Identity and the gateway

| Id | Requirement |
|---|---|
| I1 | The machine key is `remote-key` in the data folder: 32 raw ed25519 secret bytes, mode 0600, made on first use and written atomically. |
| I2 | The node id is iroh's `Display` of the public key (64 lower-case hex characters). `telchar remote id` prints it. |
| I3 | The gateway is one per user per machine, with a lock file and a 0700 runtime folder, and takes over from an older version on upgrade. |
| I4 | The gateway runs while any device is paired and `remote.enabled` is on. `telchar remote stop` ends it, and `telchar remote status` reports it. |
| I5 | **Changed** 2026-12-01 ([D79](../../DECISIONLOG.md#d79)): the names are Telchar's from 1.0.0, and the ones before are refused. The endpoint accepts the ALPNs `telchar/pair/1` and `telchar/remote/1`. Any other ALPN is closed with error code 2. |
| I6 | On `telchar/pair/1`, a connection with no pairing code live is closed with error code 3. |
| I7 | On `telchar/remote/1`, only a paired, unrevoked device key is accepted; any other is closed with error code 1. Revoking a device closes its open connections at once. |
| I8 | Each bidirectional stream carries one HTTP/1.1 request and its response. There's no `Authorization` header, `Host` is ignored, and a request with an `Origin` header is refused. |
| I9 | The TUI, `telchar serve` and ACP register their sessions with the gateway over a Unix socket, authenticated by a token in a 0600 file plus a peer uid check. |
| I10 | State is in `remote.db`: devices, grants, the audit log, push tokens and unlock keys. |
| I11 | The direct addresses include a tailnet (`100.x`) address when there is one, with a test. The link carries one ([D80](../../DECISIONLOG.md#d80)). |

## P. Pairing

| Id | Requirement |
|---|---|
| P1 | **Changed** 2026-11-29 ([D62](../../DECISIONLOG.md#d62)), and 2026-12-01 ([D81](../../DECISIONLOG.md#d81), superseding D62's "says it's gone"): a phone pairs only from a session, with `/mobile` (no phone paired yet) or `/mobile pair` (always). `telchar remote pair`, its `--session`, `--all` and `--watch`, and `/mobile all` and `/mobile watch` are removed: unknown commands and arguments. With a phone paired, `/mobile` in a session gives every paired phone a grant on it at once, with no QR code and nothing asked on the phone, and says `This session now shows on "<name>".` (each name, with several). Pairing starts the gateway if needed, wait up to 5 s for the home relay, and show a QR code with Unicode half-blocks, a quiet zone and error correction level L; where the terminal shows images, as a PNG 24 cells wide instead ([D78](../../DECISIONLOG.md#d78)). The mouse is never captured. |
| P2 | Under the QR: the machine name, the session title, a countdown, and the `telchar://pair?…` link as text under a copy key. |
| P3 | The link is `telchar://pair?v=1&n=&r=&a=&m=&s=&c=` exactly as in the brief's A4, with every value percent-encoded using RFC 3986 unreserved characters only. Its builder passes the app's published test vectors. **Changed** 2026-12-01 ([D80](../../DECISIONLOG.md#d80)): `a` carries at most three addresses (a LAN IPv4, a Tailscale address, a second LAN interface's), and the claim's answer gives the full list as `machine.addrs`. |
| P4 | The pairing code is 16 bytes from the OS RNG as base64url without padding, valid 180 s, single use, one live code per gateway, and replaced when it expires until the dialog is closed. |
| P5 | `POST /v1/pair/claim {code, device: {name, platform}, push?, unlock_key?}`. The device id is the connection's node id, never the body. The name has control characters stripped and is cut to 64 characters. Statuses as in the brief's A5. |
| P6 | **Changed** (brief: one global limit). The claim rate limit is per device key: more than 5 bad claims in 60 s lock that key out for 5 minutes (429), and a locked key's claims don't burn the live code. |
| P7 | **Changed** (brief: the code's last four characters; 2026-12-01, [D79](../../DECISIONLOG.md#d79): the prefix is Telchar's from 1.0.0, with new vectors). The check code shown on both screens is derived from SHA-256 over `"telchar-pair-check/1\n" + code + "\n" + machine id + "\n" + device id` (ids lower-case hex). It has 12 digits (Ray, 2026-11-26): the first 8 bytes as a big-endian u64, mod 10^12, zero-padded, shown `ddd ddd ddd ddd`. It must match the app's vectors (P11). |
| P11 | Telchar's link builder and check code pass the app's `transport/fixtures/pairing.json`: every valid link parses and round-trips, and every check-code vector matches For example:<br>• code `pn00cOpwBxfLmPR62H1EaQ`, machine `aa980150be84faa3788d7d170f02984f084bcaeb6871fe1fe7805ff2505a375c`, device `f8820d751e90d88eca3b848440efc98ae226f1552a6fb5c76c7ad09c96832dc6` gives `301 031 044 091`;<br>• the same code and machine with device `2862abb1…2dc6` give `303 186 440 695`;<br>• code `0123456789abcdef_-xy`, device `65b2276e47` followed by 54 zeros, gives `056 876 694 969`.<br>The full ids are in pairing.json. |
| P8 | The terminal asks `Allow "<name>" (<platform>, <10-hex short id>) to control "<session>"?`, with the check code, and `[y] yes [n] no`. **Changed** 2026-11-29 ([D62](../../DECISIONLOG.md#d62)): there's no `[w] watch only`. **Changed** 2026-12-01 ([D81](../../DECISIONLOG.md#d81)): there's no `[a] all sessions` either; `a`, `all` and `w` refuse like any answer but `y` or `yes`. A paired device's prompt says "(paired device)" and adds only the new grant. |
| P9 | Only `y` or `yes` allows. Enter alone, `n`, Esc, anything else or 90 s without an answer refuses. (**Superseded** 2026-12-01 by [D81](../../DECISIONLOG.md#d81): `a` asked a second time, `Type "all" to confirm`.) |
| P10 | The confirmation is read from the controlling terminal, never stdin. With no terminal, or a piped answer, pairing refuses. |

## S. Sessions, events and mirroring (Phase A)

| Id | Requirement |
|---|---|
| S1 | The read routes are those in the brief's A6, with payloads following `telchar serve`'s. |
| S2 | Every route checks the device's grant. A session without a grant answers 404, never 403. `/v1/sessions` lists only granted sessions. **Changed** 2026-12-01 ([D81](../../DECISIONLOG.md#d81)): a grant is always on one session (no `*`); a session `/mobile` shares shows on `GET /v1/events` as a `session_granted` event. |
| S3 | A granted session no process holds shows `owner: "closed"`, read-only, with its history from the store. |
| S4 | **Changed** (brief: no epoch). Every event has the envelope `{v, epoch, seq, session, turn, ts, type}`, where `epoch` is random per owning process. The SSE id is `<epoch>:<seq>`. |
| S5 | `Last-Event-ID` replays from a per-session buffer of 2,000 events or 4 MiB. A different epoch, or a gap older than the buffer, gets one `reset`. |
| S6 | Open permission requests and questions are sent again when a client connects, as first sent but without an SSE id. **Changed** 2026-11-30 with the app team (their #97, [D71](../../DECISIONLOG.md#d71)): a client applies such a `permission` or `question` without moving its cursor, or reloads when its envelope names another epoch, and shows a prompt once by its id. Any other event without an id is still placed by its envelope. |
| S7 | The new event types are `turn_start` (with origin), `user_message` (including prompts typed in the terminal), `prompt_resolved`, `config`, `queued` and `reset`. |
| S8 | Text and reasoning deltas are merged to at most 10 a second per stream, and a `: ping` heartbeat is sent every 15 s. |
| S9 | A prompt shows in the terminal and on every control device at once. The first answer wins, and every side gets `prompt_resolved`. |
| S10 | A key press answers only the prompt that was on screen when it was pressed, and terminal input is ignored for 300 ms after a prompt appears or is replaced. |
| S11 | In the terminal, a turn a device started shows `📱 From <device name>`. |
| S12 | **(app)** `GET /v1/sessions` items include at least `id`, `title`, `agent`, `model`, `directory` and `busy` (a JSON boolean), so a phone can check whether a session is busy without downloading its transcript. `GET /v1/sessions/{id}` has `busy` as a JSON boolean and `messages` in serve's record format: a role, then parts with a type and data (text as a string or `{text}`; `tool_call {id, name, input}`; `tool_result {id, name, content, is_error}`). |
| S13 | **(app)** Events carry at least these fields: `text.delta`, `reasoning.delta`, `tool_start {id, name, input}`, `tool_output {id, delta}`, `tool_end {id, output, error}`, `permission {id, action, resources[], title}`, `notice.message`, `retry.error`, and `done.error` (null or absent when clean). Every boolean is a JSON boolean, never a string. |
| S14 | **(app)** No event's serialised size exceeds 1 MiB. A larger `tool_output` delta or `tool_end` output is cut with a truncation marker, and the full text can be fetched later. (The phones end a stream on a line over 8 MiB or an event over 16 MiB.) |
| S15 | **(app)** `prompt_resolved.id` is the same id as the `permission` or `question` event it resolves. |
| S16 | **(app)** `GET /v1/machine` includes `features`, a list of what this machine supports, such as `session_reply`, `terminal` and `push`. The phones hide what isn't listed. |

### Reconnecting mid-turn

Agreed with the app team on 2026-11-27; it needs Ray's approval. These
rules let a phone that reconnects during a turn rebuild it exactly.

| Id | Requirement |
|---|---|
| S17 | **(app)** `seq` rises per session across turns, and `session` is set on every event, including the session's own. |
| S18 | **(app)** `GET /v1/sessions/{id}` returns `epoch`, `events_seq` (the last seq whose effect is in the response) and `turn: {id, start_seq} \| null` for the running turn. The owner builds the response and reads `events_seq` under the same lock that appends events, so no event is both in the snapshot and after `events_seq`, or in neither. Stored history covers finished turns, so a running turn's events all come after `events_seq`. |
| S19 | **(app)** The buffer always keeps every event from the running turn's `turn_start` on, up to **8 MiB** per session. Finished turns keep the S5 limit. To stay under the cap, consecutive `text`, `reasoning` and `tool_output` deltas of one block are merged into one event. It keeps the last seq and says `"merged_from": <first seq>`. Nothing else is ever merged or dropped. A resume seq always falls on an event boundary. |
| S20 | **(app)** A running turn over 8 MiB after merging: a resume gets `reset` with `"reason": "turn_too_large"`. `GET` then also returns `turn.partial` (the turn so far, in serve's message format) and `turn.partial_seq`, to subscribe from. A reconnect therefore never loops on `reset`. |
| S21 | **(app)** A replayed event has the same seq as the original, so a client that skips seqs it has already applied never applies `done` twice. `session_status {busy: false}` (C10) carries a seq too. |
| S22 | The tests check that a client which GETs mid-turn and subscribes from `events_seq` (or `partial_seq`) rebuilds the same transcript as one that watched live. They cut it before `turn_start`, before the first text, mid-text, mid-tool, during a permission prompt, and just before and after `done`. They also cover a turn longer than the S5 ring, an oversized turn, a new epoch, and `done` never applied twice. |
| S23 | **(app)** Pinned with the app team on 2026-11-28. `turn` is always present in `GET /v1/sessions/{id}`: `null` when idle, `{id, start_seq}` while a turn runs. `events_seq` is 0 for a session with no events, because seqs start at 1. `merged_from` is a top-level field of the merged event, beside the envelope fields. `reset` always carries a reason, `{"type": "reset", "reason": "epoch" \| "gap" \| "turn_too_large"}`, and a client treats an unknown reason as a reload. |
| S24 | **(app)** The conformance fixture `transport/fixtures/remote_events.json` is owned by the app team, like `pairing.json`. It holds scripted turns, the S22 cut points, and the transcript each reconnect must rebuild, plus the client cursor's decision table, the snapshot plans and the reload back-off. Telchar's S22 tests run a copy, pinned to the app repo's merged commit and hash (first published on the app repo's `m1-resume` branch, PR #27). A change to it is agreed by both sides. |
| S25 | **(app)** From the app team's fixture review on 2026-11-28. A turn's id is unique across epochs as well as within one, for example `trn_<epoch>_<n>`, because the apps key a turn by `epoch:turn`. A replay of a running turn includes its original `permission` and `question` events, not only S6's re-send of the open ones, so the apps can restore those cards with their answers. A `user_message` for a prompt a device sent carries the text exactly as sent. |
| S26 | **(app, later)** `POST /v1/sessions/{id}/messages` may take an optional `client_id`, which the `user_message` for that prompt echoes, so an app can match its own prompt exactly. Not needed for M1. |

## E. Errors

| Id | Requirement |
|---|---|
| E1 | **(app)** Every `/v1` error body is `{"error": {"code": "...", "message": "..."}}`, never serve's `{"error": "string"}`. |
| E2 | **(app)** **Changed** 2026-11-29 ([D62](../../DECISIONLOG.md#d62)): `forbidden_scope` is gone. The codes are `bad_request` (400), `not_found` (404), `pairing_refused` (403), `busy` (409), `code_expired` (410), `too_large` (413), `rate_limited` (429), `unlock_required` (401), `unlock_failed` (401) and `unlock_locked` (429). New codes may be added; clients treat an unknown code by its status. |
| E3 | **(app)** A reply to a permission request or question that is no longer open (answered elsewhere, or timed out) answers 404 `not_found`. |

## C. Control (Phase B)

| Id | Requirement |
|---|---|
| C1 | The control routes are those in the brief's Phase B. A message answers 202 with its turn id at once, or 409 `busy`. |
| C2 | A permission reply may be `once`, `session` or `reject`. `always` is refused with 400. |
| C3 | A control device may switch agent, model and effort; a change takes effect at the end of the turn. The config logic moves from ACP into core. |
| C4 | A control device may run slash commands, including ones that expand to shell commands, which still go through the normal permission checks. Slash command expansion moves into core. |
| C5 | A control device may approve reads of secret-guarded files. |
| C6 | `permission` events carry `origin`, and for edit, write and patch, a unified diff of at most 256 KiB. |
| C7 | `remote.prompt_timeout` (default `30m`, `0` forever) replaces serve's fixed 30 s refusal for sessions with a grant (every grant is control, C8). |
| C8 | **Changed** 2026-11-29 ([D62](../../DECISIONLOG.md#d62)) (was: a `watch` device gets 403 `forbidden_scope` on every control route). There's one kind of grant: a paired phone controls the sessions it's granted. No route answers 403 for a grant; a session without one is 404 (S2). `scope` stays on the wire, always `control`. A `watch` grant left in remote.db is deleted on open with a `grant_removed` audit entry, never turned into control. |
| C10 | **(app)** When a session actually goes idle, its stream gets `session_status {busy: false}`, also when an abort's `done {error: "aborted"}` was sent before the turn had stopped. (Today serve can send that `done` while the session still reports busy, and sends nothing when it finally stops, so the phones poll.) |
| C9 | Never offered to devices: shell commands outside a turn, fork, delete, archive, the environment, and editing saved permission rules. |

## T. The remote terminal (Phase B2)

**Changed** (brief: no terminals). Ray added remote terminals, protected by an
unlock.

| Id | Requirement |
|---|---|
| T1 | A control device may open an interactive terminal in the session's directory: at most 4 per device and 16 per machine. `remote.terminal: false` turns them off. **Changed** 2026-11-29 ([D62](../../DECISIONLOG.md#d62)): no `watch` case; every device with a grant on the session may open one, within the limits and the unlock. It's a plain terminal, like serve's session terminals: its shell doesn't run under the session's permission rules, and the unlock is its protection (Ray, 2026-11-26). |
| T2 | Routes: `POST`/`GET /v1/sessions/{id}/terminals`, `PUT`/`DELETE /v1/terminals/{pty}`, and an attach upgrade carrying framed data, resize, cursor and exit messages. |
| T3 | With `remote.terminal_unlock` on (the default), every open needs an unlock, checked on the machine. One unlock covers one terminal. `remote.terminal_unlock: false`, set only in the global config, turns it off. |
| T4 | Passkey: the claim may carry `unlock_key: {alg: "ES256", spki}`, where `spki` is standard base64 with padding of the DER SubjectPublicKeyInfo. It's a P-256 key in the Secure Enclave or Android Keystore that needs biometrics or the device credential for each signature, separate from the iroh key. It's replaced only by pairing again. |
| T5 | Password: set only at the machine's terminal with `telchar remote password`, stored only as an Argon2id hash. |
| T6 | An open without an unlock answers 401 `{"error": {"code": "unlock_required", "message"}, "challenge": "<base64url, 32 bytes>", "expires_in": 60, "methods": [...]}`, with the challenge fields at the top level and `methods` listing only the methods set up. With none, the message says how to set one up. |
| T6a | A wrong signature or password answers 401 `unlock_failed`. |
| T7 | A passkey signature is DER ECDSA P-256 over SHA-256 of the exact bytes in remote.md (`telchar-terminal-unlock/1`, purpose, machine, device, session, pty or `-`, challenge). |
| T8 | A challenge is single use, expires in 60 s, and is bound to its purpose, device, session and pty. |
| T9 | Ten failed unlocks in a row lock terminals for that device for 5 minutes (Ray, 2026-11-26). While locked, an open answers 429 `{"error": {"code": "unlock_locked", "message"}, "retry_after": <seconds>}`. |
| T10 | Reattaching from the device that opened the terminal needs no new unlock. Any other device unlocks with purpose `attach`. |
| T11 | Opening, closing, attaching, unlocks, failures and lockouts are audited. What's typed, passwords and signatures never are. |

## N. Push wake-ups (Phase C)

| Id | Requirement |
|---|---|
| N1 | Push turns on with `/mobile`, and its first run says so. `remote.notify: "connected-only"` turns it off. |
| N2 | `PUT /v1/push {kind, token}` stores the device's opaque token. |
| N3 | When a granted session needs an answer, or a turn ends or fails, and a device has no open connection, the gateway posts a wake-up to `remote.push_endpoint`. |
| N4 | A wake-up never contains content: no titles, code or commands. |
| N5 | **Changed** (brief: a signature over "the JSON without sig"). The body adds a 16-byte `nonce`, and `sig` is ed25519 by the machine key over the exact bytes in remote.md (`telchar-push/1`, machine, kind, ts, nonce, sealed token). |
| N6 | The push endpoint (the app team's service) must refuse a `ts` more than 5 minutes off and a nonce already seen in that window. |

## X. Protection from the agent

| Id | Requirement |
|---|---|
| X1 | `remote-key`, `remote.db` and everything in the gateway's runtime folder get the built-in secret-file guards, which always ask. |
| X2 | The agent's `telchar remote …` shell commands always ask, except `id` and `status`. |
| X3 | Pairing can't be confirmed from the agent's shell (P10). |

## U. Audit and management

| Id | Requirement |
|---|---|
| U1 | Every device action is audited (prompt sent, permission reply, abort, config change, undo, grant change, pairing, terminal events), never content. |
| U2 | `/mobile devices`, `/mobile log [DEVICE]`, `/mobile revoke DEVICE`, `/mobile off` (**changed** 2026-12-01, [D81](../../DECISIONLOG.md#d81): no `/mobile all`; `/mobile pair` pairs another phone), and the matching `telchar remote` subcommands. |

## L. Low data mode

Asked for by the app team on 2026-11-29 and approved by Ray the same day
([D63](../../DECISIONLOG.md#d63), [D64](../../DECISIONLOG.md#d64)); the
app team confirmed each of L1 to L17, and L20 to L23. The reasons are in
[remote-low-data.md](remote-low-data.md).

| Id | Requirement |
|---|---|
| L1 | Each part is asked for per request and listed in `features`: `detail_low`, `tool_output`, `snapshot_limit` and (later) `compression`. A request that doesn't ask gets what it got before. |
| L2 | `?detail=low` on `GET /v1/sessions/{id}/events`, `GET /v1/events`, `GET /v1/sessions/{id}` and `GET /v1/sessions/{id}/messages`. Left out means full; any other value is 400. |
| L3 | A low stream is the full stream with events left out, cut or merged. Nothing is renumbered: every event keeps its epoch, seq, ts and id, so a low stream has holes in seq. |
| L4 | `Last-Event-ID` works the same in both details, the replay is trimmed as the live stream is, and a cursor from one detail is good in the other. What low left out before the cursor isn't sent again. |
| L5 | A low stream leaves out `tool_output`, `tool_progress`, `reasoning` and `child_reasoning`. |
| L6 | The first `reasoning` event of a block is sent as `reasoning_start` (`child_reasoning_start` with `child` for a subagent's), with that event's seq and no delta. The block ends at that agent's next `text`, `tool_start` or `done`. A stream that starts inside a block sends the marker again. |
| L7 | `text` and `child_text` deltas of one block are held up to 500 ms and sent as one event, with the last seq and `merged_from` the first. Any other event of the session sends held text first. |
| L8 | A `tool_end` whose `output` is over 40 lines or 4 KiB has it cut to the first 20 and last 20 lines, each side at most 2 KiB (at a whole character), with one marker line `[… N bytes not sent]` between, and says `"truncated": true` and `"full_bytes"`. A cut that wouldn't be shorter isn't made. |
| L9 | Every other event is as in the full stream: `tool_start` with its whole `input`, `permission` with its `diff`, `question`, `prompt_resolved`, `done` and the rest. |
| L10 | **Changes S22 for low detail.** A low client that resumes ends with the same transcript as a low client that watched live, not as a full one. Full detail keeps S22. |
| L11 | `GET /v1/sessions/{id}/tools/{call_id}/output?offset=N` answers `{output, offset, next, more, running, error}`: up to 64 KiB from byte `offset`, at whole characters. Any grant may read it. |
| L12 | A finished call gives its result's text, as a full `tool_end.output` has it, read from the stored history, for a closed session too. |
| L13 | A running call gives what it has streamed, with `"running": true`. Offsets don't carry over to its result: when `running` turns false the client reads again from 0. When a very large turn no longer keeps the start of what streamed, the answer's `offset` says where its text starts. |
| L14 | A subagent's call is named with `?child=<its session>`. The machine checks the child belongs to the granted session. 404 for a call that isn't the session's, or whose turn was undone. |
| L15 | `GET /v1/sessions/{id}?limit=N` gives the newest N stored messages, N from 0 to 500, with `more`. Without `limit`, all of them. The cursor (`epoch`, `events_seq`, `turn`) doesn't depend on it. |
| L16 | With `detail=low`, the snapshot, `/messages` and `turn.partial` cut each `tool_result`'s text as L8 does, and give a reasoning part as `{"bytes": N}` without its text or the provider's state. |
| L17 | `limit`, `media=meta` and `detail=low` combine in any order. |
| L18 | Low detail never trims what a person decides on: a permission request, its diff, a question. |
| L19 | No compression unit holds more than one event, or what one event would carry (D64). |
| L20 | `Accept: application/x-telchar-events-1` on an events route gives the stream as frames: a flags byte (bit 0: a zstd frame; bit 1: no id), a 3-byte big-endian length, and the event's JSON, each event compressed on its own at level 3 with the fixed dictionary, its size in the frame's header, sent as it is when that's no smaller. A length of 0 is a ping. The answer's content type says which came. |
| L21 | The dictionary is a file in the repository, made from the protocol's shapes with nothing from a session, with its SHA-256 and id in the protocol. The media type's version covers the framing and the dictionary together. |
| L22 | `Accept-Encoding` (zstd, gzip, with `q`) is honoured only on `tools/{call_id}/output` and `jobs/{jid}/output`, for a 200 answer of 1 KiB or more that coding makes smaller. Every other answer comes as it is. A request with `Content-Encoding` is 400. |
| L23 | A fixture, `remote_frames.json`, has sample events with their frames and frames a client must refuse. Decoding is pinned, not an encoder's bytes. |

## What Telchar needs from the app

| Id | Requirement |
|---|---|
Status as the app team reported it on 2026-11-26.

| Id | Requirement | Status |
|---|---|---|
| M1 | Pin the machine's node id from the QR, and dial only that key. | Done, tested |
| M2 | Show the check code from P7 and ask the user to compare it. | Done for 6 digits; 12 is one change in their shared crate |
| M3 | Publish link and check-code test vectors, and keep the parser in step with P3. | Done: `transport/fixtures/pairing.json` |
| M4 | Ignore event types it doesn't know, and handle `reset` by reloading the session. | Unknown types done; `reset` once S4/S5 exist |
| M5 | Resume with `Last-Event-ID` as an opaque `<epoch>:<seq>` (S4). | Once S4/S5 exist; until then it reloads on reconnect |
| M6 | Never send an `Origin` header. | Done |
| M7 | Keep the unlock key separate from the iroh device key, and require biometrics or the device credential for every signature. | Planned, Phase B2 |
| M8 | Run the push endpoint with the checks in N6, and never put content in a notification. | Planned, Phase C |

## Before building

- Check iroh 1.5.0's API names against the brief, its minimum Rust version
  against ours (1.91; the app team builds it on 1.100), its licence, and what
  it adds to the binary's size and build time (the app's stripped arm64
  Android library with iroh is about 12.6 MB).
- Ray approves building.
