//! The one thing Telchar still checks when Claude Code runs its own tools
//! ([D96](../../../../DECISIONLOG.md#d96)): no tool call may change the
//! files no agent may change, whatever the user's Claude settings allow,
//! `bypassPermissions` included. Those are the hosting files D92 protects
//! (`hosting.json`, the host's list and folder, its login service,
//! Telchar's own tmux) and the headless agents' folders and login services
//! (D101). Telchar's own permission gate asks the same [`Guard`] about its
//! own tools' writes.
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
//!
//! The entries ([`Guard::new`]) are paths, with three forms besides a
//! plain path:
//!
//! - `<path>/*`: the folder's contents are protected too;
//! - `<dir>/<name with *>`: every file in `dir` whose name matches (only
//!   `*`, in the last part): the headless agents' login services;
//! - `!<path>/*`: a carve-out. What is inside `path` is not protected by a
//!   protected folder around it (a headless agent's `workspace` and
//!   `worktrees`, where it works). `path` itself stays protected, and a
//!   path inside it that resolves to a protected one is still caught.

use serde_json::Value;
use std::path::{Component, Path, PathBuf};

/// What one protected entry covers.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Cover {
    /// The path itself.
    Path,
    /// The path and everything in it (`<path>/*`).
    Tree,
    /// The files in the folder whose names match this pattern.
    Names(String),
}

/// One protected path (a folder, for [`Cover::Names`]), as written and as
/// resolved.
#[derive(Debug, Clone)]
struct Protected {
    written: PathBuf,
    real: PathBuf,
    cover: Cover,
}

/// The protected paths, ready to check calls against.
#[derive(Debug, Clone, Default)]
pub struct Guard {
    protected: Vec<Protected>,
    /// Carve-outs (`!<path>/*`): folders whose contents a protected
    /// folder around them doesn't cover; each as written and as resolved.
    open: Vec<(PathBuf, PathBuf)>,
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

/// Why `path` may not be changed, for any route (Telchar's own tools say
/// this; Claude Code's get [`reason`]).
pub fn protected_reason(path: &Path) -> String {
    format!(
        "{} is protected: it's one of Telchar's hosting files no agent may change (D92), or part of a headless agent (its folder or login service, D101), even with approval.",
        path.display()
    )
}

/// The message a denied Claude Code call gets.
pub fn reason(path: &Path) -> String {
    format!(
        "Telchar denied this: {} Whatever the Claude Code permission settings allow.",
        protected_reason(path)
    )
}

impl Guard {
    /// From [`telchar_core::host::protected_paths`]-style entries (see the
    /// module docs for their forms).
    pub fn new(entries: &[String], home: Option<PathBuf>) -> Guard {
        let mut protected: Vec<Protected> = Vec::new();
        let mut open: Vec<(PathBuf, PathBuf)> = Vec::new();
        for e in entries {
            if let Some(rest) = e.strip_prefix('!') {
                let p = rest.strip_suffix("/*").unwrap_or(rest);
                if p.is_empty() || p.contains('*') {
                    continue;
                }
                let written = normalize(Path::new(p));
                let real = real(&written);
                if !open.iter().any(|(w, _)| *w == written) {
                    open.push((written, real));
                }
                continue;
            }
            let (path, cover) = match e.strip_suffix("/*") {
                Some(p) => (p.to_string(), Cover::Tree),
                None => match e.rsplit_once('/') {
                    Some((dir, name)) if name.contains('*') => {
                        (dir.to_string(), Cover::Names(name.to_string()))
                    }
                    _ => (e.clone(), Cover::Path),
                },
            };
            // A wildcard anywhere else isn't a form this guard reads.
            if path.is_empty() || path.contains('*') {
                continue;
            }
            let written = normalize(Path::new(&path));
            let real = real(&written);
            let same = protected.iter_mut().find(|p| {
                p.written == written
                    && match (&p.cover, &cover) {
                        (Cover::Names(a), Cover::Names(b)) => a == b,
                        (Cover::Names(_), _) | (_, Cover::Names(_)) => false,
                        _ => true,
                    }
            });
            match same {
                Some(p) => {
                    if cover == Cover::Tree {
                        p.cover = Cover::Tree;
                    }
                }
                None => protected.push(Protected {
                    written,
                    real,
                    cover,
                }),
            }
        }
        Guard {
            protected,
            open,
            home,
        }
    }

    pub fn is_empty(&self) -> bool {
        self.protected.is_empty()
    }

    /// Whether `c` (absolute, normalized) is inside a carve-out.
    fn opened(&self, c: &Path) -> bool {
        self.open
            .iter()
            .any(|(w, r)| [w, r].iter().any(|b| c.starts_with(b) && c != b.as_path()))
    }

    /// The protected entry `c` itself is or lies in, judged by this one
    /// spelling of it.
    fn covering(&self, c: &Path) -> Option<&Protected> {
        self.protected.iter().find(|p| {
            [&p.written, &p.real].iter().any(|base| match &p.cover {
                Cover::Path => c == base.as_path(),
                Cover::Tree => c == base.as_path() || (c.starts_with(base) && !self.opened(c)),
                Cover::Names(pattern) => {
                    c.parent() == Some(base.as_path())
                        && c.file_name()
                            .and_then(|n| n.to_str())
                            .is_some_and(|n| glob(pattern, n))
                }
            })
        })
    }

    /// The protected entry `path` (already absolute and normalized) is or
    /// lies in, if any: as written, or with symlinks resolved.
    fn hit(&self, path: &Path) -> Option<&Protected> {
        let real = real(path);
        self.covering(path).or_else(|| self.covering(&real))
    }

    /// Whether `path` (absolute, normalized) holds a protected path.
    fn holds(&self, path: &Path) -> Option<&Protected> {
        let real = real(path);
        self.protected.iter().find(|p| {
            [&p.written, &p.real].iter().any(|base| {
                [path, real.as_path()].iter().any(|c| match p.cover {
                    // Removing the folder removes the files it names.
                    Cover::Names(_) => base.starts_with(c),
                    _ => base.starts_with(c) && base.as_path() != *c,
                })
            })
        })
    }

    /// Why a change to `path` (absolute) is refused, if it is protected:
    /// for Telchar's own permission gate.
    pub fn protects(&self, path: &Path) -> Option<String> {
        if self.is_empty() || !path.is_absolute() {
            return None;
        }
        let p = normalize(path);
        self.hit(&p).map(|_| protected_reason(&p))
    }

    /// Why letting commands write anywhere in `folder` (absolute) is
    /// refused: it is protected, or holds something protected.
    pub fn protects_folder(&self, folder: &Path) -> Option<String> {
        if self.is_empty() || !folder.is_absolute() {
            return None;
        }
        let p = normalize(folder);
        self.hit(&p)
            .or_else(|| self.holds(&p))
            .map(|hit| protected_reason(&hit.written))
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
                if let Some(p) = self.resolve(p, cwd).filter(|p| self.hit(p).is_some()) {
                    return Some(reason(&p));
                }
            }
        }
        let mut strings = Vec::new();
        collect_strings(input, &mut strings, 0);
        for s in strings {
            if !path_like(s) {
                continue;
            }
            if let Some(p) = self.resolve(s, cwd).filter(|p| self.hit(p).is_some()) {
                return Some(reason(&p));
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
            if self.hit(&c).is_some() {
                return Some(reason(&c));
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
                let mut texts = vec![form.display().to_string()];
                if let Some(rel) = self.home.as_deref().and_then(|h| form.strip_prefix(h).ok()) {
                    let rel = rel.display().to_string();
                    if !rel.is_empty() {
                        for prefix in ["~/", "$HOME/", "${HOME}/"] {
                            texts.push(format!("{prefix}{rel}"));
                        }
                    }
                }
                for text in texts {
                    if text.len() > 1 {
                        if let Some(at) = self.mentions(command, &text, p, cwd) {
                            return Some(reason(&at));
                        }
                    }
                }
            }
        }
        None
    }

    /// Whether `command` names `text` (a spelling of `p`'s path) as a
    /// whole path: not as the start of a longer name (`hosting.json.bak`),
    /// and going on into it only where `p` protects what's inside (a
    /// carve-out's contents and names `p`'s pattern doesn't match aren't
    /// protected). The protected path named.
    fn mentions(&self, command: &str, text: &str, p: &Protected, cwd: &Path) -> Option<PathBuf> {
        command.match_indices(text).find_map(|(at, _)| {
            let after = &command[at + text.len()..];
            match after.chars().next() {
                None => (!matches!(p.cover, Cover::Names(_))).then(|| p.written.clone()),
                Some('/') if p.cover != Cover::Path => {
                    let end = after
                        .find(|c: char| c.is_whitespace() || DELIMITERS.contains(&c))
                        .unwrap_or(after.len());
                    let token = &command[at..at + text.len() + end];
                    let c = self.resolve(token, cwd)?;
                    self.hit(&c).is_some().then_some(c)
                }
                Some('/') => None,
                Some(c) if c.is_alphanumeric() || matches!(c, '.' | '-' | '_') => None,
                Some(_) => (!matches!(p.cover, Cover::Names(_))).then(|| p.written.clone()),
            }
        })
    }
}

/// What ends a path written in a command line.
const DELIMITERS: &[char] = &[
    '\'', '"', '`', ';', '|', '&', '<', '>', '(', ')', '{', '}', ',', '=', '\\',
];

/// Whether `name` matches `pattern`, where `*` is any run of characters.
fn glob(pattern: &str, name: &str) -> bool {
    let parts: Vec<&str> = pattern.split('*').collect();
    if parts.len() == 1 {
        return pattern == name;
    }
    let (first, last) = (parts[0], parts[parts.len() - 1]);
    if !name.starts_with(first) || name.len() < first.len() + last.len() || !name.ends_with(last) {
        return false;
    }
    let mut rest = &name[first.len()..name.len() - last.len()];
    for mid in &parts[1..parts.len() - 1] {
        match rest.find(mid) {
            Some(i) => rest = &rest[i + mid.len()..],
            None => return false,
        }
    }
    true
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
    /// The headless agents' entries (D101): the whole `agents/` tree, the
    /// carve-outs where each agent works, and the login services by name.
    struct Agents {
        _dir: tempfile::TempDir,
        root: PathBuf,
        agents: PathBuf,
        services: PathBuf,
        guard: Guard,
    }

    fn agents_fixture() -> Agents {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        let home = root.join("home");
        let agents = home.join(".local/share/telchar/agents");
        for sub in ["home/.gnupg", "secrets", "workspace", "worktrees/t1"] {
            std::fs::create_dir_all(agents.join("a").join(sub)).unwrap();
        }
        std::fs::write(agents.join("a/agent.json"), "{}").unwrap();
        let services = home.join("Library/LaunchAgents");
        std::fs::create_dir_all(&services).unwrap();
        let a = agents.display().to_string();
        let entries = vec![
            a.clone(),
            format!("{a}/*"),
            format!("!{a}/a/workspace/*"),
            format!("!{a}/a/worktrees/*"),
            format!(
                "{}/com.skepticdogsoftware.telchar.agent.*.plist",
                services.display()
            ),
        ];
        let guard = Guard::new(&entries, Some(home));
        Agents {
            _dir: dir,
            root,
            agents,
            services,
            guard,
        }
    }

    #[test]
    fn an_agents_saved_answers_home_and_secrets_are_denied_and_its_work_folders_are_not() {
        let f = agents_fixture();
        let a = f.agents.join("a");
        for denied in [
            a.join("agent.json"),
            a.join("home/.gitconfig"),
            a.join("home/.config/telchar/telchar.json"),
            a.join("home/.gnupg/private-keys-v1.d/x.key"),
            a.join("secrets/key"),
            a.join("agent.log"),
            f.agents.join("new-agent/agent.json"),
            // The work folders themselves (removing them) are protected.
            a.join("workspace"),
            a.join("worktrees"),
            a.clone(),
            f.agents.clone(),
        ] {
            let input = json!({"file_path": denied.display().to_string()});
            for tool in [
                "Write",
                "Edit",
                "MultiEdit",
                "NotebookEdit",
                "mcp__fs__write",
            ] {
                assert!(
                    f.guard.check(tool, &input, &f.root).is_some(),
                    "{tool} {}",
                    denied.display()
                );
            }
            assert!(f.guard.protects(&denied).is_some(), "{}", denied.display());
        }
        for allowed in [
            a.join("workspace/notes.md"),
            a.join("worktrees/t1/src/main.rs"),
            a.join("worktrees/t2"),
        ] {
            let input = json!({"file_path": allowed.display().to_string()});
            assert!(
                f.guard.check("Write", &input, &f.root).is_none(),
                "{}",
                allowed.display()
            );
            assert!(f.guard.protects(&allowed).is_none());
        }
    }

    #[test]
    fn the_agents_login_services_are_denied_by_name_and_other_launch_agents_are_not() {
        let f = agents_fixture();
        let s = &f.services;
        for name in [
            "com.skepticdogsoftware.telchar.agent.a.plist",
            "com.skepticdogsoftware.telchar.agent.someone-else.plist",
        ] {
            let p = s.join(name).display().to_string();
            assert!(f
                .guard
                .check("Write", &json!({"file_path": p}), &f.root)
                .is_some());
            assert!(f
                .guard
                .check_command(&format!("echo x > {p}"), &f.root)
                .is_some());
            assert!(f
                .guard
                .check_command(
                    "cp evil ~/Library/LaunchAgents/com.skepticdogsoftware.telchar.agent.a.plist",
                    &f.root
                )
                .is_some());
        }
        for name in [
            "com.example.other.plist",
            "com.skepticdogsoftware.telchar.host.plist.bak",
        ] {
            let p = s.join(name).display().to_string();
            assert!(
                f.guard
                    .check("Write", &json!({"file_path": p}), &f.root)
                    .is_none(),
                "{p}"
            );
        }
        // Removing the folder removes them.
        assert!(f
            .guard
            .check_command("rm -rf ~/Library/LaunchAgents", &f.root)
            .is_some());
        assert!(f
            .guard
            .check_command("ls ~/Library/LaunchAgents", &f.root)
            .is_none());
    }

    #[test]
    fn shell_commands_in_an_agents_worktree_run_and_reaching_out_of_it_is_denied() {
        let f = agents_fixture();
        let wt = f.agents.join("a/worktrees/t1");
        let abs = wt.display().to_string();
        for ok in [
            "cargo test".to_string(),
            "echo x > src/lib.rs".to_string(),
            format!("cd {abs} && git status"),
            format!("echo x > {abs}/notes.md"),
            "rm -rf build".to_string(),
            format!("rm -rf {}", f.agents.join("a/worktrees/t2").display()),
        ] {
            assert!(f.guard.check_command(&ok, &wt).is_none(), "{ok}");
        }
        for denied in [
            "echo x > ../../agent.json".to_string(),
            "echo x >> ../../home/.gitconfig".to_string(),
            "cd ../.. && echo x > home/.config/telchar/telchar.json".to_string(),
            "rm -rf ../../..".to_string(),
            "rm -rf ../../worktrees".to_string(),
            "cp key ~/.local/share/telchar/agents/a/secrets/key".to_string(),
            format!("python3 -c 'open(\"{}/../../agent.json\",\"w\")'", abs),
            format!("echo x > {}/a/home/.gnupg/gpg.conf", f.agents.display()),
            "mkdir ~/.local/share/telchar/agents/evil".to_string(),
        ] {
            assert!(f.guard.check_command(&denied, &wt).is_some(), "{denied}");
        }
    }

    #[cfg(unix)]
    #[test]
    fn a_symlink_in_a_work_folder_to_the_agents_home_is_caught() {
        let f = agents_fixture();
        let ws = f.agents.join("a/workspace");
        std::os::unix::fs::symlink(f.agents.join("a/home"), ws.join("h")).unwrap();
        std::os::unix::fs::symlink(f.agents.join("a/agent.json"), ws.join("answers")).unwrap();
        for p in ["h/.gitconfig", "answers"] {
            let input = json!({"file_path": p});
            assert!(f.guard.check("Write", &input, &ws).is_some(), "{p}");
            assert!(f.guard.protects(&ws.join(p)).is_some(), "{p}");
        }
        assert!(f
            .guard
            .check_command("echo x > h/.gitconfig", &ws)
            .is_some());
    }

    #[test]
    fn a_write_grant_for_a_folder_holding_a_protected_path_is_refused() {
        let f = agents_fixture();
        let data = f.agents.parent().unwrap();
        assert!(f.guard.protects_folder(data).is_some());
        assert!(f.guard.protects_folder(&f.agents.join("a/home")).is_some());
        assert!(f.guard.protects_folder(&f.services).is_some());
        assert!(f
            .guard
            .protects_folder(&f.agents.join("a/worktrees/t1"))
            .is_none());
        assert!(f.guard.protects_folder(&f.root.join("elsewhere")).is_none());
        // Relative paths aren't judged here.
        assert!(f.guard.protects(Path::new("agent.json")).is_none());
    }

    /// Bounded property: for generated agent names and file names, every
    /// file an agent's folder holds outside its work folders is denied,
    /// and every file inside them is allowed, whatever the spelling.
    #[test]
    fn property_agent_files_are_denied_and_work_files_allowed_in_every_spelling() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        let home = root.join("home");
        let agents = home.join(".local/share/telchar/agents");
        let names = ["a", "b-2", "x9", "long-agent-name"];
        let files = ["f", "a.b", "-dash", ".hidden", "deep/er/file"];
        let mut entries = vec![
            agents.display().to_string(),
            format!("{}/*", agents.display()),
        ];
        for n in names {
            for w in ["workspace", "worktrees"] {
                std::fs::create_dir_all(agents.join(n).join(w)).unwrap();
                entries.push(format!("!{}/{n}/{w}/*", agents.display()));
            }
        }
        let g = Guard::new(&entries, Some(home.clone()));
        let cwd = root.clone();
        for n in names {
            for f in files {
                for sub in ["home", "secrets", "home/.gnupg", "home/.config/telchar"] {
                    let p = agents.join(n).join(sub).join(f);
                    let rel = p.strip_prefix(&home).unwrap().display().to_string();
                    for form in [
                        p.display().to_string(),
                        format!("~/{rel}"),
                        format!("$HOME/{rel}"),
                        format!("{}/{n}/workspace/../{sub}/{f}", agents.display()),
                    ] {
                        assert!(
                            g.check("Write", &json!({"file_path": form}), &cwd)
                                .is_some(),
                            "{form}"
                        );
                        assert!(
                            g.check_command(&format!("echo x > {form}"), &cwd).is_some(),
                            "{form}"
                        );
                    }
                }
                for w in ["workspace", "worktrees"] {
                    let p = agents.join(n).join(w).join(f);
                    let rel = p.strip_prefix(&home).unwrap().display().to_string();
                    for form in [p.display().to_string(), format!("~/{rel}")] {
                        assert!(
                            g.check("Write", &json!({"file_path": form}), &cwd)
                                .is_none(),
                            "{form}"
                        );
                        assert!(
                            g.check_command(&format!("echo x > {form}"), &cwd).is_none(),
                            "{form}"
                        );
                    }
                }
            }
        }
    }

    #[test]
    fn file_name_patterns_match_only_whole_names() {
        assert!(glob("a.*.plist", "a.x.plist"));
        assert!(glob("a.*.plist", "a.x.y.plist"));
        assert!(!glob("a.*.plist", "a.plist"));
        assert!(!glob("a.*.plist", "a.x.plist.bak"));
        assert!(!glob("a.*.plist", "b.x.plist"));
        assert!(glob("telchar-agent-*.service", "telchar-agent-a.service"));
        assert!(!glob("telchar-agent-*.service", "telchar-host.service"));
        assert!(glob("x", "x") && !glob("x", "y"));
    }
}
