# Command line

Every command accepts `-h`/`--help`. `codesmith --version` prints the version.

| Command | Purpose |
|---|---|
| [`codesmith`](#codesmith) | The interactive UI. |
| [`run`](#codesmith-run) | Run one prompt and print the result. |
| [`generate`](#codesmith-generate) | One model call outside any session's history: text or an image. |
| [`session`](#codesmith-session) | List, archive, export, import, delete, fork, undo, redo, diff sessions; migrate their media. |
| [`permissions`](#codesmith-permissions) | List, edit or remove saved approvals. |
| [`models`](#codesmith-models) | List providers and models. |
| [`auth`](#codesmith-auth) | Sign in to providers (keys, browser and device logins), list or remove logins; sign in for another home or into a key file. |
| [`commands`](#codesmith-commands) | List commands. |
| [`review`, `calibrate`](#codesmith-review-and-calibrate) | Code review. |
| [`stats`](#codesmith-stats) | Usage statistics. |
| [`worktree`](#codesmith-worktree) | Manage git worktrees. |
| [`mcp`](#codesmith-mcp) | MCP server status and OAuth. |
| [`automation`](#codesmith-automation) | Scheduled and event-driven runs. |
| [`acp`](#codesmith-acp) | Agent Client Protocol for editors. |
| [`serve`](#codesmith-serve) | Local HTTP API. |
| [`bridge`](#codesmith-bridge) | Set up a tailbus bridge that runs CodeSmith. |
| [`debug`](#codesmith-debug) | Inspect config and internals. |
| [`upgrade`](#codesmith-upgrade) | Upgrade to the latest or a given release. |

## `codesmith`

Opens the [interactive UI](interactive-ui.md).

| Flag | Meaning |
|---|---|
| `-m, --model provider/model` | Model to use (otherwise `model` from config). |
| `--agent ID` | Agent to start with (otherwise `default_agent`, else `build`). |
| `-c, --continue` | Continue the most recent session in this folder. |
| `-s, --session ID` | Continue this session. |
| `--prompt TEXT` | Send this prompt as soon as the UI opens. |
| `-w, --worktree[=NAME]` | Start in a new git [worktree](sessions.md#worktrees). |
| `--auto` | Approve every permission request that no rule denies. |
| `--any-folder` | Start outside a repository without asking (see [below](#starting-outside-a-repository)). Accepted by `run` too. |
| `--print-logs` | Accepted on every command, but has no effect yet. |

### Starting outside a repository

A session's project is the repository above the folder it starts in, so
starting in a subfolder of a repository is fine. Outside any repository
the folder itself is the project: the model sees everything under it, and
undo snapshots all of it. So the UI and `codesmith run` warn first:

| Where | At a terminal | With no terminal (a bridge, a script) |
|---|---|---|
| A repository, or a folder in one | Nothing. | Nothing. |
| Any other folder | Asks `Start here anyway? [y/N]`. A yes is remembered for that folder. | A warning on stderr, then it runs. |
| Your home folder, or `/` | Asks every time, and never snapshots it. | Refused, before anything is sent. |

`codesmith run` asks on the terminal even when its message is piped in.
"Your home folder" is both `$HOME` and your account's home, so a tailbus
bridge that sets its own `HOME` and starts in yours is still refused.

`--any-folder` (or `CODESMITH_ANY_FOLDER=1`) skips the question and the
refusal. `"repo_warning": false` in your own config turns off the warning
for other folders; config is never read from the folder itself, so a folder
can't. Your answers are
in `folders.json` in the state folder.

## `codesmith run`

Runs one prompt without the UI and prints the answer. Piped stdin is appended
to the message.

```sh
codesmith run "explain what src/main.rs does"
codesmith run -m anthropic/claude-sonnet-4-5 "add a --verbose flag"
git diff | codesmith run "review this change"
codesmith run --agent plan "how should I restructure the config module?"
codesmith run -f screenshot.png "what's wrong with this layout?"
codesmith run -c "now add tests for it"
codesmith run /standup                  # a custom command, with optional arguments
codesmith run --format json "list the TODOs" | jq .
```

| Flag | Meaning |
|---|---|
| `-m, --model provider/model` | Model to use. |
| `--agent ID` | Agent to use (otherwise `default_agent`, else `build`). `plan` is read-only. |
| `-f, --file PATH` | Attach a file (repeatable). Text goes into the message, and images, PDFs and videos are sent for the model to see. |
| `--format default\|json` | `json` prints one JSON object per event, for scripts. |
| `--output all\|final` | What the default format prints on stdout. `all` (the default) streams the text of every step. `final` prints only the final answer when the run ends: the last step's text, or the last step's that had any text. Narration between tool calls is left out, while tool activity still goes to stderr. A bridge wants `final`. It can't be combined with `--format json`, which already gives every event. |
| `--auto` | Approve every permission request that no rule denies. |
| `--thinking` | Show the model's reasoning. |
| `-c, --continue` | Continue the most recent session in this folder. |
| `-s, --session ID` | Continue this session. |
| `--title TEXT` | Title for a new session (otherwise one is generated). |
| `--archived` | Archive the session before its prompt runs, so it stays out of session lists even if the run fails or is stopped (scripted or CI runs). |
| `-w, --worktree[=NAME]` | Run in a new git worktree (a name needs the `=`). |
| `--effort LEVEL` | (New after 0.4.1, as are the four below.) Reasoning effort: one of the model's levels (see `/effort`), or `default`. A level the model doesn't have is refused before anything is sent. |
| `--tools LIST` | Offer only these built-in tools (`read,grep`; `bash` and `task` are accepted for `shell` and `subagent`). Every other tool is denied, MCP tools, plugin tools and automations included, and no configured rule can allow it again. |
| `--no-tools` | Offer no tools at all. |
| `--no-mcp` | Connect no MCP servers. |
| `--usage-log PATH` | Append a JSON line to `PATH` for each model step (`type: "step"`, with `model`, `input`, `output`, `cache_read`, `cache_write` and `reasoning`; `usd` only when the provider reports a billed cost above 0; `usd_estimated`, CodeSmith's estimate from the token counts and the model's rates, when every count the step has is priced; and on [Bifrost](configuration.md#bifrost) `request_id`, the gateway's id for the request, and `served_model`, the model that ran) and each tool call (`type: "tool"`, its `name`, and `path` for file tools), as the run goes. A run on Bifrost also ends with one `type: "run"` line, `usd_quota`, what the virtual key's budget moved by over the run (see [Bifrost](configuration.md#bifrost) for its caveats). A [signature warning](#commits-signed-unlike-yours) is a `type: "warning"` line, and its notice about a new signing key a `type: "notice"` line. `usd` and `usd_estimated` are never mixed: a computed figure is never written as `usd`. The file is created readable only by you, and a symlink is refused. |

The message can come on stdin alone (`echo "review this" | codesmith
run`). `CODESMITH_DB` points a run at another session database, so a
program running CodeSmith for others, such as a [tailbus bridge](tailbus.md),
keeps those sessions apart from yours, and `-c` continues the latest one
there.

Without `--auto`, requests that a rule marks `ask` are asked on the
terminal. See [answering a request](permissions.md#answering-a-request). The
`question` tool is not offered without a terminal or with `--auto`.

### Commits signed unlike yours

When a run in a git repository ends, CodeSmith checks the commits it made.
If any is signed differently from what's expected of you in the repository
(GPG, SSH, X.509 or unsigned, or another key of the expected kind), the
run warns, so a commit signed with the wrong key doesn't go unnoticed:

```text
warning: commits from this run aren't signed as expected: git's config here signs with GPG (commit.gpgSign, gpg.format). This run's: SSH: 3f2a9c1 (at feature/x). Check git's signing setup (gpg.format, user.signingKey, commit.gpgSign) before they're merged.
```

- **Which commits are the run's:** commits on a branch, remote-tracking
  branch, tag or the run's own worktree `HEAD` at the end that weren't
  there at the start, committed by git's configured identity in the
  repository (`git var GIT_COMMITTER_IDENT`, or a `user.email` set in
  `GIT_CONFIG_COUNT` or `GIT_CONFIG_PARAMETERS`), and either dated during
  the run or, when dated before it, reached at the end by a local branch
  or the run's worktree `HEAD` and by no remote-tracking branch. So a
  rebase or `filter-repo` that keeps the old dates counts, and commits a
  fetch or a pull brings in, made by someone else or before the run,
  don't. Not covered: rewritten commits the run has also pushed (a
  remote-tracking branch then reaches them). Taken for the run's: your
  own older commits pulled from a URL, with no remote-tracking branch.
- **Worktrees:** the run's own are the worktree its folder is in and any
  it makes inside its folder (`.worktrees/<name>`). Commits that another
  worktree's `HEAD` or checked-out branch reaches belong to that
  worktree, so sessions running side by side in their own worktrees of
  one repository don't report each other's commits, even after one
  pushes or removes its worktree. Not covered: a commit the run makes in
  a worktree outside its folder, or in one inside it that was there
  before the run; a separate repository inside the project; a submodule.
  Another session's commit can still be taken for the run's when no
  worktree has its branch checked out by the end, or when that session's
  worktree was made inside this run's folder while this run was going.
- **The kind expected** comes from git's config as the run starts, read
  the way git reads it for a commit in the repository: its config files
  with `include` and `includeIf`, then the `GIT_CONFIG_COUNT` and
  `GIT_CONFIG_PARAMETERS` variables, the last value winning. Only when
  `commit.gpgSign` isn't set does it come from your recent commits:

  | `commit.gpgSign` | `gpg.format` | Expected | `source` |
  |---|---|---|---|
  | true | `openpgp` or unset | GPG | `config` |
  | true | `ssh` | SSH | `config` |
  | true | `x509` | X.509 | `config` |
  | false | any | unsigned | `config` |
  | unset, or a value git refuses | any | the kind more than half of your recent commits have | `history` |
  | unset, and no such kind | any | nothing is checked | |

  Your recent commits are, of the newest 300 commits on those refs as the
  run starts, the first 20 committed by the same identity. Commits made
  on github.com (committed by GitHub, signed by GitHub with GPG) never
  count, nor do anyone else's, whatever they're signed with. A kind from
  history needs at least 3 of yours and more than half of them. If the
  config changes during the run, the message says so; the comparison is
  still with the config as the run started.
- **The key:** a run's commit of the expected kind (GPG or SSH) whose
  signature names its key is checked for the key too:

  | `user.signingKey` | The commit's key | Outcome |
  |---|---|---|
  | comparable, of that kind | the same | fine |
  | comparable, of that kind | another | named in the warning |
  | not comparable | in your recent commits, or remembered | fine |
  | not comparable | neither | one notice, then remembered |

  `user.signingKey` is comparable for GPG only as a key id or fingerprint
  ending in `!` (without it gpg may sign with a subkey, whose id is
  another), and for SSH as a `key::` or `ssh-...` literal or a key file
  (`~/` is your home folder, a relative path is from the worktree's top;
  the `.pub` file next to it is read when there is one, and a private key
  is never parsed). The commit's key is read from its signature: an
  OpenPGP signature's issuer fingerprint, else its issuer key id (a
  version 4 key id is the low 64 bits of the fingerprint, a version 6 one
  the high 64 bits), and an SSH signature's public key, as its `SHA256:`
  fingerprint. Nothing is verified and gpg and ssh never run, so a forged
  signature that names the right key passes. X.509 keys aren't read.
- **Remembered keys:** the keys of your recent commits and of the run's
  commits that pass are kept per repository in `signing-keys/` under
  CodeSmith's data folder: one file per repository (known by its git
  folder), readable only by you, at most 64 keys, the least recently seen
  dropped first. A key from a commit named in the warning is never kept.
  So two machines with two keys never warn, and a key stays known after
  its commits leave every branch (squash merges, then the branch
  deleted). A new key gets one notice:

  ```text
  notice: this run signed commits with a key not seen in your commits in this repository before: SSH key SHA256:Ab3... (3f2a9c1). It's remembered now, so it won't be named again. If it isn't yours, check git's signing setup (user.signingKey) before they're merged.
  ```

  An unreadable store is taken as empty; when it can't be written, the
  notice says it may come again. A repository moved or cloned again
  starts with nothing remembered.
- **Bounds:** at most 200 new commits are read, and the warning says when
  there were more. A signature over 64 KB names no key. The check is a
  few read-only git commands, outside the sandbox, with the repository's
  hooks and program settings turned off (see [CodeSmith's own
  git](configuration.md#codesmiths-own-git)) and no remote reached (a
  partial clone never fetches), and it gives up after 20 seconds.
- **Where it shows:** a `warning:` or `notice:` line on stderr in every
  format; with `--format json` also an event before `done`, and with
  `--usage-log` a line in the log:

  ```json
  {"type": "warning", "kind": "signature_mismatch", "message": "...", "expected_kind": "gpg", "expected_key": null, "source": "config", "key_source": null, "commits": [{"id": "3f2a9c1...", "signature": "ssh", "key": "SHA256:Ab3...", "reason": "kind"}], "refs": ["refs/heads/feature/x"], "checked": 1, "capped": false, "config_changed": false}
  {"type": "notice", "kind": "new_signing_key", "message": "...", "expected_kind": "ssh", "source": "config", "key_source": "history", "keys": [{"key": "SHA256:Ab3...", "signature": "ssh", "commits": ["3f2a9c1..."]}], "remembered": true, "config_changed": false}
  ```

  The log's lines also have `session` and `time`. `signature` and
  `expected_kind` are `gpg`, `ssh`, `x509`, `unsigned` or `other` (a
  signature git doesn't make). `source` is where the expected kind came
  from, `config` or `history`. `expected_key` is `user.signingKey` when
  it's comparable (`key_source` is then `config`), else `null`. A
  commit's `key` is what its signature names (`null` when it names none),
  and its `reason` is `kind` or `key`. `refs` are the refs whose new tip
  is a named commit (`HEAD` for a detached worktree). Neither the warning
  nor the notice fails the run or changes its exit code.

`"signature_warning": false` in your config turns the check off, notice
included. The interactive UI doesn't run it.

## `codesmith generate`

```sh
codesmith generate [-m provider/model] PROMPT          # text from a chat model; nothing is stored
codesmith generate --session ID PROMPT                 # from that session's context; only its usage is added
codesmith generate -m provider/model --image out.png PROMPT   # an image, saved with its real extension
codesmith generate -m provider/model --questions q.json PROMPT # a decision model's answers, as JSON
```

A decision (classifier) model, models.dev `type: decision`, answers named
questions about the prompt with probabilities rather than text. The
questions file is a JSON array of `{"type": "predicate", "name",
"instructions", "criteria": {"true", "false"}}`, `{"type": "choice",
"name", "instructions", "choices": [{"value", "description"}]}` and
`{"type": "score", "name", "instructions", "levels": [{"label",
"description"}]}`; the answers come back in question order (a predicate's
`probability`, a choice's `choice` and per-value `probabilities`, a
score's probability-weighted `score`), with the cost the provider
reported. System One hosts (TypeSafe, OpenRouter, OpenCode Zen,
llama.cpp-compatible servers) and Google's decisions API are supported.
A provider configured with a `baseURL` and no key, such as LM Studio, is
called without auth.

A call is retried only when the provider never ran it (a refused
connection, a throttle, an overloaded server, at most three times), since
each attempt may be billed. With `--session`, the request is what the
session's next step would send (its system prompt, history and tools,
with any instruction change since then as an update) followed by the
prompt; the history is not changed, and a failure is retried from the
start like a step.

## `codesmith session`

```sh
codesmith session list [--all] [--archived] [--search TEXT] [--json]   # this folder's sessions (--all: every folder; --archived: the archived ones; --search: titles containing TEXT)
codesmith session archive ID              # keep it, out of lists
codesmith session unarchive ID
codesmith session export ID [--sanitize] > session.json
codesmith session import session.json     # or - for stdin
codesmith session delete ID               # also deletes its subagent sessions
codesmith session messages [ID]           # its messages, numbered
codesmith session fork  [ID] [--before N] # a copy through the latest message, or up to message N
codesmith session diff  [ID] [--from N [--to M]]  # file changes since the latest turn began, or by the turns of prompts N through M
codesmith session undo  [ID]              # restore the files and hide the latest turn
codesmith session redo  [ID]              # bring it back
codesmith session migrate-media [ID]      # move inline media into the blob store (default: every session)
```

`messages`, `fork`, `diff`, `undo` and `redo` default to the latest session in this folder. See
[sessions](sessions.md).

## `codesmith context`

```sh
codesmith context stores [--json]                       # each context store: found or not, where it looked, session count
codesmith context list [--store S] [--all] [--search TEXT] [--json]   # this folder's sessions first (--all: every folder's)
codesmith context show STORE:SESSION [--turns N] [--json]             # the preview, redacted; or --file FILE
codesmith context import STORE:SESSION [--mode summary|last|full] [--turns N] [--model M]
        [--session ID] [--yes] [--dry-run]
```

`SESSION` is an id, a unique id prefix, or `latest` (the newest for this
folder); `--file FILE` names a `codesmith session export` file instead.
`import` makes a new session unless `--session` names one. The stores so
far are `codesmith` (this database, or `--file`) and `claude-code` (Claude
Code's transcripts in `~/.claude/projects`, or under `$CLAUDE_CONFIG_DIR`).
Reading Claude Code's folder asks first, on the terminal; with no
terminal, an approval saved with **always** in the UI or an
`external_directory` allow rule in your config lets it, and otherwise the
command is refused, naming the rule to add (see
[Claude Code sessions](sessions.md#claude-code-sessions)).

`--mode summary` is the default (`--turns N` alone means `--mode last`):
the model writes a summary now, with the session's model or `--model`. Its
estimated cost is shown and confirmed at the terminal before anything is
sent; without a terminal the import is refused unless `--yes` is given,
the only way to skip the question. `--dry-run` prints what would be sent
and sends nothing. See [importing context](sessions.md#importing-context).

## `codesmith permissions`

```sh
codesmith permissions [list] [--all] [--json]   # this project's saved approvals (--all: every project's)
codesmith permissions edit ID --resource 'git diff *' [--action shell]
codesmith permissions remove ID [ID...]
```

What "always" answers saved for the project (see
[saved approvals](permissions.md#saved-approvals)). An edit or removal
applies to running sessions at their next request.

## `codesmith models`

`codesmith models` lists the built-in and configured providers with their
configured models. `codesmith models PROVIDER` asks that provider's API which
models it offers, and keeps the answer for the
[pickers](interactive-ui.md#pickers) and model resolution. `--refresh` first fetches the
[model catalog](configuration.md#the-model-catalog-modelsdev) into the cache,
even when background fetching is off.

For a provider with a [`swap`](configuration.md#swapping-the-servers-model-swap)
setting, `codesmith models PROVIDER` also runs its `list` and prints the
models the server can load, marking the live and configured ones (a server
that is down or busy loading still gets this part):

```text
$ codesmith models cluster
cluster/big-model-2bit

cluster can load (`codesmith models swap cluster MODEL`; loading takes a while):
cluster/big-model-2bit  (live, configured, 42.4 GB)
cluster/big-model-3bit  (58.1 GB)
```

`codesmith models swap PROVIDER MODEL` loads `MODEL` on that server with the
`use` command, showing its output as it goes, and prints `provider/model`
when it is loaded; it exits 1 with the reason (and, from tblink, how many
bytes short the memory is) when it is not. It runs only from a terminal,
never inside a CodeSmith session's shell, and only with a `swap` from the
global config. It does not change your default model: use `--model` or
`/model`.

## `codesmith auth`

```sh
codesmith auth login             # pick a provider from a list (in a terminal)
codesmith auth login PROVIDER    # prompts without echo, or reads stdin
codesmith auth login PROVIDER --home DIR     # into another home's auth store (a bridge's)
codesmith auth login PROVIDER --to-file PATH # the key or token alone, in a 0600 file
codesmith auth list              # where each provider's key comes from
codesmith auth logout PROVIDER
```

Without a provider, `auth login` is the [sign-in picker](getting-started.md#signing-in)
in the terminal: a numbered list of providers with their state, then the
provider's ways in (a browser or device login, a key read without echo,
Claude Code's login, …) and **Sign out** for a saved login. Its last row,
**For a bridge or another home…**, runs [`bridge init`](#codesmith-bridge)
or the picker again with `--home` or `--to-file`. Without an interactive
terminal it asks nothing: it prints each provider with its state and the
command that signs in to it, and exits with an error. Flags other than
`--home` and `--to-file` need a provider.

| `auth login` flag | Meaning |
|---|---|
| `--oauth` | Sign in through the provider's OAuth instead of pasting a key: `openai` ([Sign in with ChatGPT](configuration.md#sign-in-with-chatgpt)), `xai` ([SuperGrok](configuration.md#xai-supergrok-login)), [`poe`](configuration.md#poe), [`gitlab`](configuration.md#gitlab-sign-in), [`digitalocean`](configuration.md#digitalocean), [`snowflake-cortex`](configuration.md#snowflake-cortex). |
| `--client-id ID` | Your OAuth app's client id, for `github-copilot` (device flow) or with `--oauth`. |
| `--register` | `openai --oauth`: opt in to OpenAI's agent registration, which registers a client of your own named CodeSmith ([may be rejected](configuration.md#sign-in-with-chatgpt)). |
| `--enterprise HOST` | `github-copilot`: a GitHub Enterprise host (`company.ghe.com`). |
| `--profile NAME` | `amazon-bedrock`: sign with this AWS profile instead of saving a key. |
| `--cli` | `azure`: use Azure CLI (`az login`) tokens instead of a key. |
| `--project ID`, `--location L` | `google-vertex`: Application Default Credentials in this project (location default `global`). |
| `--field KEY=VALUE` | Another answer the login asks for, such as `accountId=…` for Cloudflare (asked in the terminal otherwise). |
| `--home DIR` | Save the login in another CodeSmith home's auth store (`DIR/.local/share/codesmith/auth.json`), such as a [tailbus bridge's](tailbus.md#signing-in-for-a-bridge-by-hand) `home`, reading that home's config rather than yours or a project's. `DIR` must exist and can't be your own home. No default model is chosen for you, and `claude-agent` takes a token (as with `--token`). At a terminal, a key can be taken from an environment variable you name. |
| `--to-file PATH` | Write the key (or for `claude-agent` a Claude Code token) to `PATH` alone, created 0600 in an owner-only folder and never through a symlink, and print the `secrets` line a tailbus bridge reads it with (`FIREWORKS_API_KEY = "PATH"`, `CLAUDE_CODE_OAUTH_TOKEN = …`). Only a key or a token: an OAuth login, or a key that needs other answers, needs `--home`. An existing file is replaced only after a yes at a terminal. |

Keys are saved in the data folder's `auth.json`, readable only by you.
Config and environment variables take precedence over saved keys. See
[providers](configuration.md#saved-keys).

## `codesmith commands`

Lists the commands available as `codesmith run /name ...` and in the UI:
built-in, custom, and MCP prompts (with their argument names), each with its
description. See [skills and commands](skills-and-commands.md).

## `codesmith review` and `calibrate`

```sh
codesmith calibrate [-m provider/model]
codesmith review [TARGET] [--comment] [-m provider/model]
```

`TARGET` is a commit, a range (`a..b`), a branch, or a pull request (`#12`,
which needs `gh`). The default is uncommitted changes. `--comment` posts the
review to the pull request. See [code review](code-review.md).

## `codesmith stats`

Summarizes usage from the local session store: an activity calendar,
sessions, prompts, steps, tokens, tool success, active days and your best
streak.

| Flag | Meaning |
|---|---|
| `--days N` | The last N days (0 or 1: today). |
| `--year Y` | A calendar year (default: this year so far). |
| `--all` | All time. |
| `--project PATH` | Only sessions in this project (`.` for the current one) or folder. |
| `--models` | Add the per-model table. |
| `--tools` | Add the tool reliability table (error rate, median duration). |
| `--cost` | Add cost and token details. |
| `--full` | Every table. |
| `--limit N` | Rows per table (default 10). |
| `--json` | Print the numbers as JSON. |

In a terminal narrower than 68 columns the model and tool tables put each
row on two lines (the name, then its numbers), so nothing is cut off.

Cost needs prices: the [model catalog](configuration.md#the-model-catalog-modelsdev)'s,
or a model's own [`cost`](configuration.md#adding-or-overriding-a-provider).

## `codesmith worktree`

```sh
codesmith worktree list
codesmith worktree create [NAME] [--from REF] [-b BRANCH]   # prints the path
codesmith worktree remove NAME_OR_PATH [--force]
```

See [worktrees](sessions.md#worktrees).

## `codesmith mcp`

```sh
codesmith mcp list           # connect to each server and list its status and tools
codesmith mcp auth [NAME]    # OAuth login for a remote server (opens the browser; without NAME, pick one in a terminal)
codesmith mcp logout NAME    # forget its tokens
```

See [MCP](mcp.md).

## `codesmith automation`

```sh
codesmith automation add --name NAME (--at T | --every I | --cron C | --event SERVER:EVENT) \
  (--prompt TEXT | --code-file FILE) [options]
codesmith automation list [--all]
codesmith automation pause ID
codesmith automation resume ID
codesmith automation remove ID
codesmith automation log ID
codesmith automation serve       # run automations in the foreground (launchd, systemd)
codesmith automation run-due     # fire whatever is due once and exit
```

See [automations](automations.md) for the options.

## `codesmith acp`

Speaks the Agent Client Protocol on stdin and stdout, for editors such as Zed.
See [editors](editors-acp.md).

## `codesmith serve`

```sh
codesmith serve [--host 127.0.0.1] [--port 4096] [--token TOKEN] [--auto]
```

A local HTTP API that always requires a bearer token. Without `--token` (or
`$CODESMITH_SERVER_TOKEN`), the token in the data folder's `serve-token` is
used, and it is generated on first use. Any host other than loopback requires
an explicit `--token`. See [local server](local-server.md).

## `codesmith bridge`

```sh
codesmith bridge init NAME [--dir DIR]
```

Sets up a [tailbus bridge](tailbus.md#setting-up-a-bridge-codesmith-bridge-init)
named `NAME` (lowercase letters, digits and hyphens, as tailbus takes),
asking in the terminal: headless (`codesmith run` for each message) or a
relay to a shared session; for a headless one, where it works, a provider,
a sign-in made for the bridge (a key or Claude Code token in a 0600 file
under the bridge's `secrets`, or an OAuth login in its home), a model and
an effort from the model's own levels. It writes the bridge's folder
(`DIR`, by default `bridges/NAME` in the data folder: `home`, `workspace`,
`secrets`), tries the bridge exactly as tailbus runs it, prints the
`[bridges.NAME]` table, and asks before adding it to tailbus's
`config.toml` and before running `tailbus bridge install NAME`. It never
changes a bridge already in that file, never prints a key, and without a
terminal writes nothing.

## `codesmith bus`

The [local bus](bus.md) between sessions on this machine.

| Command | |
|---|---|
| `codesmith bus peers [--json]` | The sessions on the bus: name, project, agent, model, busy, paused, shared. |
| `codesmith bus inbox [SESSION] [--json]` | The messages waiting for a session (default: the newest one in this folder). |
| `codesmith bus relay --to NAME` | Carry the message on stdin to the session shared as `NAME` and print its answer: what a [tailbus bridge](tailbus.md) runs. `--from` names the sender, `--id` makes a repeat get the first answer, `--offline run` continues a closed session headless (default `refuse`), `--timeout` (seconds, default 3600). |

## `codesmith remote`

[Remote access from a phone](remote.md), in development. Only `pair` and
`start` start the gateway or touch the network.

| Command | |
|---|---|
| `codesmith remote pair [--session ID] [--all]` | Show a QR code for a phone to scan, then ask here before pairing it: control of the session, `--all` for every session, or with neither `--session` nor `--all` no session yet. Needs a terminal; turns `remote.enabled` on. |
| `codesmith remote devices [--all] [--json]` | The paired devices and their grants (`--all`: revoked ones too). |
| `codesmith remote revoke DEVICE` | Unpair a device (its id, a prefix of it, or its name) and close its connections. |
| `codesmith remote start` | Start the gateway, turning `remote.enabled` on. |
| `codesmith remote stop` | Stop the gateway. |
| `codesmith remote id` | This machine's node id. |
| `codesmith remote status [--json]` | Whether the gateway runs, its relay and addresses, connections and paired devices. |

## `codesmith debug`

| Command | Shows |
|---|---|
| `debug paths` | The config, data, tool-output, scratch and cache folders. |
| `debug config` | The merged config, the files it came from (per-repo files marked with the `path` that matched), and warnings such as equally specific per-repo files. |
| `debug sandbox` | Whether this machine can sandbox shell commands (and why not), what happens to commands with the config here, and the policy a command in this folder would get; `--profile` adds the macOS Seatbelt profile. See [Sandbox](sandbox.md#codesmith-debug-sandbox). |
| `debug agents` | Every agent, its tools and its final permission rules. |
| `debug plugins` | The plugins compiled into this binary, and whether config turns them off. |
| `debug model [provider/model[#variant]]` | What a model resolves to: provider, URL, protocol, limits, extra body, provider options (JSON), the selected variant, and every variant with its options. |
| `debug prompt [-m MODEL] [--agent ID]` | The system prompt an agent would get here. |
| `debug links [--check]` | Every outside page CodeSmith shows or opens (API key pages, setup and help pages). `--check` requests each one: a page that is gone fails the command, and one that moved, blocks scripts or had a server error is a warning. `scripts/release.sh` runs it before each release. |

## `codesmith upgrade`

```sh
codesmith upgrade [VERSION] [-m, --method binary|brew|cargo] [--check]
```

Also `codesmith update`. Without `VERSION` it upgrades to the latest
published release of [reka18/codesmith](https://github.com/reka18/codesmith/releases)
(drafts and prereleases are never "latest"), but never to one older than
the running copy: then it refuses (and `--check` says this copy is newer).
`VERSION` may have a leading `v`, and may be older than the running one: a
rollback has to be named. `--check` only says whether another release is
out.

How it upgrades depends on where this copy lives:

| Installed with | `codesmith upgrade` |
|---|---|
| `install.sh` or a release tarball | Downloads `SHA256SUMS` and its signature `SHA256SUMS.minisig` and checks the signature (see below), then downloads `codesmith-<version>-<target>.tar.gz`, checks it against `SHA256SUMS`, checks that the binary in it runs and reports `<version>`, then renames it over the running binary (so a failure at any step leaves the old one untouched). |
| Homebrew (a `Cellar/codesmith` path) | Changes nothing; tells you to run `brew upgrade reka18/tap/codesmith`. |
| `cargo install` (`~/.cargo/bin`) | Changes nothing; prints the `cargo install` command. |
| A source checkout (`target/...`) | Changes nothing. |
| A system folder (`/usr/bin`, `/usr/lib`, the Nix or Guix store, Snap, Flatpak, MacPorts' `/opt/local`) | Changes nothing; update it with the package manager that owns it (`sudo apt upgrade` for the apt package). |

A copy found in Homebrew's, cargo's or a system package manager's folders is
never replaced, whatever `--method` says. If the method can't be detected at
all, pass `--method binary` for a copy you installed from a tarball. The
folder holding the binary must be writable: the new binary is written to a
temporary folder beside it, so the final rename is atomic on one filesystem,
and that folder is removed however the upgrade ends.

**Signed releases.** Each release's `SHA256SUMS` is signed with
[minisign](https://jedisct1.github.io/minisign/), and `codesmith` carries
the release public keys in the binary. Before it uses any checksum, and so
before it writes or runs anything, `codesmith upgrade` checks that
`SHA256SUMS.minisig` is a valid signature of `SHA256SUMS` by one of those
keys, and that its trusted comment (which the signature also covers) is
`codesmith <version> SHA256SUMS` for the version asked for, so an older
release's signed checksums can't stand in for another version's. A missing
or bad signature refuses the upgrade: `the signed SHA256SUMS is for ..., not
codesmith <version>`, `SHA256SUMS is not signed by a CodeSmith release key`
or `could not get the release signature`, each ending `nothing was changed`.
There is no flag to skip the check. A rollback to a release from before
signing began is refused for the same reason; install that one with
`install.sh` or by hand. Builds made before the first release key existed
check `SHA256SUMS` only and print `warning: CodeSmith releases aren't signed
yet; checking SHA256SUMS only`.

`install.sh` checks the same signature when `minisign` is installed (`brew
install minisign`, or your distribution's package); without it, it checks
`SHA256SUMS` only and says so. To check a manual download:

```sh
minisign -V -P <key> -m SHA256SUMS   # the key from release_key.pub
shasum -a 256 -c SHA256SUMS --ignore-missing
```

The upgrade makes plain GET requests with a `codesmith/<version>` user agent,
to `https://github.com/reka18/codesmith/releases/...` only (and the download
host GitHub redirects to), over HTTPS. `$CODESMITH_RELEASES_URL` points it at
a mirror with the same layout (`<url>/latest` redirecting to
`<url>/tag/v<version>`, and `<url>/download/v<version>/<file>`).

### Update checks

Off by default. CodeSmith checks for updates only if the **global** config
(`codesmith.json[c]` in the config folder, never a project's) opts in:

```jsonc
{ "update": "notify" }   // or "disable" (the default); OpenCode's "autoupdate" is read too
```

With `notify`, the interactive UI checks at most once a day in
the background, keeps the answer in the cache folder (`update-check.json`),
and after the UI exits prints a line such as
`CodeSmith 0.3.0 is available (this is 0.2.0). Run: codesmith upgrade` (or
the `brew`/`cargo` command for those installs), and nothing when the latest
release is older than this copy. It never waits for the
network. `"auto"` is accepted, but CodeSmith never replaces itself unattended:
it behaves as `notify`. `$CODESMITH_DISABLE_AUTOUPDATE=1` turns checks off
whatever the config says.
