# Test data shared with the phone apps

## From the app

These are the app team's fixtures from `transport/fixtures/`, copied byte
for byte and pinned (remote-requirements S24):

| File | App repo commit | sha256 |
|---|---|---|
| `remote_events.json` | `3fbf13c` (main) | `7ff1760d9339f7aeb29f426ccd12b05674fffca27604a3b5420b56c3d2d733ff` |

Don't edit them here. When the app team changes one, copy the new file and
update the commit and hash in this table. The `remote_events.json` test
(`remote/fixture_tests.rs`) checks the file's hash against this table.

## Regenerated here for 1.0.0

`pairing.json` is the app team's link and check-code vectors (from their
`transport/fixtures/`, commit `ba23710`), regenerated here for the wire
names of 1.0.0 ([D79](../../../../../DECISIONLOG.md#d79)): new check codes
over `telchar-pair-check/1`, links written `telchar://`, a link with
capped addresses and one with a long list
([D80](../../../../../DECISIONLOG.md#d80)), and documentation values in
place of real names and addresses. The app team copies it back; once their
copy matches, it's pinned here again like the files above.

## From Telchar

`remote_frames.json` is Telchar's, for the framed event stream
([the protocol](../../../../../docs/remote-protocol.md#framed-event-streams)):
sample events with their frames, and frames a client must refuse. The
apps pin a copy, with the dictionary (`../events-1.dict`), so a change to
either is agreed with the app team first, and a new dictionary is a new
media type. `remote/frames_tests.rs` checks every frame against this
build and can write the file again from its own list of events.
