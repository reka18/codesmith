- **The hosting files stay protected whatever your rules say.** Telchar
  now refuses a change to the files that control background sessions
  (`hosting.json`, the host's folder and its login service) before it
  looks at any permission rule, saved approval or `--auto`, and refuses
  to let commands write a folder that holds them. Before, a broad allow
  rule in your config could take precedence over the built-in deny.
  ([D92](DECISIONLOG.md#d92))
