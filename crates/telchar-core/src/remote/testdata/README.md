# Test data shared with the phone apps

## From the app

These are the app team's fixtures from `transport/fixtures/`, copied byte
for byte and pinned (remote-requirements S24):

| File | App repo commit | sha256 |
|---|---|---|
| `remote_events.json` | `3fbf13c` (main) | `7ff1760d9339f7aeb29f426ccd12b05674fffca27604a3b5420b56c3d2d733ff` |
| `pairing.json` | `9bf2e92` (PR #121) | `5cc164eb0e29b7269e27bbde8a2eb056e0511a6c27bcc3492c146d6fd47926c5` |

Don't edit them here. When the app team changes one, copy the new file and
update the commit and hash in this table. The `remote_events.json` test
(`remote/fixture_tests.rs`) and the link tests (`remote/link.rs`) check
the files' hashes against this table.

`pairing.json` holds the link and check-code vectors, with the wire names
of 1.0.0 ([D79](../../../../../DECISIONLOG.md#d79)) and capped addresses
([D80](../../../../../DECISIONLOG.md#d80)). It was regenerated here for
1.0.0 and the app team copied it back, adding their `machineNames` cases
(the name the apps show for a machine) and an `oldMachine` case: a link
with the scheme from before 1.0.0, which the apps refuse with a message to
update the machine. Telchar's own reader refuses it the same way from
1.0.0 ([D104](../../../../../docs/decisions/d104.md)).

## From Telchar

`remote_frames.json` is Telchar's, for the framed event stream
([the protocol](../../../../../docs/remote-protocol.md#framed-event-streams)):
sample events with their frames, and frames a client must refuse. The
apps pin a copy, with the dictionary (`../events-1.dict`), so a change to
either is agreed with the app team first, and a new dictionary is a new
media type. `remote/frames_tests.rs` checks every frame against this
build and can write the file again from its own list of events.
