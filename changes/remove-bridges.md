- **Bridges are gone.** tailbus 1.0 has no bridges, so `telchar bridge
  init` is removed, and `telchar bridge` is now an unknown command. So are
  `telchar bus relay` (with `--offline`) and `/bus share` and `/bus
  unshare`, which only a relay bridge used: `/bus` says it has no such
  command. The sign-in picker's last row is **For another home or a
  file…**, for `auth login --home` and `--to-file`, and `--to-file` names
  the variable a run reads the key from instead of printing a bridge's
  `secrets` table. `telchar bus peers --json` no longer has a `shared`
  field, and a mailbox from before drops its shared names when the bus
  next starts; an older Telchar that still asks the bus to share or relay
  gets an error and stays connected. [tailbus](docs/tailbus.md) drops its bridge set-up
  pages and describes a
  [run for another agent](docs/tailbus.md#a-run-for-another-agent)
  instead. ([D101](DECISIONLOG.md#d101))
- **A headless agent is never on tailbus.** `telchar --headless` now
  needs `--name NAME`, its name on the local bus, and takes
  `TAILBUS_AGENT` out of its environment, so neither it nor anything it
  runs sees it: it starts no tailbus client and takes requests only from
  sessions on this machine, always on the local bus, whatever `"bus"` or
  `TELCHAR_BUS` say. If a running session already has the name, it exits
  with status 1 saying which, rather than run under another. A permission
  that would ask is refused. `tailbus @NAME telchar --headless` is gone;
  `telchar headless` will set agents up in 1.0. The interactive `tailbus
  @NAME telchar` stays. ([D101](DECISIONLOG.md#d101))
