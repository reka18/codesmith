# Design: CodeSmith's own git

Status: **built** (D74; gaps closed in a follow-up, issues #92 and #93). The user-facing summary is in
[configuration.md](../configuration.md#codesmiths-own-git); the code is
`crates/codesmith-core/src/git.rs`, and its tests are in
`git_hardening_tests.rs` next to it.

## What this covers

CodeSmith runs `git` on the host for itself: snapshots (undo), worktrees,
`/review`, the diff viewer, project ids and the reference cache. Every such
command comes from one builder: `git::command`, `git::command_in` (the
snapshot repository), `git::command_also_in` (a command that makes git run
git in another worktree: `worktree remove`) or `git::remote_command` (the
reference cache, the only one that may reach a remote). A guard test fails on a raw
`Command::new("git")` anywhere else.

A repository's own config (`.git/config`, `config.worktree`, the files they
include, and each submodule's own config) and its hooks may have been
written by the model's tools or come with a downloaded project. None of it
may make CodeSmith's git run a program. The agent's own git commands go
through the shell tool and the sandbox, and this builder doesn't touch
them.

## How a setting is neutralised

Git reads config in this order: system, global, local (the repository),
worktree, then the command line. How an override can win depends on how
git reads the key:

- **Last value wins** (most single-valued keys). The builder lists every
  scope's settings (`git config --show-scope -z --list`, which follows
  includes and reports an included value in the scope of the file that
  includes it) and picks the dangerous ones itself, byte for byte. It
  splits each key as git does: the section before the first dot, the name
  after the last, and the subsection between, which may be empty or hold
  bytes that aren't valid UTF-8. (`--get-regexp` would match with the
  user's locale, and a UTF-8 locale skips such a key.) For each setting
  the repository sets, it passes the user's own values, or a neutral one,
  through `GIT_CONFIG_COUNT`, naming exactly the key the repository set.
  Those come after the repository's and win. `GIT_CONFIG_COUNT` keeps
  names and values apart, so a subsection name holding `=` or spaces
  can't confuse it. The user's own values are those in the system and
  global scopes, and in scope `unknown`: the git installation's own
  config file, which Apple's git reads (it sets the `osxkeychain`
  credential helper) and `GIT_CONFIG_NOSYSTEM` turns off like the system
  file. A repository's own files, and what they include, are always
  `local` or `worktree`.
- **Lists that accumulate** (`credential.helper`). The override starts with
  an empty value, which resets the list, then adds the user's own values
  back.
- **First value wins** (`remote.<name>.uploadpack`, `remote.<name>.
  receivepack`, `core.gitProxy`). No override can win: git keeps the
  repository's value and ignores the later one ("more than one uploadpack
  given, using the first"). These keys only matter to a command that
  reaches a transport. A local command can't reach one, so it runs as
  usual. A `remote_command` in a repository whose own config sets one is
  refused before git starts. A remote with an empty name (`[remote ""]`)
  counts like any other.
- **Every value runs** (`gc.recentObjectsHook`): no value resets the list,
  so any command in a repository whose own config sets it is refused.
- **Hooks defined in config** (`hook.<name>.command`, `.event`,
  `.enabled`). For every hook name in any scope, the user's included, as
  `core.hooksPath` turns off the user's hook scripts too, the builder
  passes an empty `hook.<name>.event` (which resets its events) and
  `hook.<name>.enabled=false`.
- **Fixed settings** are given on every command, after everything else,
  whatever any config says.
- **Another worktree's config.** `git worktree remove` (without `--force`)
  runs `git status` in the worktree it removes, which reads that
  worktree's own `config.worktree`. That command is built with
  `command_also_in`, which lists the other worktree's config too and
  overrides its settings the same way.

Transports are limited with `GIT_ALLOW_PROTOCOL`, which overrides every
`protocol.*.allow` setting:

- local commands get an empty list, so they can use no transport;
- `remote_command` gets `https:http:ssh:git`, plus `file` when the
  reference itself is a local repository, narrowed to the user's own
  `GIT_ALLOW_PROTOCOL` list if they set one.

So `ext::`, remote helpers (`<name>::` URLs and `remote.*.vcs`, which run
`git-remote-<name>` from `PATH`), and anything `url.*.insteadOf` rewrites a
URL into, can't start.

A refused command is still a `git` command. It fails at once, before git
reads any config, because its first argument is `-C` with a folder under
the null device. Stderr says `fatal: cannot change to '/dev/null/codesmith
refused git here: <why>'`. The reason names the setting, cut to printable
characters, since a repository chooses its subsection names. For the
reference cache, a refused check makes the checkout count as foreign, so
the cache deletes it and clones it again.

## Settings

"Reached by" lists the operations CodeSmith runs that could start the
program; "—" means none of them can.

| Setting | Runs | Reached by | Git reads | Neutralised by | Test |
|---|---|---|---|---|---|
| `remote.<name>.uploadpack` (any name, even empty or not UTF-8) | the fetch server program | fetch, ls-remote, a partial clone's lazy fetch | first value | local: no transport; remote: refused | `a_hardened_fetch_never_runs_the_repositorys_uploadpack`, `an_uploadpack_under_any_remote_name_is_refused`, `an_uploadpack_under_a_remote_named_by_its_url_is_refused`, `a_remote_with_an_empty_name_never_runs_its_uploadpack`, `settings_under_names_that_are_not_utf8_never_run`, `a_local_command_never_fetches_a_missing_object` |
| `remote.<name>.receivepack` | the push server program | push (CodeSmith doesn't push) | first value | local: no transport; remote: refused | `a_hardened_push_never_runs_the_repositorys_receivepack` |
| `core.gitProxy` | a proxy for `git://` | fetch over `git://` | first match | local: no transport; remote: refused | `a_hardened_fetch_never_runs_the_repositorys_git_proxy` |
| `core.sshCommand` | ssh | fetch over ssh | last value | override | `a_hardened_fetch_runs_the_users_ssh_not_the_repositorys` |
| `remote.<name>.vcs`, `<name>::` URLs | `git-remote-<name>` on `PATH` | fetch | last value | not an allowed transport | `no_remote_helper_runs` |
| `url.<base>.insteadOf` | whatever transport the new URL picks | fetch | longest match | the transport allowlist | `no_remote_helper_runs`, `no_ext_transport_runs_whatever_the_repository_allows` |
| `protocol.allow`, `protocol.<name>.allow` | enables `ext::` and helpers | fetch | last value | `GIT_ALLOW_PROTOCOL` overrides them | same |
| `remote.<name>.proxy` | nothing (an HTTP proxy URL) | fetch over http(s) | last value | override | `every_setting_in_the_design_table_is_recognised`, `settings_are_overridden_byte_for_byte` |
| `core.alternateRefsCommand` | a program listing an alternate's refs | fetch | last value | override | `a_hardened_fetch_never_runs_the_alternate_refs_command` |
| `uploadpack.packObjectsHook` | wraps `pack-objects` on the serving side | a local fetch's server | git honours it only from the user's own config | git itself (the fetching git's overrides don't reach the source's `upload-pack`) | `a_source_repositorys_pack_objects_hook_never_runs` |
| `credential.helper`, `credential.<url>.helper` | a credential helper | fetch over http(s) | accumulates; empty resets | reset, then the user's own (including the git installation's own, such as Apple's `osxkeychain`) | `credential_helpers_and_askpass_never_run`, `the_users_credential_helpers_stay_in_force`, `the_installations_own_config_is_the_users` |
| `core.askPass` | a password prompt program | fetch over http(s) | last value | override; `GIT_TERMINAL_PROMPT=0` | same |
| `core.hooksPath`, `.git/hooks/*` | hooks | checkout, commit, update-ref, worktree add, add, gc | last value | fixed `core.hooksPath=/dev/null` | `hooks_never_run` |
| `hook.<name>.command`, `.event`, `.enabled` | hooks defined in config (`core.hooksPath` doesn't reach them) | status, checkout, commit, update-ref, worktree add, add, fetch | command: last value; event: accumulates, empty resets | every hook name from every scope: empty `event`, `enabled=false` | `hooks_defined_in_config_never_run`, `hooks_from_every_scope_are_turned_off` |
| `core.fsmonitor` | a file-system monitor | status, diff, add | last value | fixed `false` | `local_settings_naming_programs_never_run` |
| `filter.<driver>.clean`, `smudge`, `process` | content filters | status, diff, add, checkout, worktree add | last value | override (empty: no filter) | `local_settings_naming_programs_never_run` |
| `filter.<driver>.required` | makes a missing filter fatal | same | last value | override `false` | `every_setting_in_the_design_table_is_recognised` |
| `diff.external` | an external diff | diff, show, log -p | last value | fixed empty; `--no-ext-diff` | `local_settings_naming_programs_never_run` |
| `diff.<driver>.command` | an external diff | diff, show, log -p | last value | override; `--no-ext-diff` | `local_settings_naming_programs_never_run` |
| `diff.<driver>.textconv` | a text converter | diff, show, log -p | last value | override `cat`; `--no-textconv` | `local_settings_naming_programs_never_run` |
| `core.pager`, `pager.<cmd>` | a pager | any command (with a terminal) | last value | `--no-pager`; fixed `core.pager=cat`; overrides | `the_pager_is_off_on_every_command` |
| `interactive.diffFilter` | a filter for `add -p` | — | last value | override | `every_setting_in_the_design_table_is_recognised` |
| `core.editor`, `sequence.editor` | an editor | commit without `-m`, rebase -i (CodeSmith runs neither) | last value | override; editor variables removed | `editors_never_run` |
| `gpg.program`, `gpg.<format>.program` | the signature verifier | log `%G?`, show, verify-commit | last value | override | `signature_programs_never_run` |
| `log.showSignature` | the verifier, on every log | log, show | last value | fixed `false` | same |
| `gpg.ssh.defaultKeyCommand` | finds a signing key | signing (CodeSmith doesn't sign) | last value | override | `every_setting_in_the_design_table_is_recognised` |
| `merge.<driver>.driver` | a merge driver | merges (CodeSmith doesn't merge) | last value | override | `every_setting_in_the_design_table_is_recognised` |
| `difftool.*`, `mergetool.*` `cmd`/`path` | diff and merge tools | — | last value | override | `every_setting_in_the_design_table_is_recognised` |
| `trailer.<key>.command`/`cmd` | a trailer command | — | last value | override | `every_setting_in_the_design_table_is_recognised` |
| `gc.recentObjectsHook` | a program listing objects to keep | an automatic `gc` after a commit or fetch | every value runs | any command refused | `a_repositorys_recent_objects_hook_refuses_every_command` |
| `alias.<cmd>` | anything | — (git never lets an alias replace a built-in command, and CodeSmith runs only built-ins) | — | git itself | `aliases_never_replace_the_commands_codesmith_runs` |
| `include.path`, `includeIf.*.path` | pulls in more config | everything | accumulates | listed in the including file's scope, then as above | `settings_from_included_files_never_run` |
| a submodule's own config (filters, fsmonitor, ...) | its programs, in a `git status` git runs inside the submodule | status, diff of the work tree | — | `--ignore-submodules=dirty` (in `DIFF_SAFETY` and on status calls), which stops git looking inside submodules; fixed `diff.ignoreSubmodules=dirty` as the default | `a_submodules_own_config_never_runs_a_program`, `production_status_calls_never_run_a_submodules_programs`, `the_viewer_never_runs_a_submodules_programs` |
| `diff.submodule` (`diff`, `log`), `status.submoduleSummary` | git inside each submodule whose commit moved, under the submodule's own config (its diff drivers) | diff, show, log -p, status | last value | `--submodule=short` (in `DIFF_SAFETY`); fixed `diff.submodule=short` and `status.submoduleSummary=false` | `a_submodule_diff_format_never_runs_the_submodules_driver` |
| another worktree's `config.worktree` | its programs, in the `git status` that `worktree remove` runs there | worktree remove | — | `command_also_in` lists and overrides it too | `removing_a_worktree_runs_nothing_its_own_config_names`, `settings_from_another_worktree_are_overridden_too` |
| `submodule.<name>.ignore` (`.gitmodules` or config) | beats `diff.ignoreSubmodules` | status, diff | per submodule | the command-line option beats it | `a_submodules_own_config_never_runs_a_program` |
| `submodule.recurse`, `fetch.recurseSubmodules`, `submodule.<name>.fetchRecurseSubmodules` | git in each submodule | checkout, reset, fetch | last value | fixed `false`; the cache fetches with `--no-recurse-submodules` | `a_submodules_own_config_never_runs_a_program` |
| `submodule.<name>.update` (`!command`) | a command | `submodule update` (CodeSmith doesn't run it) | — | — | — |
| `sendemail.*`, `web.browser`, `browser.*`, `man.*` | mail and browser programs | — (CodeSmith never runs `send-email`, `help` or `web--browse`) | — | — | — |
| `http.*` (proxy, cookie file, client certificates, extra headers) | no program | fetch over http(s) | — | not neutralised: none runs a program, and the reference cache's URL comes from the repository's config anyway | — |
| `init.templateDir` | copies files (hooks, config) into a new repository | clone, init (in folders CodeSmith picks, outside any repository) | — | only the user's own config applies there | — |

## Environment variables

| Variable | Local commands | `remote_command` |
|---|---|---|
| `GIT_DIR`, `GIT_WORK_TREE`, `GIT_INDEX_FILE`, `GIT_COMMON_DIR`, `GIT_OBJECT_DIRECTORY`, `GIT_ALTERNATE_OBJECT_DIRECTORIES`, `GIT_CONFIG`, `GIT_CONFIG_PARAMETERS`, `GIT_CONFIG_COUNT` and the rest of `git rev-parse --local-env-vars` | removed | removed |
| `GIT_EXTERNAL_DIFF`, `GIT_PAGER`, `GIT_EDITOR`, `GIT_SEQUENCE_EDITOR`, `GIT_PROTOCOL_FROM_USER` | removed | removed |
| `GIT_SSH`, `GIT_SSH_COMMAND`, `GIT_ASKPASS`, `SSH_ASKPASS`, `GIT_PROXY_COMMAND` | removed | kept: the user's own, and they win over the repository's config |
| `GIT_ALLOW_PROTOCOL` | set to empty: no transport | set to the allowlist, narrowed by the user's own |
| `GIT_NO_LAZY_FETCH` | `1` (git 2.45 and newer; older gits get no transport anyway) | `1` |
| `GIT_TERMINAL_PROMPT` | `0` | `0` |
| credentials `child_env` removes | removed | kept |
| `GIT_EXEC_PATH`, `GIT_TEMPLATE_DIR`, `GIT_CONFIG_GLOBAL`, `GIT_CONFIG_SYSTEM`, `GIT_CONFIG_NOSYSTEM` | kept: the user's own; no repository can set them | kept |

## Git versions

- **2.31 and newer:** everything above. `GIT_CONFIG_COUNT` arrived in 2.31.
- **2.26 to 2.30:** git ignores `GIT_CONFIG_COUNT`, so overrides can't be
  applied. A command in a repository whose own config sets any dangerous
  setting is refused, and the rest run as usual. The fixed settings are
  also passed with `-c`, so they hold on every version.
- **Older than 2.26:** `git config --show-scope` doesn't exist, so the
  config can't be listed and every command is refused.

The version is read once per process from `git --version`. A version that
can't be read counts as older than 2.31. A listing that fails for any other
reason, such as a config git can't parse, also refuses the command. The
fixes need nothing newer: `GIT_ALLOW_PROTOCOL` dates from git 2.6.1 and
`--ignore-submodules=dirty` from 1.7.

## What this doesn't cover

- **Changes made while a command runs.** The listing runs just before each
  command and isn't cached. A setting planted between the listing and the
  command isn't overridden. The local commands' transport refusal and the
  fixed settings don't depend on the listing, so they hold either way.
- **The user's own config.** Global and system settings are the user's,
  and stay in force.
