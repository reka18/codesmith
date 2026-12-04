- **A refused call with nobody to ask stops being retried.** The refusal
  now tells the model to carry on without it or say what couldn't be done,
  instead of to re-run with `--auto`. The same call refused three times in
  a turn tells it to stop trying, and a fourth ends the turn. See
  [headless](docs/headless.md#what-changes-without-a-person).
  ([D100](DECISIONLOG.md#d100))
