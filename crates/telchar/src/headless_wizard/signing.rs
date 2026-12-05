//! Giving a headless agent a signing key (D101): a subkey of the user's
//! own key, or a key file, imported into a GPG home of the agent's own
//! with no passphrase, then checked by signing a test commit with no
//! terminal.
//!
//! Everything runs `gpg` and `git` with an explicit `GNUPGHOME` (none for
//! the user's own, which is then gpg's default or the user's `GNUPGHOME`),
//! so tests work in throwaway GPG homes. A secret key only ever travels
//! through a pipe, never a file.

use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

/// A key in a GPG home's secret keyring, from `gpg -K --with-colons`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SecretKey {
    pub fpr: String,
    /// Its primary key's first user id (for a subkey too).
    pub uid: String,
    /// A subkey (`ssb`), not a primary (`sec`).
    pub sub: bool,
    /// It can sign (`s` among its capabilities).
    pub can_sign: bool,
    /// Its secret part is here, not a stub (`#`) or on a card (`>`).
    pub secret: bool,
    /// Its primary's fingerprint.
    pub primary: String,
    /// Revoked, expired or disabled.
    pub unusable: bool,
}

/// `gpg` in one GPG home.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Gpg {
    pub program: PathBuf,
    /// `GNUPGHOME`; `None`: the user's own (left as the environment has
    /// it).
    pub home: Option<PathBuf>,
    /// Arguments added to the commands that may ask a passphrase
    /// (`--quick-add-key`, the export). Empty for the user's own
    /// pinentry; tests pass a loopback passphrase.
    pub unlock: Vec<String>,
}

fn printable(s: &str) -> String {
    s.chars()
        .filter(|c| !c.is_control() || *c == '\n')
        .collect::<String>()
        .trim()
        .to_string()
}

impl Gpg {
    pub fn new(program: impl Into<PathBuf>, home: Option<PathBuf>) -> Gpg {
        Gpg {
            program: program.into(),
            home,
            unlock: Vec::new(),
        }
    }

    pub fn cmd(&self) -> Command {
        let mut c = Command::new(&self.program);
        if let Some(h) = &self.home {
            c.env("GNUPGHOME", h);
        }
        c.env_remove(telchar_core::SERVER_TOKEN_VAR);
        c
    }

    /// Run with `args`, no terminal; stdout, or why it failed.
    fn run(&self, args: &[&str]) -> Result<String, String> {
        let out = self
            .cmd()
            .args(args)
            .stdin(Stdio::null())
            .output()
            .map_err(|e| format!("running {}: {e}", self.program.display()))?;
        if out.status.success() {
            Ok(String::from_utf8_lossy(&out.stdout).into_owned())
        } else {
            Err(format!(
                "{} {} failed: {}",
                self.program.display(),
                args.first().copied().unwrap_or(""),
                printable(&String::from_utf8_lossy(&out.stderr))
            ))
        }
    }

    /// Every key in the secret keyring.
    pub fn secret_keys(&self) -> Result<Vec<SecretKey>, String> {
        let out = self.run(&["--batch", "--with-colons", "--fixed-list-mode", "-K"])?;
        Ok(parse_colons(&out))
    }

    /// The primary keys whose secret is here, to pick one to make a subkey
    /// of.
    pub fn primaries(&self) -> Result<Vec<SecretKey>, String> {
        Ok(self
            .secret_keys()?
            .into_iter()
            .filter(|k| !k.sub && k.secret && !k.unusable)
            .collect())
    }

    /// Make a new ed25519 signing subkey of `primary`, valid a year
    /// (`gpg --quick-add-key FPR ed25519 sign 1y`). With `terminal`, gpg
    /// shares this terminal, so the user's pinentry asks the passphrase.
    /// The new subkey's fingerprint.
    pub fn add_signing_subkey(&self, primary: &str, terminal: bool) -> Result<String, String> {
        check_fpr(primary)?;
        let before: Vec<String> = self
            .secret_keys()?
            .into_iter()
            .filter(|k| k.sub)
            .map(|k| k.fpr)
            .collect();
        let mut c = self.cmd();
        c.args(&self.unlock);
        if !terminal {
            c.arg("--batch");
        }
        c.args(["--quick-add-key", primary, "ed25519", "sign", "1y"]);
        if terminal {
            if std::env::var_os("GPG_TTY").is_none() {
                if let Some(t) = tty_name() {
                    c.env("GPG_TTY", t);
                }
            }
            let st = c
                .status()
                .map_err(|e| format!("running {}: {e}", self.program.display()))?;
            if !st.success() {
                return Err(format!("gpg couldn't make the subkey ({st})"));
            }
        } else {
            let out = c
                .stdin(Stdio::null())
                .output()
                .map_err(|e| format!("running {}: {e}", self.program.display()))?;
            if !out.status.success() {
                return Err(format!(
                    "gpg couldn't make the subkey: {}",
                    printable(&String::from_utf8_lossy(&out.stderr))
                ));
            }
        }
        let made: Vec<SecretKey> = self
            .secret_keys()?
            .into_iter()
            .filter(|k| k.sub && k.primary == primary && k.can_sign && !before.contains(&k.fpr))
            .collect();
        match made.as_slice() {
            [k] => Ok(k.fpr.clone()),
            [] => Err("gpg said it made the subkey, but no new signing subkey is there".into()),
            _ => Err("more than one new signing subkey appeared; pick it by hand".into()),
        }
    }

    /// Export only subkey `sub` (`SUB!`: its primary's public part and a
    /// stub of its secret come along) and import it into `to`, through a
    /// pipe. The export may ask the passphrase (`terminal`: on this
    /// terminal).
    pub fn export_subkey_into(&self, sub: &str, to: &Gpg, terminal: bool) -> Result<(), String> {
        check_fpr(sub)?;
        let mut exp = self.cmd();
        exp.args(&self.unlock);
        if !terminal {
            exp.arg("--batch");
        }
        exp.args(["--armor", "--export-secret-subkeys", &format!("{sub}!")])
            .stdout(Stdio::piped());
        if terminal {
            if std::env::var_os("GPG_TTY").is_none() {
                if let Some(t) = tty_name() {
                    exp.env("GPG_TTY", t);
                }
            }
            exp.stderr(Stdio::inherit());
        } else {
            exp.stdin(Stdio::null()).stderr(Stdio::piped());
        }
        let mut child = exp
            .spawn()
            .map_err(|e| format!("running {}: {e}", self.program.display()))?;
        let stdout = child.stdout.take().ok_or("no pipe from gpg")?;
        let imp = to
            .cmd()
            .args(["--batch", "--import"])
            .stdin(Stdio::from(stdout))
            .output()
            .map_err(|e| format!("running {}: {e}", to.program.display()));
        let exported = child.wait_with_output().map_err(|e| format!("gpg: {e}"))?;
        if !exported.status.success() {
            return Err(format!(
                "gpg couldn't export the subkey: {}",
                printable(&String::from_utf8_lossy(&exported.stderr))
            ));
        }
        let imp = imp?;
        if !imp.status.success() {
            return Err(format!(
                "gpg couldn't import the subkey: {}",
                printable(&String::from_utf8_lossy(&imp.stderr))
            ));
        }
        let have = to.secret_keys()?;
        if !have.iter().any(|k| k.fpr == sub && k.secret) {
            return Err(
                "the subkey's secret didn't arrive (gpg may have needed the passphrase)".into(),
            );
        }
        Ok(())
    }

    /// Import the armored secret key in `file`, read here and piped to
    /// gpg. `Err` when it holds no secret key that can sign.
    pub fn import_file(&self, file: &Path) -> Result<String, String> {
        let bytes = read_key_file(file)?;
        let mut c = self
            .cmd()
            .args(["--batch", "--import"])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|e| format!("running {}: {e}", self.program.display()))?;
        if let Some(mut i) = c.stdin.take() {
            let _ = i.write_all(&bytes);
        }
        let out = c.wait_with_output().map_err(|e| format!("gpg: {e}"))?;
        if !out.status.success() {
            return Err(format!(
                "gpg couldn't import {}: {}",
                file.display(),
                printable(&String::from_utf8_lossy(&out.stderr))
            ));
        }
        self.signing_key().ok_or_else(|| {
            format!(
                "{} has no secret key that can sign: export one with gpg --armor --export-secret-subkeys KEY!",
                file.display()
            )
        })
    }

    /// The key here that signs: a usable signing subkey whose secret is
    /// here (the newest listed), else such a primary.
    pub fn signing_key(&self) -> Option<String> {
        let keys = self.secret_keys().ok()?;
        let ok = |k: &&SecretKey| k.can_sign && k.secret && !k.unusable;
        keys.iter()
            .filter(|k| k.sub)
            .rfind(ok)
            .or_else(|| keys.iter().filter(|k| !k.sub).find(ok))
            .map(|k| k.fpr.clone())
    }

    /// Whether `key` signs here with nobody to ask (no passphrase).
    pub fn signs_unattended(&self, key: &str) -> bool {
        let Ok(mut c) = self
            .cmd()
            .args([
                "--batch",
                "--pinentry-mode",
                "error",
                "--local-user",
                &format!("{key}!"),
                "--detach-sign",
                "--output",
                "-",
            ])
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
        else {
            return false;
        };
        if let Some(mut i) = c.stdin.take() {
            let _ = i.write_all(b"telchar headless signing check\n");
        }
        c.wait().is_ok_and(|s| s.success())
    }

    /// Remove `key`'s passphrase here (`gpg --passwd` with the passphrase
    /// given once through gpg's command channel, and an empty new one).
    pub fn remove_passphrase(&self, key: &str, passphrase: &str) -> Result<(), String> {
        check_fpr(key)?;
        if passphrase.contains(['\n', '\r']) {
            return Err("a passphrase can't hold a line break".into());
        }
        let mut c = self
            .cmd()
            .args([
                "--batch",
                "--pinentry-mode",
                "loopback",
                "--command-fd",
                "0",
                "--status-fd",
                "2",
                "--passwd",
                &format!("{key}!"),
            ])
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|e| format!("running {}: {e}", self.program.display()))?;
        if let Some(mut i) = c.stdin.take() {
            // The old passphrase, then the new one (empty), then a yes to
            // keeping it without one, should gpg ask.
            let _ = i.write_all(format!("{passphrase}\n\ny\n").as_bytes());
        }
        let out = c.wait_with_output().map_err(|e| format!("gpg: {e}"))?;
        let status = String::from_utf8_lossy(&out.stderr);
        if status.contains("Bad passphrase") {
            return Err("that passphrase is wrong".into());
        }
        if status.contains("[GNUPG:] SUCCESS keyedit.passwd") && self.signs_unattended(key) {
            Ok(())
        } else {
            Err(format!(
                "gpg couldn't remove the passphrase: {}",
                printable(
                    &status
                        .lines()
                        .filter(|l| !l.starts_with("[GNUPG:]"))
                        .collect::<Vec<_>>()
                        .join("\n")
                )
            ))
        }
    }

    /// Trust `primary` fully here (the user's own key, so the agent's
    /// signatures show as good, `G`).
    pub fn trust(&self, primary: &str) -> Result<(), String> {
        check_fpr(primary)?;
        let mut c = self
            .cmd()
            .args(["--batch", "--import-ownertrust"])
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|e| format!("running {}: {e}", self.program.display()))?;
        if let Some(mut i) = c.stdin.take() {
            let _ = i.write_all(format!("{primary}:6:\n").as_bytes());
        }
        let out = c.wait_with_output().map_err(|e| format!("gpg: {e}"))?;
        if out.status.success() {
            Ok(())
        } else {
            Err(format!(
                "gpg couldn't set the trust: {}",
                printable(&String::from_utf8_lossy(&out.stderr))
            ))
        }
    }

    /// Stop this home's gpg-agent (before the home moves).
    pub fn kill_agent(&self) {
        let gpgconf = self
            .program
            .parent()
            .map(|d| d.join("gpgconf"))
            .filter(|p| p.is_file())
            .unwrap_or_else(|| PathBuf::from("gpgconf"));
        let mut c = Command::new(gpgconf);
        if let Some(h) = &self.home {
            c.env("GNUPGHOME", h);
        }
        let _ = c
            .args(["--kill", "gpg-agent"])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();
    }
}

/// What the agent's GPG home says to gpg: never ask for a passphrase
/// (nobody is there to answer; a pinentry window must never open for it).
pub const AGENT_GPG_CONF: &str =
    "# Written by telchar headless: a headless agent never asks for a passphrase.\npinentry-mode error\n";

/// Make `dir` a fresh private GPG home (0700) for staging the agent's key.
pub fn new_home(dir: &Path) -> Result<Gpg, String> {
    telchar_core::paths::private_dir(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    Ok(Gpg::new("gpg", Some(dir.to_path_buf())))
}

/// `Ok` when `file` holds an armored secret key.
pub fn check_key_file(file: &Path) -> Result<(), String> {
    read_key_file(file).map(|_| ())
}

/// Read an armored secret key file, refusing anything else.
fn read_key_file(file: &Path) -> Result<Vec<u8>, String> {
    use std::io::Read;
    let meta = std::fs::metadata(file).map_err(|e| format!("{}: {e}", file.display()))?;
    if !meta.is_file() {
        return Err(format!("{} isn't a file", file.display()));
    }
    let mut bytes = Vec::new();
    std::fs::File::open(file)
        .and_then(|f| f.take(1024 * 1024).read_to_end(&mut bytes))
        .map_err(|e| format!("{}: {e}", file.display()))?;
    let text = String::from_utf8_lossy(&bytes);
    if !text.contains("-----BEGIN PGP PRIVATE KEY BLOCK-----") {
        return Err(format!(
            "{} isn't an armored secret key (-----BEGIN PGP PRIVATE KEY BLOCK-----)",
            file.display()
        ));
    }
    Ok(bytes)
}

/// `Err` unless `s` looks like a fingerprint or key id.
fn check_fpr(s: &str) -> Result<(), String> {
    if (16..=40).contains(&s.len()) && s.chars().all(|c| c.is_ascii_hexdigit()) {
        Ok(())
    } else {
        Err(format!("{s:?} isn't a key fingerprint"))
    }
}

fn tty_name() -> Option<String> {
    #[cfg(unix)]
    {
        // SAFETY: ttyname returns a static buffer or null.
        let p = unsafe { libc::ttyname(0) };
        if p.is_null() {
            return None;
        }
        // SAFETY: a NUL-terminated string from libc.
        let s = unsafe { std::ffi::CStr::from_ptr(p) };
        Some(s.to_string_lossy().into_owned())
    }
    #[cfg(not(unix))]
    None
}

/// The keys in `gpg -K --with-colons` output.
pub fn parse_colons(out: &str) -> Vec<SecretKey> {
    let mut keys: Vec<SecretKey> = Vec::new();
    let mut primary = String::new();
    let mut uid = String::new();
    // The record waiting for its `fpr` line.
    let mut pending: Option<SecretKey> = None;
    for line in out.lines() {
        let f: Vec<&str> = line.split(':').collect();
        let field = |i: usize| f.get(i).copied().unwrap_or("");
        match field(0) {
            "sec" | "ssb" => {
                if let Some(k) = pending.take() {
                    keys.push(k);
                }
                let validity = field(1);
                let caps = field(11);
                let token = field(14);
                pending = Some(SecretKey {
                    fpr: String::new(),
                    uid: String::new(),
                    sub: field(0) == "ssb",
                    can_sign: caps.contains('s'),
                    secret: !(token.starts_with('#') || token.starts_with('>')),
                    primary: String::new(),
                    unusable: matches!(validity, "r" | "e" | "d" | "i") || caps.contains('D'),
                });
            }
            "fpr" => {
                if let Some(mut k) = pending.take() {
                    k.fpr = field(9).to_string();
                    if !k.sub {
                        primary = k.fpr.clone();
                        uid.clear();
                    }
                    k.primary = primary.clone();
                    keys.push(k);
                }
            }
            "uid" if uid.is_empty() => {
                uid = unescape(field(9));
                for k in keys.iter_mut().filter(|k| k.primary == primary) {
                    if k.uid.is_empty() {
                        k.uid = uid.clone();
                    }
                }
            }
            _ => {}
        }
    }
    if let Some(k) = pending {
        keys.push(k);
    }
    // Subkeys listed after the uid get it too.
    let uids: Vec<(String, String)> = keys
        .iter()
        .filter(|k| !k.sub)
        .map(|k| (k.fpr.clone(), k.uid.clone()))
        .collect();
    for k in keys.iter_mut() {
        if k.uid.is_empty() {
            if let Some((_, u)) = uids.iter().find(|(f, _)| *f == k.primary) {
                k.uid = u.clone();
            }
        }
    }
    keys
}

/// gpg's `\xNN` escapes in a colon listing.
fn unescape(s: &str) -> String {
    let mut out = Vec::new();
    let b = s.as_bytes();
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'\\' && i + 3 < b.len() && b.get(i + 1) == Some(&b'x') {
            if let Ok(v) = u8::from_str_radix(&s[i + 2..i + 4], 16) {
                out.push(v);
                i += 4;
                continue;
            }
        }
        out.push(b[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// Sign a test commit in a throwaway repository with the agent's GPG home
/// `gnupg`, key `key`, and git identity, as the agent's service would:
/// its own `HOME` and git config, no terminal (a session of its own, stdin
/// closed), nothing of the user's git config. `Ok` when the commit's
/// signature is good and by `key`.
pub fn test_commit(
    gpg: &Gpg,
    gnupg: &Path,
    key: &str,
    name: &str,
    email: &str,
) -> Result<(), String> {
    check_fpr(key)?;
    let dir = telchar_core::paths::new_private_temp_dir("telchar-sign-check-")
        .map_err(|e| format!("making a throwaway folder: {e}"))?;
    let r = (|| {
        let home = dir.join("home");
        let repo = dir.join("repo");
        std::fs::create_dir_all(&home).map_err(|e| e.to_string())?;
        std::fs::create_dir_all(&repo).map_err(|e| e.to_string())?;
        let mut a = telchar_core::agents::Answers::new("check");
        a.git.name = Some(name.to_string());
        a.git.email = Some(email.to_string());
        a.signing = telchar_core::agents::Signing::Agent {
            subkey: key.to_string(),
        };
        let mut cfg = telchar_core::agents::gitconfig(&a);
        cfg.push_str(&format!(
            "[gpg]\n\tprogram = \"{}\"\n",
            gpg.program
                .display()
                .to_string()
                .replace('\\', "\\\\")
                .replace('"', "\\\"")
        ));
        std::fs::write(home.join(".gitconfig"), cfg).map_err(|e| e.to_string())?;
        let git = |args: &[&str]| -> Result<String, String> {
            // Telchar's hardened git, with the agent's HOME, GPG home and
            // git config, and none of the user's identity variables.
            let mut c = telchar_core::git::command(&repo);
            for v in [
                "GIT_AUTHOR_NAME",
                "GIT_AUTHOR_EMAIL",
                "GIT_COMMITTER_NAME",
                "GIT_COMMITTER_EMAIL",
                "EMAIL",
                "GPG_TTY",
                "GPG_AGENT_INFO",
            ] {
                c.env_remove(v);
            }
            c.args(args)
                .env("HOME", &home)
                .env("GNUPGHOME", gnupg)
                .env("GIT_CONFIG_NOSYSTEM", "1")
                .env("GIT_CONFIG_GLOBAL", home.join(".gitconfig"))
                .env("LANG", "C")
                .stdin(Stdio::null());
            #[cfg(unix)]
            {
                use std::os::unix::process::CommandExt;
                // SAFETY: setsid is async-signal-safe.
                unsafe {
                    c.pre_exec(|| {
                        libc::setsid();
                        Ok(())
                    });
                }
            }
            let out = c.output().map_err(|e| format!("running git: {e}"))?;
            if out.status.success() {
                Ok(String::from_utf8_lossy(&out.stdout).into_owned())
            } else {
                Err(format!(
                    "git {} failed: {}",
                    args.first().copied().unwrap_or(""),
                    printable(&String::from_utf8_lossy(&out.stderr))
                ))
            }
        };
        git(&["init", "-q"])?;
        git(&[
            "commit",
            "-q",
            "--allow-empty",
            "-m",
            "telchar headless: signing check",
        ])?;
        let shown = git(&["log", "-1", "--format=%G?%n%GF%n%GP"])?;
        let mut l = shown.lines();
        let status = l.next().unwrap_or("").trim();
        let signer = l.next().unwrap_or("").trim().to_string();
        if !matches!(status, "G" | "U") {
            return Err(format!(
                "the test commit's signature isn't good (git says {status:?})"
            ));
        }
        if !signer.eq_ignore_ascii_case(key) {
            return Err(format!("the test commit was signed by {signer}, not {key}"));
        }
        Ok(())
    })();
    Gpg::new(gpg.program.clone(), Some(gnupg.to_path_buf())).kill_agent();
    let _ = std::fs::remove_dir_all(&dir);
    r
}

/// The command that prints the user's public key, to publish again after
/// a subkey is added (forges verify the subkey through it).
pub fn republish_command(primary: &str) -> String {
    format!("gpg --armor --export {primary}")
}

#[cfg(test)]
#[path = "signing_tests.rs"]
pub(crate) mod tests;
