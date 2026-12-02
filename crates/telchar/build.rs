//! Embeds a build id, so two builds of the same version can be told apart
//! (D85): `TELCHAR_BUILD_ID` when it's set (a release script can set it),
//! else the commit this was built from, when it's built from a git
//! checkout; empty otherwise. `telchar --version` shows it.

use std::process::Command;

fn git(args: &[&str]) -> Option<String> {
    let out = Command::new("git").args(args).output().ok()?;
    if !out.status.success() {
        return None;
    }
    let s = String::from_utf8(out.stdout).ok()?.trim().to_string();
    (!s.is_empty()).then_some(s)
}

fn main() {
    println!("cargo:rerun-if-env-changed=TELCHAR_BUILD_ID");
    let id = match std::env::var("TELCHAR_BUILD_ID") {
        Ok(v) if !v.trim().is_empty() => v.trim().to_string(),
        _ => {
            // Built again when HEAD moves (a commit, a checkout).
            for path in ["HEAD", "packed-refs"] {
                if let Some(p) = git(&["rev-parse", "--git-path", path]) {
                    println!("cargo:rerun-if-changed={p}");
                }
            }
            if let Some(r) = git(&["symbolic-ref", "-q", "HEAD"]) {
                if let Some(p) = git(&["rev-parse", "--git-path", &r]) {
                    println!("cargo:rerun-if-changed={p}");
                }
            }
            git(&["rev-parse", "--short=12", "HEAD"]).unwrap_or_default()
        }
    };
    // Only what's safe in a version line.
    let id: String = id
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '.' | '_' | '+'))
        .take(40)
        .collect();
    println!("cargo:rustc-env=TELCHAR_BUILD_ID={id}");
}
