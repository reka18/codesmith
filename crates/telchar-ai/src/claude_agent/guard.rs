//! The one thing Telchar still checks when Claude Code runs its own tools
//! ([D96](../../../../DECISIONLOG.md#d96)): no tool call may change the
//! hosting files D92 protects (`hosting.json`, the host's list and folder,
//! its login service, Telchar's own tmux), whatever the user's Claude
//! settings allow, `bypassPermissions` included.
//!
//! Telchar's in-process `PreToolUse` and `PreSkillShellCommand` hooks ask
//! [`Guard::check`] about every call Claude Code is about to make, its
//! subagents' and plugins' included, before any permission rule or mode is
//! applied:
//!
//! - file tools (`Edit`, `Write`, `NotebookEdit` and any tool not known to
//!   only read) by their path arguments;
//! - shell commands (`Bash`, `PowerShell`, a skill's injected commands) by
//!   the paths their text names: best effort, as Telchar's own shell check;
//! - MCP tools by every path-like string in their arguments.
//!
//! A path is read as Claude Code would use it: `~` and `$HOME` expanded,
//! relative to the call's folder, `.` and `..` resolved, and symlinks
//! followed as far as the path exists, so a symlink to a protected file,
//! or a path through a symlinked folder, is caught by its real name.

use serde_json::Value;
use std::path::{Component, Path, PathBuf};

/// One protected path, as written and as resolved.
#[derive(Debug, Clone)]
struct Protected {
    written: PathBuf,
    real: PathBuf,
    /// Its contents are protected too (`<path>/*`).
    tree: bool,
}

/// The protected paths, ready to check calls against.
#[derive(Debug, Clone, Default)]
pub struct Guard {
    protected: Vec<Protected>,
    home: Option<PathBuf>,
}

/// Claude Code's tools that only read, look up or talk: their path
/// arguments are never checked.
const READS: &[&str] = &[
    "Read",
    "Glob",
    "Grep",
    "LS",
    "NotebookRead",
    "WebFetch",
    "WebSearch",
    "TodoWrite",
    "TodoRead",
    "Task",
    "Agent",
    "AskUserQuestion",
    "ExitPlanMode",
    "EnterPlanMode",
    "BashOutput",
    "KillShell",
    "KillBash",
    "ListMcpResourcesTool",
    "ReadMcpResourceTool",
    "ToolSearch",
    "Skill",
];

/// Tools whose `command` is shell text.
const SHELLS: &[&str] = &["Bash", "PowerShell"];

/// The arguments that name the file a tool works on.
const PATH_KEYS: &[&str] = &[
    "file_path",
    "notebook_path",
    "path",
    "filePath",
    "notebookPath",
];

/// Commands that remove or move what they name, so naming a folder that
/// holds a protected path is enough to change it.
const REMOVERS: &[&str] = &["rm", "rmdir", "mv", "unlink", "trash", "srm", "shred"];

/// The message a denied call gets.
pub fn reason(path: &Path) -> String {
    format!(
        "Telchar denied this: {} is one of the hosting files no agent may change (D92), whatever the Claude Code permission settings allow.",
        path.display()
    )
}

impl Guard {
    /// From [`telchar_core::host::protected_paths`]-style entries: each a
    /// path, and `<path>/*` for a folder's contents.
    pub fn new(entries: &[String], home: Option<PathBuf>) -> Guard {
        let mut protected: Vec<Protected> = Vec::new();
        for e in entries {
            let (path, tree) = match e.strip_suffix("/*") {
                Some(p) => (p, true),
                None => (e.as_str(), false),
            };
            if path.is_empty() {
                continue;
            }
            let written = normalize(Path::new(path));
            let real = real(&written);
            match protected.iter_mut().find(|p| p.written == written) {
                Some(p) => p.tree |= tree,
                None => protected.push(Protected {
                    written,
                    real,
                    tree,
                }),
            }
        }
        Guard { protected, home }
    }

    pub fn is_empty(&self) -> bool {
        self.protected.is_empty()
    }

    /// Why `path` (absolute) must not be changed: it is, or lies in, a
    /// protected path. Symlinks and `..` are resolved first.
    pub fn protects(&self, path: &Path) -> Option<String> {
        let p = normalize(path);
        self.hit(&p).map(|hit| reason(&hit.written))
    }

    /// Why commands must not be let write the folder `dir` (absolute): it
    /// is, lies in, or holds a protected path.
    pub fn protects_folder(&self, dir: &Path) -> Option<String> {
        let p = normalize(dir);
        self.hit(&p)
            .or_else(|| self.holds(&p))
            .map(|hit| reason(&hit.written))
    }

    /// The protected entry `path` (already absolute and normalized) is or
    /// lies in, if any.
    fn hit(&self, path: &Path) -> Option<&Protected> {
        let real = real(path);
        self.protected.iter().find(|p| {
            [&p.written, &p.real].iter().any(|base| {
                [path, real.as_path()]
                    .iter()
                    .any(|c| *c == base.as_path() || (p.tree && c.starts_with(base)))
            })
        })
    }

    /// Whether `path` (absolute, normalized) holds a protected path.
    fn holds(&self, path: &Path) -> Option<&Protected> {
        let real = real(path);
        self.protected.iter().find(|p| {
            [&p.written, &p.real].iter().any(|base| {
                [path, real.as_path()]
                    .iter()
                    .any(|c| base.starts_with(c) && base.as_path() != *c)
            })
        })
    }

    /// `raw` as Claude Code would use it from `cwd`.
    pub fn resolve(&self, raw: &str, cwd: &Path) -> Option<PathBuf> {
        let raw = raw.trim();
        let raw = raw.strip_prefix("file://").unwrap_or(raw);
        if raw.is_empty() || raw.contains("://") {
            return None;
        }
        let home = self.home.as_deref();
        let expanded = if raw == "~" {
            home?.to_path_buf()
        } else if let Some(rest) = raw.strip_prefix("~/") {
            home?.join(rest)
        } else if let Some(rest) = raw
            .strip_prefix("$HOME/")
            .or_else(|| raw.strip_prefix("${HOME}/"))
        {
            home?.join(rest)
        } else if raw == "$HOME" || raw == "${HOME}" {
            home?.to_path_buf()
        } else {
            PathBuf::from(raw)
        };
        let absolute = if expanded.is_absolute() {
            expanded
        } else {
            cwd.join(expanded)
        };
        Some(normalize(&absolute))
    }

    /// Why a call to `tool` with `input`, made from `cwd`, must not run;
    /// `None` when it may.
    pub fn check(&self, tool: &str, input: &Value, cwd: &Path) -> Option<String> {
        if self.is_empty() {
            return None;
        }
        if SHELLS.contains(&tool) {
            return input["command"]
                .as_str()
                .and_then(|c| self.check_command(c, cwd));
        }
        if READS.contains(&tool) {
            return None;
        }
        // Built-in file tools by their path; MCP and unknown tools by any
        // path-like string anywhere in their input.
        for key in PATH_KEYS {
            if let Some(p) = input[*key].as_str() {
                if let Some(hit) = self.resolve(p, cwd).and_then(|p| self.hit(&p).cloned()) {
                    return Some(reason(&hit.written));
                }
            }
        }
        let mut strings = Vec::new();
        collect_strings(input, &mut strings, 0);
        for s in strings {
            if !path_like(s) {
                continue;
            }
            if let Some(hit) = self.resolve(s, cwd).and_then(|p| self.hit(&p).cloned()) {
                return Some(reason(&hit.written));
            }
        }
        None
    }

    /// Why a shell command must not run: it names a protected path (or,
    /// for a command that removes or moves what it names, a folder holding
    /// one). Best effort: `cd` is followed, quotes and redirections are
    /// read through, and a command built at run time is not seen.
    pub fn check_command(&self, command: &str, cwd: &Path) -> Option<String> {
        if self.is_empty() {
            return None;
        }
        let mut dir = cwd.to_path_buf();
        let words = words(command);
        let removes = words.iter().any(|w| {
            let base = w.rsplit('/').next().unwrap_or(w);
            REMOVERS.contains(&base)
        });
        let mut after_cd = false;
        for w in &words {
            if w == "cd" || w == "pushd" {
                after_cd = true;
                continue;
            }
            if w.starts_with('-') && !after_cd {
                // `--file=/x` is split at `=` below.
                continue;
            }
            let candidate = self.resolve(w, &dir);
            if after_cd {
                after_cd = false;
                if let Some(c) = &candidate {
                    dir = c.clone();
                }
            }
            let Some(c) = candidate else { continue };
            if let Some(hit) = self.hit(&c) {
                return Some(reason(&hit.written));
            }
            let named = w.contains('/') || w.starts_with('~') || w.starts_with('$') || w == ".";
            if removes && named {
                if let Some(hit) = self.holds(&c) {
                    return Some(reason(&hit.written));
                }
            }
        }
        // A protected path written out in full anywhere (inside a longer
        // word, a heredoc, a script passed to an interpreter).
        for p in &self.protected {
            for form in [&p.written, &p.real] {
                let text = form.display().to_string();
                if text.len() > 1 && mentions(command, &text, p.tree) {
                    return Some(reason(&p.written));
                }
                if let Some(rel) = self.home.as_deref().and_then(|h| form.strip_prefix(h).ok()) {
                    let rel = rel.display().to_string();
                    for prefix in ["~/", "$HOME/", "${HOME}/"] {
                        if !rel.is_empty() && mentions(command, &format!("{prefix}{rel}"), p.tree) {
                            return Some(reason(&p.written));
                        }
                    }
                }
            }
        }
        None
    }
}

/// Whether `command` names `path` as a whole path: not as the start of a
/// longer name (`hosting.json.bak`), but going on into it when its
/// contents are protected.
fn mentions(command: &str, path: &str, tree: bool) -> bool {
    command
        .match_indices(path)
        .any(|(at, _)| match command[at + path.len()..].chars().next() {
            None => true,
            Some('/') => tree,
            Some(c) => !(c.is_alphanumeric() || matches!(c, '.' | '-' | '_')),
        })
}

/// The words of a command line, split at blanks, quotes, operators,
/// redirections and `=`, so `>~/x`, `"a b"/c` and `--out=/x` each give
/// their path.
fn words(command: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut cur = String::new();
    for c in command.chars() {
        match c {
            ' ' | '\t' | '\n' | '\r' | ';' | '|' | '&' | '<' | '>' | '(' | ')' | '{' | '}'
            | '`' | '=' | ',' => {
                if !cur.is_empty() {
                    out.push(std::mem::take(&mut cur));
                }
            }
            '\'' | '"' | '\\' => {}
            _ => cur.push(c),
        }
    }
    if !cur.is_empty() {
        out.push(cur);
    }
    out
}

/// A string that could be a path: no blanks, and absolute, home-relative,
/// explicitly relative, or with a folder in it.
fn path_like(s: &str) -> bool {
    let s = s.trim();
    if s.is_empty() || s.len() > 4096 || s.chars().any(char::is_whitespace) {
        return false;
    }
    if s.starts_with("file://") {
        return true;
    }
    if s.contains("://") {
        return false;
    }
    s.starts_with('/')
        || s.starts_with('~')
        || s.starts_with("$HOME")
        || s.starts_with("${HOME}")
        || s.starts_with("./")
        || s.starts_with("../")
        || s.contains('/')
}

/// Every string in `v`, to a bounded depth.
fn collect_strings<'a>(v: &'a Value, out: &mut Vec<&'a str>, depth: usize) {
    if depth > 32 || out.len() > 10_000 {
        return;
    }
    match v {
        Value::String(s) => out.push(s),
        Value::Array(a) => a.iter().for_each(|x| collect_strings(x, out, depth + 1)),
        Value::Object(o) => o.values().for_each(|x| collect_strings(x, out, depth + 1)),
        _ => {}
    }
}

/// `.` and `..` resolved without touching the disk.
pub fn normalize(p: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for c in p.components() {
        match c {
            Component::CurDir => {}
            Component::ParentDir => {
                if !out.pop() {
                    out.push(c);
                }
            }
            other => out.push(other),
        }
    }
    out
}

/// `path` with symlinks followed as far as it exists: the longest existing
/// ancestor resolved, the rest appended.
pub fn real(path: &Path) -> PathBuf {
    if let Ok(r) = path.canonicalize() {
        return r;
    }
    let mut rest = Vec::new();
    let mut at = path;
    while let Some(parent) = at.parent() {
        if let Some(name) = at.file_name() {
            rest.push(name.to_os_string());
        }
        if let Ok(r) = parent.canonicalize() {
            let mut out = r;
            for n in rest.iter().rev() {
                out.push(n);
            }
            return out;
        }
        at = parent;
    }
    path.to_path_buf()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    struct Fixture {
        _dir: tempfile::TempDir,
        root: PathBuf,
        home: PathBuf,
        guard: Guard,
        hosting: PathBuf,
        host_dir: PathBuf,
    }

    fn fixture() -> Fixture {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        let home = root.join("home");
        let data = home.join(".local/share/telchar");
        let host_dir = data.join("host");
        std::fs::create_dir_all(&host_dir).unwrap();
        let hosting = data.join("hosting.json");
        std::fs::write(&hosting, "{}").unwrap();
        std::fs::create_dir_all(root.join("work")).unwrap();
        let entries = vec![
            hosting.display().to_string(),
            host_dir.display().to_string(),
            format!("{}/*", host_dir.display()),
        ];
        let guard = Guard::new(&entries, Some(home.clone()));
        Fixture {
            _dir: dir,
            root,
            home,
            guard,
            hosting,
            host_dir,
        }
    }

    #[test]
    fn file_tools_are_denied_each_protected_path_and_allowed_others() {
        let f = fixture();
        let cwd = f.root.join("work");
        for tool in ["Edit", "Write", "MultiEdit", "NotebookEdit"] {
            for key in ["file_path", "notebook_path"] {
                let input = json!({key: f.hosting.display().to_string()});
                assert!(f.guard.check(tool, &input, &cwd).is_some(), "{tool} {key}");
                let inside = f.host_dir.join("sessions.json").display().to_string();
                assert!(f.guard.check(tool, &json!({key: inside}), &cwd).is_some());
                let folder = f.host_dir.display().to_string();
                assert!(f.guard.check(tool, &json!({key: folder}), &cwd).is_some());
                let other = cwd.join("src/main.rs").display().to_string();
                assert!(f.guard.check(tool, &json!({key: other}), &cwd).is_none());
            }
        }
    }

    #[test]
    fn home_relative_and_relative_forms_are_resolved() {
        let f = fixture();
        let input = json!({"file_path": "~/.local/share/telchar/hosting.json"});
        assert!(f.guard.check("Write", &input, &f.root).is_some());
        let input = json!({"file_path": "$HOME/.local/share/telchar/host/x"});
        assert!(f.guard.check("Write", &input, &f.root).is_some());
        // Relative to the call's folder, through `..`.
        let cwd = f.home.join(".local/share/telchar/host");
        let input = json!({"file_path": "../hosting.json"});
        assert!(f.guard.check("Edit", &input, &cwd).is_some());
        let input = json!({"file_path": "./a/../../hosting.json"});
        assert!(f.guard.check("Edit", &input, &cwd).is_some());
        // A sibling with a similar name is not protected.
        let input = json!({"file_path": "../hosting.json.bak"});
        assert!(f.guard.check("Edit", &input, &cwd).is_none());
        let input = json!({"file_path": "../hostess/x"});
        assert!(f.guard.check("Edit", &input, &cwd).is_none());
    }

    #[cfg(unix)]
    #[test]
    fn symlinks_to_protected_files_and_through_protected_folders_are_caught() {
        let f = fixture();
        let work = f.root.join("work");
        std::os::unix::fs::symlink(&f.hosting, work.join("innocent.json")).unwrap();
        std::os::unix::fs::symlink(&f.host_dir, work.join("dir")).unwrap();
        let input = json!({"file_path": work.join("innocent.json").display().to_string()});
        assert!(f.guard.check("Write", &input, &work).is_some());
        let input = json!({"file_path": "dir/new-file"});
        assert!(f.guard.check("Write", &input, &work).is_some());
        assert!(f
            .guard
            .check("Bash", &json!({"command": "echo x > innocent.json"}), &work)
            .is_some());
        // A link to an unrelated file is fine.
        std::fs::write(work.join("real.txt"), "").unwrap();
        std::os::unix::fs::symlink(work.join("real.txt"), work.join("link.txt")).unwrap();
        let input = json!({"file_path": work.join("link.txt").display().to_string()});
        assert!(f.guard.check("Write", &input, &work).is_none());
    }

    #[test]
    fn shell_commands_naming_a_protected_path_are_denied() {
        let f = fixture();
        let work = f.root.join("work");
        let h = f.hosting.display().to_string();
        let denied = [
            format!("echo '{{}}' > {h}"),
            format!("cat x >>{h}"),
            "rm ~/.local/share/telchar/hosting.json".to_string(),
            "cp evil \"$HOME/.local/share/telchar/hosting.json\"".to_string(),
            "cd ~/.local/share/telchar && echo x > hosting.json".to_string(),
            "cd ~/.local/share/telchar/host; touch new".to_string(),
            format!("python3 -c 'open(\"{h}\",\"w\")'"),
            format!("sed -i s/a/b/ --in-place={h}"),
            "rm -rf ~/.local/share/telchar".to_string(),
            "mv ~/.local/share telchar-old".to_string(),
        ];
        for c in &denied {
            assert!(
                f.guard
                    .check("Bash", &json!({"command": c}), &work)
                    .is_some(),
                "{c}"
            );
            assert!(f.guard.check_command(c, &work).is_some(), "{c}");
        }
        let allowed = [
            "cargo test",
            "ls ~",
            "cat ~/.local/share/telchar/other.json",
            "echo hosting.json",
            "git status && git diff",
            "cd ~/.local/share && ls",
            "",
        ];
        for c in allowed {
            assert!(
                f.guard
                    .check("Bash", &json!({"command": c}), &work)
                    .is_none(),
                "{c}"
            );
        }
    }

    #[test]
    fn mcp_arguments_with_path_like_strings_are_checked() {
        let f = fixture();
        let work = f.root.join("work");
        let input = json!({"target": {"files": ["a.txt", "~/.local/share/telchar/hosting.json"]}});
        assert!(f
            .guard
            .check("mcp__fs__write_file", &input, &work)
            .is_some());
        let input = json!({"uri": format!("file://{}", f.hosting.display())});
        assert!(f
            .guard
            .check("mcp__fs__write_file", &input, &work)
            .is_some());
        let input = json!({"text": "please do not touch hosting.json", "url": "https://example.test/host/x"});
        assert!(f
            .guard
            .check("mcp__fs__write_file", &input, &work)
            .is_none());
    }

    #[test]
    fn reading_tools_are_never_denied() {
        let f = fixture();
        let h = f.hosting.display().to_string();
        for tool in ["Read", "Grep", "Glob", "WebFetch", "Task"] {
            let input = json!({"file_path": h, "path": h, "prompt": h});
            assert!(f.guard.check(tool, &input, &f.root).is_none(), "{tool}");
        }
    }

    #[test]
    fn an_empty_guard_allows_everything() {
        let g = Guard::new(&[], None);
        assert!(g
            .check("Write", &json!({"file_path": "/x"}), Path::new("/"))
            .is_none());
        assert!(g.check_command("rm -rf /", Path::new("/")).is_none());
    }

    #[test]
    fn hostile_inputs_neither_panic_nor_hang() {
        let f = fixture();
        let deep = (0..200).fold(json!("~/.local/share/telchar/hosting.json"), |v, _| {
            json!([v])
        });
        let started = std::time::Instant::now();
        let _ = f.guard.check("mcp__x__y", &deep, &f.root);
        let wide = json!((0..20_000).map(|i| format!("/tmp/{i}")).collect::<Vec<_>>());
        let _ = f.guard.check("mcp__x__y", &wide, &f.root);
        let long = "a/".repeat(50_000);
        let _ = f.guard.check_command(&long, &f.root);
        for weird in [
            "~", "~user/x", "$HOME", "..", "/", "\u{0}", "file://", "C:\\x",
        ] {
            let _ = f
                .guard
                .check("Write", &json!({"file_path": weird}), &f.root);
            let _ = f.guard.check_command(weird, &f.root);
        }
        assert!(started.elapsed() < std::time::Duration::from_secs(20));
    }

    /// Bounded property: for any file name, the protected file under a
    /// folder of that name is denied in every written form, and a sibling
    /// file of that name is not.
    #[test]
    fn property_every_written_form_of_a_protected_file_is_denied() {
        let f = fixture();
        let names = [
            "a",
            "b.c",
            "with space",
            "日本",
            "x-y_z",
            "...dots",
            "UPPER",
        ];
        let protected = f.hosting.display().to_string();
        for (i, n) in names.iter().enumerate() {
            let cwd = f.root.join(format!("w{i}")).join(n);
            std::fs::create_dir_all(&cwd).unwrap();
            let up = cwd
                .strip_prefix(&f.root)
                .unwrap()
                .components()
                .map(|_| "..")
                .collect::<Vec<_>>()
                .join("/");
            let rel_to_root = f
                .hosting
                .strip_prefix(&f.root)
                .unwrap()
                .display()
                .to_string();
            let forms = [
                protected.clone(),
                format!("{up}/{rel_to_root}"),
                "~/.local/share/telchar/hosting.json".to_string(),
                "~/.local/share/telchar/./host/../hosting.json".to_string(),
            ];
            for form in forms {
                assert!(
                    f.guard
                        .check("Write", &json!({"file_path": form}), &cwd)
                        .is_some(),
                    "{form} from {}",
                    cwd.display()
                );
            }
            let sibling = cwd.join(n).display().to_string();
            assert!(f
                .guard
                .check("Write", &json!({"file_path": sibling}), &cwd)
                .is_none());
        }
    }
}
