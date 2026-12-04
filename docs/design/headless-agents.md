# Setting up headless agents: `telchar headless` (D101)

Status: proposed, 2026-12-04. Waiting for the maintainer's approval. The
four decisions below are his; the rest is proposed.

## Why

Setting up a headless agent today means reading [headless.md](../headless.md)
and typing its pieces by hand:

- its own `HOME` and config;
- a provider key saved with `--home`;
- permissions and the step limit;
- git identity;
- for signed commits, a GPG home, a subkey exported and imported, and an
  agent started outside Telchar at every start-up;
- then `tailbus @NAME telchar --headless` with the right flags.

Signing is the hardest part, and getting it wrong leaves an agent whose
every commit fails (as on a bridge on 2026-12-04: the home's git config
asked to sign with a key the home didn't have).

Two more things change for 1.0:

- **tailbus 1.0 removes bridges,** so `telchar bridge init`, which writes a
  bridge's config, has nothing left to set up.
- **A headless Telchar on tailbus** ([D91](../../DECISIONLOG.md#d91)) is now
  how tailbus users run an agent.

## What was decided (2026-12-04)

The maintainer's answers:

1. **`telchar headless` starts a wizard of its own.** It sets the provider,
   model and effort, and everything else a foreground session can set for
   itself.
2. **Giving the agent a signing key is an option, and the wizard offers
   both ways:** make a subkey of the user's key, or import a key file.
3. **The default is no key for the agent.** It commits unsigned, and the
   user's foreground session reviews and signs the work with a sign
   command.
4. **Telchar runs each agent with its own login service,** as it runs the
   phone host ([D92](../../DECISIONLOG.md#d92)). tailbus doesn't run it.

## What the user sees

### `telchar headless`

```sh
telchar headless          # the dashboard; the wizard when there are no agents yet
telchar headless NAME     # the wizard for NAME: new, or change an existing one
```

It needs a terminal. With none, it says to run it from one.

**The dashboard** lists the agents. Each row shows:

- its name, and whether it's running;
- its provider, model and effort;
- its folder;
- how it signs: "unsigned, you sign", or the subkey's fingerprint.

Keys on the dashboard:

- **Enter** opens the wizard on that agent, with its current answers;
- **`n`** makes a new agent;
- **`s`** starts or stops it;
- **`l`** shows its log;
- **`u`** removes it. This removes its service, and keeps its folder
  unless you say otherwise.

### The wizard

One screen per step, each with today's answer pre-filled when changing an
agent. Esc goes back a step, and nothing is written until the last screen.

1. **Name.** The agent's name on tailbus and the local bus: letters,
   digits and `-`, unique among the agents.
2. **Its folder:** `agents/NAME` in Telchar's data folder, holding its
   `home`, `workspace` and `secrets`, each readable only by the user.
   Everything about the agent lives there: config, auth, sessions, GPG
   home and log.
3. **Where it works:** a repository, or its own `workspace`. The home
   folder and `/` are refused, as `telchar run` refuses them.
4. **Provider, sign-in, model and effort.** These carry over from `telchar
   bridge init`:
   - providers, with untested ones tagged;
   - Bifrost's URL, then its virtual key;
   - a key pasted or read from an environment variable, never shown,
     saved 0600 in `secrets`;
   - for `claude-agent`, a Claude Code token from `claude setup-token`;
   - OAuth into the agent's own auth store;
   - models newest first, then that model's own effort levels.
5. **Agent and mode:**
   - the agent: build, plan, review, or one from the user's config;
   - **read-only** ([D97](../../DECISIONLOG.md#d97)): on or off;
   - for `claude-agent`, Claude Code's own tools or Telchar's
     ([D96](../../DECISIONLOG.md#d96)).
6. **What it may do without asking.** Headless, an ask goes to the agent
   that sent the request, and is refused when nobody can answer.
   - **Asks:** "ask the sender" (the default) or "approve what no rule
     denies" (`--auto`), with a plain warning about the second.
   - **Never:** paths or commands it must never touch, as `deny` rules
     (with a few offered, such as `git push --force` and `rm -rf`).
   - **Step limit,** and whether a run that hits it resumes.
   - **Web search** choice, and **sandbox write folders.**
   - **MCP servers and skills** from the user's own config: pick which the
     agent gets. Their secrets are copied into `secrets` only when the
     user says so.
7. **Identity and signing:**
   - **Git name and email,** defaulting to the user's global git config.
   - **DCO sign-off** (`-s`): yes or no. Yes writes the rule into the
     agent's `AGENTS.md`.
   - **Signing**, one of:
     - **You sign (the default).** The agent commits unsigned and never
       pushes. Its config sets `commit.gpgsign false`, so Telchar's rule
       ([D15](../../DECISIONLOG.md#d15)) doesn't stop it. Its `AGENTS.md`
       says to commit on a branch, leave it unpushed, and name the branch
       in its answer. See [the sign command](#the-sign-command).
     - **Make a subkey of my key.**
       1. The wizard lists the user's secret keys (`gpg -K`) and the user
          picks one.
       2. It runs `gpg --quick-add-key FPR ed25519 sign 1y` in the user's
          own GPG home. The user's pinentry asks the passphrase, in the
          user's terminal.
       3. It exports only that subkey (`FPR!`) through a pipe, never a
          file, and imports it into the agent's own GPG home
          (`agents/NAME/home/.gnupg`, 0700).
       4. It removes the passphrase from the agent's copy (see [open
          questions](#open-questions)).
       5. It sets `user.signingkey SUBKEY!`, `commit.gpgsign true` and
          `tag.gpgSign true`.
       6. It reminds the user to publish their public key again (it
          prints the command), since forges verify the subkey through it.
     - **Import a key file.** The user names an armored secret key file,
       and the wizard imports it the same way and sets the same config.
       The file isn't deleted unless the user says so.
   - With a key, the wizard **checks it** by signing a test commit in a
     throwaway repository with the agent's environment, and no terminal,
     before it saves anything.
8. **Review.** The answers, the files it will write, and the exact command
   the service will run. Enter writes them, installs the service and
   starts it. The wizard then sends the agent a test request on the local
   bus and shows its answer.

### The service

One login service per agent, installed and removed only by `telchar
headless`:

- **macOS:** a launchd agent,
  `~/Library/LaunchAgents/com.skepticdogsoftware.telchar.agent.NAME.plist`.
- **Linux:** a systemd user service,
  `~/.config/systemd/user/telchar-agent-NAME.service`.

It runs `telchar __agent NAME`. That process reads the agent's saved
answers (`agents/NAME/agent.json`), then:

- sets `HOME`, `TAILBUS_AGENT=NAME`, `GNUPGHOME` and the `PATH` of the
  terminal it was installed from;
- starts the agent's `gpg-agent` with `gpg-connect-agent /bye` when it has
  a key;
- runs `telchar --headless` with the chosen flags in its working folder.

It restarts on failure, and logs to `agents/NAME/agent.log`. On the bus it
behaves as [a headless agent on tailbus](../tailbus.md#a-headless-agent-on-tailbus)
does today: one long-lived session, asks going to the sender, and
cancels honoured.

### The sign command

```sh
telchar headless sign NAME [BRANCH]
```

For an agent that commits unsigned, run from the user's own terminal or
foreground session:

1. It finds the agent's unpushed branches in its working folder (or
   `BRANCH`).
2. It shows each branch's commits, `git diff --stat`, and the diff in the
   pager.
3. On the user's yes, it re-signs them with the user's own git config and
   key, rewriting only those commits: `git rebase --force-rebase
   --gpg-sign` onto their base.
4. It checks every commit with `git log --format='%G?'`, then pushes the
   branch. With `--no-push`, it stops before pushing.

A foreground model may run it: a built-in rule makes it always ask, in
every agent and under `--auto`. So the user approves each signing, and
the diff is in the prompt.

### What no agent can change

As with the D92 hosting files, no agent, the headless agent itself
included, can change these, even with approval:

- `agents/` (every agent's saved answers, config, `secrets` and GPG home);
- the agents' service files.

They join `host::protected_paths()`, so Telchar's guard covers them on
every provider (D96's hook included). Otherwise, an agent could loosen its
own permissions, or give itself a key.

### Bridges

- `telchar bridge init` and the code that writes a bridge config are
  removed for 1.0, as tailbus 1.0 removed bridges.
- Telchar stops sending or reading what tailbus removed: `msg_send`
  options, a run's `result` status, and pipe steps.
- `telchar headless` offers to **adopt a bridge folder** it finds
  (`bridges/NAME`). It reuses its home, workspace and secrets, and moves
  them to `agents/NAME`.

## Tests

- The wizard, step by step, with a fake terminal:
  - new and edit;
  - Esc goes back;
  - nothing is written before the review step;
  - the home folder and `/` are refused.
- The files written:
  - modes 0700/0600, never through a symlink;
  - the agent's config, auth, `AGENTS.md` and git config;
  - the service file, for each OS.
- Signing:
  - a subkey made and imported in throwaway GPG homes (skipped without
    `gpg`);
  - only the subkey's secret is in the agent's home (`sec#`);
  - the test commit verifies;
  - an imported file;
  - "you sign" sets `commit.gpgsign false` and writes the rule.
- `telchar __agent`:
  - its environment and flags;
  - `gpg-connect-agent` started first when there's a key.
- The sign command:
  - unsigned commits re-signed and pushed to a throwaway remote;
  - `--no-push`;
  - a no answer changes nothing;
  - the built-in ask under `--auto`.
- The guard: writes to `agents/` and the service files are refused by
  every tool route, as for the hosting files.
- Adopting a bridge folder.
- Never the real launchd, systemd, GPG home, keychain or config. Tests run
  in temporary homes.

## Building it

Before 1.0, as the bridge removal is a 1.0 change anyway:

1. Remove the bridge pieces.
2. `telchar headless`: the wizard and dashboard, `agent.json`,
   `telchar __agent` and the services, with the guard extended.
3. Signing: the subkey and import paths, the test commit, and the sign
   command.

## Open questions

1. **The agent's copy of the subkey:**
   - **No passphrase** (proposed): it sits in a home only the user can
     read, and the agent signs after any restart.
   - **Keep the passphrase:** the user unlocks it after every restart and
     every `max-cache-ttl`.
2. **The sign command's name:** `telchar headless sign NAME` (proposed),
   or `telchar sign NAME`.
3. **Adopting bridge folders:** offered (proposed), or left to the user.
4. **Which repository the agent works in:**
   - **Its own clone** (proposed as the default), which the sign command
     fetches from. This keeps its branches apart from the user's checkout.
   - **The user's checkout:** it then works on a branch there, alongside
     the user's own work.
