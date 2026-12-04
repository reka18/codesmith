//! `telchar headless sign` (D101): the command line around
//! [`telchar_core::sign_work`]. It gives the core a terminal to confirm on
//! (a person's act: there is no `--yes`), a pager for the diff, and
//! `$EDITOR` for squash messages, and fills the signing profile from flags
//! or the user's own git config.
//!
//! Until the agents module lands, an agent's NAME can't be resolved to its
//! repository, worktrees folder and profile: pass `--repo` and
//! `--worktrees`, and the profile flags.

use anyhow::{anyhow, bail, Context, Result};
use std::io::{IsTerminal, Read, Write};
use std::path::PathBuf;
use telchar_core::sign_work::{self, Git, Io, Mode, Profile, Request};

#[derive(clap::Subcommand)]
pub(crate) enum HeadlessCmd {
    /// Sign a headless agent's work: show its branches, scan them for
    /// forbidden terms and AI attribution, squash each into one commit
    /// (or --keep them), re-sign them as you, verify, and print the push
    /// and pull request commands without running them.
    Sign(SignArgs),
}

#[derive(clap::Args, Debug, Clone, Default)]
pub(crate) struct SignArgs {
    /// The agent whose work to sign. Named agents come with `telchar
    /// headless`; until then, pass --repo and --worktrees (and the branch,
    /// if any, as the only argument).
    #[arg(value_name = "NAME")]
    name: Option<String>,
    /// Sign only this branch.
    #[arg(value_name = "BRANCH")]
    branch: Option<String>,
    /// The repository the agent works in.
    #[arg(long, value_name = "PATH", requires = "worktrees")]
    repo: Option<PathBuf>,
    /// The folder holding the agent's worktrees of --repo.
    #[arg(long, value_name = "DIR", requires = "repo")]
    worktrees: Option<PathBuf>,
    /// Keep each branch's commits instead of squashing them into one.
    #[arg(long)]
    keep: bool,
    /// Compare branches with this ref (default: origin/HEAD, else main or
    /// master).
    #[arg(long, value_name = "REF")]
    base: Option<String>,
    /// A forbidden term, as a pattern matched without regard to case
    /// (repeatable). AI attribution is always looked for.
    #[arg(long = "forbid", value_name = "PATTERN")]
    forbid: Vec<String>,
    /// Sign even when forbidden terms or AI attribution are found.
    #[arg(long)]
    yes_forbidden: bool,
    /// The signer's name (default: your global git user.name).
    #[arg(long = "name", value_name = "NAME", id = "signer_name")]
    signer_name: Option<String>,
    /// The signer's email (default: your global git user.email).
    #[arg(long, value_name = "EMAIL")]
    email: Option<String>,
    /// The signing key (default: your global git user.signingkey).
    #[arg(long, value_name = "KEY")]
    key: Option<String>,
    /// The GPG home holding the key (default: $GNUPGHOME, else gpg's own).
    #[arg(long, value_name = "DIR")]
    gnupghome: Option<PathBuf>,
    /// The gpg program (default: your global git gpg.program, else gpg).
    #[arg(long, value_name = "PROGRAM")]
    gpg_program: Option<PathBuf>,
}

/// Run `telchar headless ...`.
pub(crate) fn run(what: HeadlessCmd) -> Result<()> {
    match what {
        HeadlessCmd::Sign(args) => {
            let git = Git::new();
            let req = request(&git, &args)?;
            let mut io = Terminal;
            sign_work::sign(&git, &req, &mut io).map(|_| ())
        }
    }
}

/// The repository, worktrees folder and branch the arguments name.
fn target(args: &SignArgs) -> Result<(PathBuf, PathBuf, Option<String>)> {
    match (&args.repo, &args.worktrees) {
        (Some(repo), Some(wt)) => {
            // Without a name to resolve, the one argument is the branch.
            let branch = match (&args.name, &args.branch) {
                (Some(_), Some(_)) => bail!(
                    "with --repo and --worktrees, give only the branch: agent names come with `telchar headless`"
                ),
                (b, None) | (None, b) => b.clone(),
            };
            Ok((repo.clone(), wt.clone(), branch))
        }
        _ => match &args.name {
            Some(n) => Err(anyhow!(
                "can't find the agent {n:?} yet: named agents come with `telchar headless`; \
                 pass --repo PATH --worktrees DIR [BRANCH]"
            )),
            None => Err(anyhow!(
                "say whose work to sign: --repo PATH --worktrees DIR [BRANCH]"
            )),
        },
    }
}

/// The sign request: the arguments, with the profile filled in from the
/// user's own (global or system) git config where flags leave it out.
fn request(git: &Git, args: &SignArgs) -> Result<Request> {
    let (repo, worktrees, branch) = target(args)?;
    let from_config = |key: &str| sign_work::user_config(git, &repo, key);
    let name = args
        .signer_name
        .clone()
        .or_else(|| from_config("user.name"))
        .ok_or_else(|| anyhow!("no signer name: pass --name or set git's user.name"))?;
    let email = args
        .email
        .clone()
        .or_else(|| from_config("user.email"))
        .ok_or_else(|| anyhow!("no signer email: pass --email or set git's user.email"))?;
    let key = args
        .key
        .clone()
        .or_else(|| from_config("user.signingkey"))
        .ok_or_else(|| anyhow!("no signing key: pass --key or set git's user.signingkey"))?;
    let gnupghome = args
        .gnupghome
        .clone()
        .or_else(|| std::env::var_os("GNUPGHOME").map(PathBuf::from))
        .filter(|p| !p.as_os_str().is_empty());
    let program = args
        .gpg_program
        .clone()
        .or_else(|| from_config("gpg.program").map(PathBuf::from));
    Ok(Request {
        repo,
        worktrees,
        branch,
        base: args.base.clone(),
        mode: if args.keep { Mode::Keep } else { Mode::Squash },
        forbidden: args.forbid.clone(),
        yes_forbidden: args.yes_forbidden,
        profile: Profile {
            name,
            email,
            key,
            gnupghome,
            program,
        },
    })
}

/// What the person sees and answers on: stdout, a pager, `$EDITOR`, and
/// `/dev/tty` for the confirmation.
struct Terminal;

/// Only a typed yes signs.
fn yes(line: &str) -> bool {
    matches!(line.trim(), "y" | "Y" | "yes" | "Yes" | "YES")
}

/// What the command says when there's no terminal to confirm on.
pub(crate) const NO_TERMINAL: &str = "signing needs a person to confirm it on a terminal, and there's none here: nothing was signed. Run `telchar headless sign` in your own terminal.";

impl Io for Terminal {
    fn say(&mut self, text: &str) {
        print!("{}", crate::render::safe(text));
        let _ = std::io::stdout().flush();
    }

    fn show_diff(&mut self, branch: &str, diff: &[u8]) {
        let text = crate::render::safe(&String::from_utf8_lossy(diff));
        if !std::io::stdout().is_terminal() {
            println!("{text}");
            return;
        }
        let pager = std::env::var("PAGER")
            .ok()
            .filter(|p| !p.trim().is_empty())
            .unwrap_or_else(|| "less".into());
        let child = std::process::Command::new("/bin/sh")
            .arg("-c")
            .arg(&pager)
            .stdin(std::process::Stdio::piped())
            .spawn();
        match child {
            Ok(mut c) => {
                if let Some(mut i) = c.stdin.take() {
                    let _ = i.write_all(text.as_bytes());
                }
                let _ = c.wait();
            }
            Err(_) => println!("{branch}:\n{text}"),
        }
    }

    fn confirm(&mut self, question: &str) -> Result<bool> {
        let mut tty = std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .open("/dev/tty")
            .map_err(|_| anyhow!(NO_TERMINAL))?;
        write!(tty, "{} [y/N] ", crate::render::safe(question))?;
        tty.flush()?;
        let mut line = Vec::new();
        let mut b = [0u8; 1];
        while let Ok(1) = tty.read(&mut b) {
            if b[0] == b'\n' {
                break;
            }
            line.push(b[0]);
        }
        Ok(yes(&String::from_utf8_lossy(&line)))
    }

    fn edit(&mut self, initial: &[u8]) -> Result<Vec<u8>> {
        sign_work::edit_with(&editor(), initial).context("editing the squash message")
    }
}

/// `$VISUAL`, else `$EDITOR`, else `vi`.
fn editor() -> String {
    ["VISUAL", "EDITOR"]
        .iter()
        .find_map(|v| std::env::var(v).ok().filter(|e| !e.trim().is_empty()))
        .unwrap_or_else(|| "vi".into())
}

#[cfg(test)]
mod tests {
    use super::*;
    use clap::Parser;

    #[derive(Parser)]
    struct T {
        #[command(subcommand)]
        what: HeadlessCmd,
    }

    fn parse(argv: &[&str]) -> std::result::Result<SignArgs, clap::Error> {
        let mut all = vec!["t"];
        all.extend(argv);
        T::try_parse_from(all).map(|t| match t.what {
            HeadlessCmd::Sign(a) => a,
        })
    }

    #[test]
    fn the_one_argument_with_repo_is_the_branch() {
        let a = parse(&["sign", "--repo", "/r", "--worktrees", "/w", "task-1"]).unwrap();
        let (r, w, b) = target(&a).unwrap();
        assert_eq!(
            (r, w, b.as_deref()),
            (PathBuf::from("/r"), PathBuf::from("/w"), Some("task-1"))
        );
        let a = parse(&["sign", "--repo", "/r", "--worktrees", "/w"]).unwrap();
        assert_eq!(target(&a).unwrap().2, None);
        let a = parse(&["sign", "--repo", "/r", "--worktrees", "/w", "a", "b"]).unwrap();
        assert!(target(&a)
            .unwrap_err()
            .to_string()
            .contains("only the branch"));
    }

    #[test]
    fn a_name_alone_says_named_agents_are_not_here_yet() {
        let a = parse(&["sign", "sk-work"]).unwrap();
        let e = target(&a).unwrap_err().to_string();
        assert!(e.contains("sk-work") && e.contains("--repo"), "{e}");
        let e = target(&parse(&["sign"]).unwrap()).unwrap_err().to_string();
        assert!(e.contains("--repo"), "{e}");
    }

    #[test]
    fn repo_and_worktrees_come_together() {
        assert!(parse(&["sign", "--repo", "/r"]).is_err());
        assert!(parse(&["sign", "--worktrees", "/w"]).is_err());
    }

    #[test]
    fn there_is_no_yes_flag() {
        for flag in ["--yes", "-y", "--no-confirm", "--force"] {
            assert!(
                parse(&["sign", "--repo", "/r", "--worktrees", "/w", flag]).is_err(),
                "{flag} must not exist: confirming stays a person's act"
            );
        }
    }

    #[test]
    fn only_a_typed_yes_confirms() {
        for l in ["y", "Y", "yes", " yes \r"] {
            assert!(yes(l), "{l:?}");
        }
        for l in ["", "n", "no", "yess", "sure", "ye"] {
            assert!(!yes(l), "{l:?}");
        }
    }

    #[test]
    fn profile_flags_win_over_config() {
        let a = parse(&[
            "sign",
            "--repo",
            "/nonexistent-repo",
            "--worktrees",
            "/w",
            "--name",
            "Signer",
            "--email",
            "signer@example.invalid",
            "--key",
            "ABCDEF0123456789",
            "--gnupghome",
            "/g",
            "--gpg-program",
            "/p/gpg",
            "--keep",
            "--forbid",
            "secret-client",
            "--yes-forbidden",
            "--base",
            "main",
        ])
        .unwrap();
        let r = request(&Git::new(), &a).unwrap();
        assert_eq!(
            r.profile,
            Profile {
                name: "Signer".into(),
                email: "signer@example.invalid".into(),
                key: "ABCDEF0123456789".into(),
                gnupghome: Some("/g".into()),
                program: Some("/p/gpg".into()),
            }
        );
        assert_eq!(r.mode, Mode::Keep);
        assert_eq!(r.forbidden, ["secret-client"]);
        assert!(r.yes_forbidden);
        assert_eq!(r.base.as_deref(), Some("main"));
    }

    #[test]
    fn the_help_says_nothing_is_pushed() {
        let h = crate::cli::help(&["headless", "sign"]);
        assert!(h.contains("without running them"), "{h}");
        assert!(h.contains("--keep") && h.contains("--yes-forbidden"), "{h}");
    }
}
