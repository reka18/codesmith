# Test data shared with the CodeSmith Mobile app

## From the app

These are the app team's fixtures from `transport/fixtures/`, copied byte
for byte and pinned (remote-requirements S24):

| File | App repo commit | sha256 |
|---|---|---|
| `pairing.json` | `ba23710` (main) | `c4708104b524a984285bf46241c3f03673f9fbe3759f028735d4c9181c642e0c` |
| `remote_events.json` | `3fbf13c` (main) | `7ff1760d9339f7aeb29f426ccd12b05674fffca27604a3b5420b56c3d2d733ff` |

Don't edit them here. When the app team changes one, copy the new file and
update the commit and hash in this table. The `remote_events.json` test
(`remote/fixture_tests.rs`) checks the file's hash against this table.

## From CodeSmith

`remote_frames.json` is CodeSmith's, for the framed event stream
([the protocol](../../../../../docs/remote-protocol.md#framed-event-streams)):
sample events with their frames, and frames a client must refuse. The
apps pin a copy, with the dictionary (`../events-1.dict`), so a change to
either is agreed with the app team first, and a new dictionary is a new
media type. `remote/frames_tests.rs` checks every frame against this
build and can write the file again from its own list of events.
