# CodeSmith context store fixtures

Hand-written `codesmith session export` files, in the record format of
CodeSmith 0.5 (records `message`, `checkpoint`, `snapshot`, `revert`,
`step`, and a kind from a newer CodeSmith). No real transcripts, names or
keys. `*.golden` files are the normalised import text each mode makes;
rerun the tests with `UPDATE_GOLDEN=1` after an intended change.

- `basic.json`: three turns with a tool call and its result, a `task`
  sub-agent, an image, reasoning (dropped), an undone turn (dropped), a
  step record and an unknown record kind (skipped), and hostile text.
- `compacted.json`: a checkpoint whose summary stands for the turns
  before it.
