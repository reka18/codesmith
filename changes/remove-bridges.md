- **Bridges are gone.** tailbus 1.0 has no bridges, so `telchar bridge
  init` is removed, and `telchar bridge` is now an unknown command. The
  sign-in picker's last row is **For another home or a file…**, for
  `auth login --home` and `--to-file`, and `--to-file` names the variable
  a run reads the key from instead of printing a bridge's `secrets` table.
  [tailbus](docs/tailbus.md) drops its bridge set-up pages and describes
  a [run for another agent](docs/tailbus.md#a-run-for-another-agent)
  instead. ([D101](DECISIONLOG.md#d101))
