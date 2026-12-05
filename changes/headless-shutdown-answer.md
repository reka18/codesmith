- **A headless agent stopped while it waits on an ask always tells the
  sender it was shut down.** The request is answered with the shutdown
  before the ask is withdrawn, so the turn, refused the permission, can
  no longer end first with an answer of its own.
  ([D101](DECISIONLOG.md#d101))
