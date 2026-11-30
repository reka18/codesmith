//! The one way CodeSmith runs `git` on the host for itself: snapshots,
//! worktrees, `/review`, the diff viewer, the reference cache and project
//! ids. Every such command starts from [`command`] (or [`command_in`],
//! [`remote_command`]); a guard test fails on a `Command::new("git")`
//! anywhere else. Commands the user or the model run through the shell
//! tool are theirs, and are not changed.
//!
//! A repository's own config (`.git/config`, `config.worktree`, what they
//! include, and a submodule's config) and its hooks may have been written
//! by the model's tools, or have come with a downloaded project, so
//! nothing there may run a program when CodeSmith runs git. The full list
//! of settings and variables, and how each is handled, is in
//! `docs/design/git-hardening.md`. In short:
//!
//! - hooks are off (`core.hooksPath=/dev/null`), and so are
//!   `core.fsmonitor`, the pager (`--no-pager`, `core.pager=cat`),
//!   external diff (`diff.external=`; diffs also take [`DIFF_SAFETY`],
//!   `--no-ext-diff --no-textconv --ignore-submodules=dirty`), signature
//!   display in logs and submodule recursion;
//! - every setting that names a program and that git takes the last value
//!   of — `filter.*.clean`/`smudge`/`process`, `diff.*.textconv`/`command`,
//!   `merge.*.driver`, `credential.helper`, `core.sshCommand`,
//!   `core.askPass`, `gpg.program`, `pager.*`, and the like
//!   ([`DANGEROUS`]) — set in the repository's own config is overridden by
//!   the user's (global or system) value for it, else neutralized; the
//!   overrides go in `GIT_CONFIG_COUNT`, which takes names and values
//!   apart, so no subsection name can confuse them;
//! - transports are limited with `GIT_ALLOW_PROTOCOL`, which overrides
//!   every `protocol.*.allow` setting: a local command ([`command`],
//!   [`command_in`]) may use none at all (so a partial clone's lazy fetch,
//!   the only way a local command reaches a remote, is refused; newer gits
//!   also get `GIT_NO_LAZY_FETCH=1`), and [`remote_command`] only git's
//!   built-in `https`, `http`, `ssh` and `git` (and `file` when asked).
//!   No `ext::` transport and no remote helper (`<name>::` URLs,
//!   `remote.*.vcs`) ever runs;
//! - git takes the *first* value of `remote.*.uploadpack`,
//!   `remote.*.receivepack` and `core.gitProxy` ([`FIRST_WINS`]), so no
//!   override can replace a repository's own: a [`remote_command`] in a
//!   repository whose own config sets one is refused before git starts
//!   (a local command can't reach a transport, so it runs as usual);
//! - a git older than 2.31 ignores `GIT_CONFIG_COUNT`, so there a command
//!   in a repository whose own config sets any [`DANGEROUS`] setting is
//!   refused, and so is every command when the config can't be listed
//!   (a git older than 2.26 has no `--show-scope`): CodeSmith's git fails
//!   rather than run the program;
//! - `GIT_TERMINAL_PROMPT=0`, and the repository-location variables git
//!   exports to hooks ([`LOCAL_ENV_VARS`]: `GIT_DIR`, `GIT_INDEX_FILE`,
//!   `GIT_CONFIG_PARAMETERS`, ...) are cleared, so CodeSmith's git always
//!   acts on the directory it was given, even when CodeSmith itself runs
//!   inside a git hook;
//! - every command loses `GIT_EXTERNAL_DIFF`, `GIT_PAGER` and the editor
//!   variables; local commands also lose `GIT_SSH_COMMAND`, `GIT_SSH`,
//!   `GIT_ASKPASS`, `GIT_PROXY_COMMAND` and the credentials
//!   [`crate::child_env`] removes; [`remote_command`] (fetching a
//!   reference) keeps the user's own ssh, askpass and proxy variables,
//!   which no repository can set.
//!
//! A refused command is still a `git` command: it fails at once, before
//! git reads any config, with `fatal: cannot change to
//! '/dev/null/codesmith refused git here: <why>'` on stderr.
//!
//! OpenCode runs its git with `core.fsmonitor=false` and its diffs with
//! `--no-ext-diff`, and nothing more.

use std::path::Path;
use std::process::Command;
use std::sync::OnceLock;

/// The program.
pub const GIT: &str = "git";

/// The diff option that keeps git from running `git status` inside each
/// submodule (a separate repository with its own config) to see whether
/// its files changed: a submodule whose recorded commit moved still shows.
/// Work-tree `status` calls take it too.
pub const SUBMODULE_SAFETY: &str = "--ignore-submodules=dirty";

/// Arguments every diff-producing subcommand (`diff`, `show`, `log -p`)
/// takes after its name.
pub const DIFF_SAFETY: [&str; 3] = ["--no-ext-diff", "--no-textconv", SUBMODULE_SAFETY];

/// The variables `git rev-parse --local-env-vars` names (what git exports
/// to a hook about the repository it runs in), and the config-injection
/// variables: inherited, they would point CodeSmith's git at another
/// repository or config.
pub const LOCAL_ENV_VARS: &[&str] = &[
    "GIT_ALTERNATE_OBJECT_DIRECTORIES",
    "GIT_CONFIG",
    "GIT_CONFIG_PARAMETERS",
    "GIT_CONFIG_COUNT",
    "GIT_OBJECT_DIRECTORY",
    "GIT_DIR",
    "GIT_WORK_TREE",
    "GIT_IMPLICIT_WORK_TREE",
    "GIT_GRAFT_FILE",
    "GIT_INDEX_FILE",
    "GIT_NO_REPLACE_OBJECTS",
    "GIT_REPLACE_REF_BASE",
    "GIT_PREFIX",
    "GIT_INTERNAL_SUPER_PREFIX",
    "GIT_SHALLOW_FILE",
    "GIT_COMMON_DIR",
    "GIT_NAMESPACE",
    "GIT_CEILING_DIRECTORIES",
    "GIT_DISCOVERY_ACROSS_FILESYSTEM",
    "GIT_QUARANTINE_PATH",
];

/// Variables every command loses: programs git would run that no
/// CodeSmith command needs.
const PROGRAM_VARS: &[&str] = &[
    "GIT_EXTERNAL_DIFF",
    "GIT_PAGER",
    "GIT_EDITOR",
    "GIT_SEQUENCE_EDITOR",
    "GIT_PROTOCOL_FROM_USER",
];

/// Variables a local command also loses: the programs a transport runs.
/// A [`remote_command`] keeps the user's own.
const TRANSPORT_PROGRAM_VARS: &[&str] = &[
    "GIT_SSH_COMMAND",
    "GIT_SSH",
    "GIT_ASKPASS",
    "SSH_ASKPASS",
    "GIT_PROXY_COMMAND",
];

/// The transports a [`remote_command`] may use, besides `file` when it is
/// allowed: git's built-in network ones.
const REMOTE_TRANSPORTS: &[&str] = &["https", "http", "ssh", "git"];

/// The settings (as `git config --get-regexp` spells them: section and
/// key lowercased) that name a program to run, or (`filter.*.required`)
/// make a missing one fatal.
pub const DANGEROUS: &str = concat!(
    "^(",
    r"core\.(hookspath|fsmonitor|pager|sshcommand|askpass|gitproxy|alternaterefscommand|editor)",
    r"|diff\.external|sequence\.editor|pager\..+|interactive\.difffilter",
    r"|filter\..+\.(clean|smudge|process|required)",
    r"|diff\..+\.(textconv|command)",
    r"|merge\..+\.driver",
    r"|credential\.(.+\.)?helper",
    r"|gpg\.(.+\.)?program|gpg\.ssh\.defaultkeycommand",
    r"|remote\..+\.(uploadpack|receivepack|proxy)",
    r"|uploadpack\.packobjectshook",
    r"|(diff|merge)tool\..+\.(cmd|path)|trailer\..+\.(command|cmd)",
    ")$"
);

/// Whether git takes the first value of `key` (a [`DANGEROUS`] name as
/// `git config` lists it), so that an override appended after the
/// repository's own value is ignored: `remote.<name>.uploadpack` and
/// `receivepack` ("more than one uploadpack given, using the first") and
/// `core.gitProxy` (the first matching entry wins).
pub fn first_wins(key: &str) -> bool {
    let remote = |suffix: &str| {
        key.strip_prefix("remote.")
            .and_then(|k| k.strip_suffix(suffix))
            .is_some_and(|name| !name.is_empty())
    };
    key == "core.gitproxy" || remote(".uploadpack") || remote(".receivepack")
}

/// The [`first_wins`] settings, as a pattern for `git config
/// --get-regexp`.
pub const FIRST_WINS: &str = r"^(remote\..+\.(uploadpack|receivepack)|core\.gitproxy)$";

/// The oldest git that reads `GIT_CONFIG_COUNT`.
const CONFIG_COUNT_SINCE: (u32, u32) = (2, 31);

fn null_device() -> &'static str {
    if cfg!(windows) {
        "NUL"
    } else {
        "/dev/null"
    }
}

/// The settings fixed on every command, whatever any config says. All are
/// single-valued and git takes the last value, so these, given last, win.
fn fixed(file: &str) -> Vec<(String, String)> {
    [
        ("core.hooksPath", null_device()),
        ("core.fsmonitor", "false"),
        ("core.pager", "cat"),
        ("diff.external", ""),
        // The default only: a submodule's own `ignore` setting wins over
        // it, so work-tree diffs and status also take `SUBMODULE_SAFETY`.
        ("diff.ignoreSubmodules", "dirty"),
        ("submodule.recurse", "false"),
        ("fetch.recurseSubmodules", "false"),
        ("log.showSignature", "false"),
        ("protocol.ext.allow", "never"),
        ("protocol.file.allow", file),
    ]
    .iter()
    .map(|(k, v)| (k.to_string(), v.to_string()))
    .collect()
}

/// The value a repository's own setting `key` is replaced with when the
/// user sets none.
fn neutral(key: &str) -> &'static str {
    if key.ends_with(".required") {
        "false"
    } else if key.starts_with("diff.") && key.ends_with(".textconv") {
        // Identity: an empty textconv would make a diff fail.
        "cat"
    } else {
        ""
    }
}

/// What a command will run with: the overrides that put the user's own
/// values back in force, or why it is refused.
type Plan = Result<Vec<(String, String)>, String>;

/// Every scope's [`DANGEROUS`] settings, as `git config --show-scope -z
/// --get-regexp` lists them; `None` when they couldn't be listed.
///
/// The listing runs on every command and is not cached: which files git
/// reads is not knowable from their stamps alone. An `includeIf
/// "onbranch:..."` file starts applying when only `HEAD` changes, a
/// `gitdir:` one when the path does, and an included file may be named
/// relative to another; a cache keyed on the config files would miss
/// each of those and leave a planted program in force.
fn listing(dir: &Path, git_dir: Option<&Path>, work_tree: Option<&Path>) -> Option<String> {
    let mut c = bare(dir, git_dir, work_tree, None);
    c.env_remove("GIT_CONFIG_COUNT");
    let out = c
        .args(["config", "--show-scope", "-z", "--get-regexp", DANGEROUS])
        .stdin(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .output()
        .ok()?;
    match out.status.code() {
        Some(0) => Some(String::from_utf8_lossy(&out.stdout).into_owned()),
        // Nothing matched.
        Some(1) if out.stdout.is_empty() => Some(String::new()),
        // An option this git lacks, a config it can't parse, a signal.
        _ => None,
    }
}

/// The plan for a command, from its [`listing`]: `count` says whether this
/// git reads `GIT_CONFIG_COUNT`, and `remote` whether the command may use
/// a transport.
fn plan(listing: Option<&str>, count: bool, remote: bool) -> Plan {
    let Some(listing) = listing else {
        return Err(
            "its config could not be listed (a config git can't parse, or a git older than 2.26)"
                .into(),
        );
    };
    let entries = entries(listing);
    // `command` is only this module's own `-c` settings: the user's
    // `GIT_CONFIG_PARAMETERS` is cleared.
    let trusted = |s: &str| matches!(s, "system" | "global" | "command");
    let mut keys: Vec<&str> = entries
        .iter()
        .filter(|(s, _, _)| !trusted(s))
        .map(|(_, k, _)| k.as_str())
        .collect();
    keys.sort();
    keys.dedup();
    let Some(first) = keys.first() else {
        return Ok(vec![]);
    };
    if !count {
        return Err(format!(
            "the repository's own config sets {}, and a git older than 2.31 cannot be made to \
             ignore it",
            printable(first)
        ));
    }
    if remote {
        if let Some(k) = keys.iter().find(|k| first_wins(k)) {
            return Err(format!(
                "the repository's own config sets {}, a program git would run",
                printable(k)
            ));
        }
    }
    let mut out = Vec::new();
    // A first-value setting can't be overridden, and a local command
    // never reaches a transport that would run it.
    for k in keys.into_iter().filter(|k| !first_wins(k)) {
        let mine: Vec<&str> = entries
            .iter()
            .filter(|(s, key, _)| trusted(s) && key == k)
            .map(|(_, _, v)| v.as_str())
            .collect();
        // An empty value resets a list (`credential.helper`); a single
        // value is the last one.
        out.push((k.to_string(), String::new()));
        if mine.is_empty() {
            out.push((k.to_string(), neutral(k).to_string()));
        } else {
            out.extend(mine.into_iter().map(|v| (k.to_string(), v.to_string())));
        }
    }
    Ok(out)
}

/// `git config --show-scope -z --get-regexp` output, `scope NUL key LF
/// value NUL` entries, as (scope, key, value).
fn entries(listing: &str) -> Vec<(String, String, String)> {
    let mut parts = listing.split('\0');
    let mut entries = Vec::new();
    while let (Some(scope), Some(kv)) = (parts.next(), parts.next()) {
        if scope.is_empty() {
            break;
        }
        let (k, v) = kv.split_once('\n').unwrap_or((kv, ""));
        entries.push((scope.to_string(), k.to_string(), v.to_string()));
    }
    entries
}

/// [`plan`]'s overrides for a modern git and a local command.
#[cfg(test)]
fn overrides_from(listing: &str) -> Vec<(String, String)> {
    plan(Some(listing), true, false).unwrap_or_default()
}

/// A setting's name as a refusal shows it: a repository chooses its
/// subsection names, which may hold anything but a newline.
fn printable(key: &str) -> String {
    key.chars()
        .take(120)
        .map(|c| {
            if c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_' | '*' | ':' | '/') {
                c
            } else {
                '?'
            }
        })
        .collect()
}

/// `(major, minor)` from `git --version` output such as `git version
/// 2.54.0 (Apple Git-157)` or `git version 2.43.0.windows.1`.
fn parse_version(s: &str) -> Option<(u32, u32)> {
    let v = s.trim().strip_prefix("git version ")?;
    let mut it = v.split(|c: char| !c.is_ascii_digit());
    let major = it.next()?.parse().ok()?;
    let minor = it.next()?.parse().ok()?;
    Some((major, minor))
}

/// Whether the installed git reads `GIT_CONFIG_COUNT`, asked once per
/// process. A version that can't be read counts as too old: commands
/// then run only where the repository sets nothing dangerous.
fn reads_config_count() -> bool {
    static SUPPORTED: OnceLock<bool> = OnceLock::new();
    *SUPPORTED.get_or_init(|| {
        let mut c = Command::new(GIT);
        for v in LOCAL_ENV_VARS {
            c.env_remove(v);
        }
        c.arg("--version")
            .stdin(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .output()
            .ok()
            .and_then(|o| parse_version(&String::from_utf8_lossy(&o.stdout)))
            .is_some_and(|v| v >= CONFIG_COUNT_SINCE)
    })
}

/// The transports a [`remote_command`] may use: [`REMOTE_TRANSPORTS`] and
/// `file` when allowed, narrowed to the user's own `GIT_ALLOW_PROTOCOL`
/// list when they set one.
fn allowed_transports(allow_file: bool, user: Option<&str>) -> String {
    let mut ours: Vec<&str> = REMOTE_TRANSPORTS.to_vec();
    if allow_file {
        ours.push("file");
    }
    if let Some(user) = user {
        let theirs: Vec<&str> = user.split(':').collect();
        ours.retain(|t| theirs.contains(t));
    }
    ours.join(":")
}

/// A `git` command in `dir` with only the environment cleanup and the
/// fixed `-c` settings, for listing the config itself. A `refusal` makes
/// git fail before it reads any config, saying why.
fn bare(
    dir: &Path,
    git_dir: Option<&Path>,
    work_tree: Option<&Path>,
    refusal: Option<&str>,
) -> Command {
    let mut c = Command::new(GIT);
    if let Some(why) = refusal {
        // `-C` is acted on as it is parsed, before anything else is read:
        // a directory under the null device never exists.
        c.arg("-C").arg(format!(
            "{}/codesmith refused git here: {why}",
            null_device()
        ));
    }
    for v in LOCAL_ENV_VARS {
        c.env_remove(v);
    }
    // No transport until `build` allows one: the listing never needs one.
    c.env_remove(crate::SERVER_TOKEN_VAR)
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("GIT_ALLOW_PROTOCOL", "")
        .env("GIT_NO_LAZY_FETCH", "1")
        .current_dir(dir)
        .arg("--no-pager");
    for (k, v) in fixed("never") {
        c.arg("-c").arg(format!("{k}={v}"));
    }
    if let Some(g) = git_dir {
        c.arg("--git-dir").arg(g);
    }
    if let Some(w) = work_tree {
        c.arg("--work-tree").arg(w);
    }
    c
}

fn build(
    dir: &Path,
    git_dir: Option<&Path>,
    work_tree: Option<&Path>,
    allow_file: bool,
    remote: bool,
) -> Command {
    let plan = plan(
        listing(dir, git_dir, work_tree).as_deref(),
        reads_config_count(),
        remote,
    );
    let mut c = bare(
        dir,
        git_dir,
        work_tree,
        plan.as_ref().err().map(String::as_str),
    );
    for v in PROGRAM_VARS {
        c.env_remove(v);
    }
    let file = if remote && allow_file {
        "always"
    } else {
        "never"
    };
    if remote {
        let user = std::env::var("GIT_ALLOW_PROTOCOL").ok();
        c.env(
            "GIT_ALLOW_PROTOCOL",
            allowed_transports(allow_file, user.as_deref()),
        );
    } else {
        crate::child_env::scrub(&mut c);
        for v in TRANSPORT_PROGRAM_VARS {
            c.env_remove(v);
        }
    }
    // The repository's overrides, then the fixed settings again (so they
    // win there too, as `-c` does for a git without `GIT_CONFIG_COUNT`).
    let mut all = plan.unwrap_or_default();
    all.extend(fixed(file));
    c.env("GIT_CONFIG_COUNT", all.len().to_string());
    for (i, (k, v)) in all.iter().enumerate() {
        c.env(format!("GIT_CONFIG_KEY_{i}"), k);
        c.env(format!("GIT_CONFIG_VALUE_{i}"), v);
    }
    // `-c` from `bare` is file.allow=never; a remote command may change it.
    if file != "never" {
        c.arg("-c").arg(format!("protocol.file.allow={file}"));
    }
    c
}

/// A hardened `git` command run in `dir`, for the repository there.
/// Callers add the subcommand and its arguments. It can use no transport.
pub fn command(dir: &Path) -> Command {
    build(dir, None, None, false, false)
}

/// [`command`] for a repository named explicitly: its git dir and work
/// tree (CodeSmith's snapshot repository).
pub fn command_in(dir: &Path, git_dir: &Path, work_tree: &Path) -> Command {
    build(dir, Some(git_dir), Some(work_tree), false, false)
}

/// A hardened command that may reach a remote (the reference cache): the
/// user's own ssh, askpass, proxy and credential settings stay in force,
/// only git's built-in network transports may be used, and `file://` (or
/// a plain path) only when `allow_file`.
pub fn remote_command(dir: &Path, allow_file: bool) -> Command {
    build(dir, None, None, allow_file, true)
}

/// Plain git for tests that build repository fixtures: none of the
/// hardening (a fixture may want hooks or filters), but the
/// [`LOCAL_ENV_VARS`] are cleared, so a test run inside a git hook (the
/// pre-push CI run) never writes to the hook's repository.
#[doc(hidden)]
pub fn fixture() -> Command {
    let mut c = Command::new(GIT);
    for v in LOCAL_ENV_VARS {
        c.env_remove(v);
    }
    c
}

#[cfg(test)]
#[path = "git_hardening_tests.rs"]
mod hardening_tests;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn repository_settings_are_replaced_by_the_users_or_neutralized() {
        let listing = concat!(
            "global\0credential.helper\nosxkeychain\0",
            "local\0credential.helper\n!evil\0",
            "local\0filter.lfs.process\nevil\0",
            "global\0filter.lfs.process\ngit-lfs filter-process\0",
            "local\0filter.x=y.clean\nevil\0",
            "local\0diff.pic.textconv\nevil\0",
            "global\0core.sshcommand\nssh -i k\0",
            "worktree\0core.askpass\nevil\0",
        );
        let o = overrides_from(listing);
        let pairs: Vec<(&str, &str)> = o.iter().map(|(k, v)| (k.as_str(), v.as_str())).collect();
        assert_eq!(
            pairs,
            [
                ("core.askpass", ""),
                ("core.askpass", ""),
                ("credential.helper", ""),
                ("credential.helper", "osxkeychain"),
                ("diff.pic.textconv", ""),
                ("diff.pic.textconv", "cat"),
                ("filter.lfs.process", ""),
                ("filter.lfs.process", "git-lfs filter-process"),
                ("filter.x=y.clean", ""),
                ("filter.x=y.clean", ""),
            ]
        );
        assert!(overrides_from("").is_empty());
    }

    /// A `Command::new("git")` anywhere in the workspace's sources outside
    /// this module, or a raw `hg` command outside [`crate::hg`],
    /// bypasses the hardening. Tests build repository fixtures with
    /// [`fixture`]; a raw one must say `git-guard: test fixture` (or
    /// `hg-guard: test fixture`) on the line or the one above, and the
    /// test-only files listed here are fixtures throughout.
    #[test]
    fn every_host_git_and_hg_command_comes_from_the_hardened_builder() {
        const TEST_ONLY_FILES: &[&str] = &["tui/diff_source_oc.rs", "tui/parity_browser.rs"];
        // (program, its builder, the fixture marker)
        const GUARDED: &[(&str, &str, &str)] = &[
            (
                "git",
                "codesmith-core/src/git.rs",
                "git-guard: test fixture",
            ),
            ("hg", "codesmith-core/src/hg.rs", "hg-guard: test fixture"),
        ];
        let crates = Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap();
        let mut offenders = Vec::new();
        let mut stack = vec![crates.to_path_buf()];
        while let Some(d) = stack.pop() {
            for e in std::fs::read_dir(&d).unwrap().flatten() {
                let p = e.path();
                let name = e.file_name();
                if p.is_dir() {
                    if name != "target" && name != "tests" && name != "benches" {
                        stack.push(p);
                    }
                    continue;
                }
                let Some(rel) = p.to_str() else { continue };
                if !rel.ends_with(".rs")
                    || !rel.contains("/src/")
                    || TEST_ONLY_FILES.iter().any(|f| rel.ends_with(f))
                {
                    continue;
                }
                let text = std::fs::read_to_string(&p).unwrap();
                offenders.extend(raw_commands(rel, &text, GUARDED));
            }
        }
        assert!(
            offenders.is_empty(),
            "run host git through codesmith_core::git::command and hg through \
             codesmith_core::hg::command: {offenders:#?}"
        );
    }

    /// The unmarked raw `Command::new` of a guarded program in `text`
    /// (the file `rel`), as `rel:line`.
    fn raw_commands(rel: &str, text: &str, guarded: &[(&str, &str, &str)]) -> Vec<String> {
        let lines: Vec<&str> = text.lines().collect();
        let mut out = Vec::new();
        for (program, builder, mark) in guarded {
            if rel.ends_with(builder) {
                continue;
            }
            let needle = format!("Command::new(\"{program}\"");
            for (i, l) in lines.iter().enumerate() {
                let squashed: String = l.chars().filter(|c| !c.is_whitespace()).collect();
                if !squashed.contains(&needle) {
                    continue;
                }
                let marked = |j: usize| lines.get(j).is_some_and(|x| x.contains(mark));
                if !(marked(i) || (i > 0 && marked(i - 1))) {
                    out.push(format!("{rel}:{}", i + 1));
                }
            }
        }
        out
    }

    #[test]
    fn the_guard_catches_raw_git_and_hg() {
        let guarded = &[
            ("git", "src/git.rs", "git-guard: test fixture"),
            ("hg", "src/hg.rs", "hg-guard: test fixture"),
        ];
        let text = concat!(
            "let a = Command::new(\"hg\");\n",
            "let b = Command :: new( \"git\" );\n",
            "// hg-guard: test fixture\n",
            "let c = Command::new(\"hg\");\n",
            "let d = Command::new(\"hg\"); // git-guard: test fixture\n",
        );
        assert_eq!(
            raw_commands("x/src/vcs.rs", text, guarded),
            ["x/src/vcs.rs:2", "x/src/vcs.rs:1", "x/src/vcs.rs:5"]
        );
        assert_eq!(
            raw_commands("x/src/hg.rs", text, guarded),
            ["x/src/hg.rs:2"]
        );
    }
}
