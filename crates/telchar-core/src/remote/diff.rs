//! The change an `edit`, `write` or `patch` call is about to make, as the
//! unified diff a `permission` event carries (C6), so a phone sees what
//! it's approving, as the terminal's preview shows it.
//!
//! It reads files as the terminal's preview does: only regular files of
//! text inside the session's directory (never through a symlink out of
//! it, never a FIFO), and never one a secret-file guard covers, whose
//! current text would otherwise reach the phones before anyone said yes.

use crate::tool::apply_patch;
use crate::tool::{normalize, peek_text, real_path, Peek};
use serde_json::Value;
use std::path::Path;

/// The most a diff may be (C6); a longer one is cut at a line.
pub const MAX: usize = 256 * 1024;

/// Whether a built-in secret guard asks before `path` is read.
pub(crate) fn guarded(path: &Path) -> bool {
    let p = path.display().to_string();
    crate::permission::secret_guards()
        .iter()
        .filter(|r| r.action == "read" && r.effect != crate::permission::Effect::Allow)
        .any(|r| crate::wildcard::matches(&p, &r.resource, false))
}

/// The text of `path` for a diff: inside `cwd`, not guarded, text.
fn current(path: &Path, cwd: &Path) -> Peek {
    if !real_path(&normalize(path)).starts_with(real_path(cwd)) || guarded(path) {
        return Peek::Skipped;
    }
    let real = real_path(&normalize(path));
    if guarded(&real) {
        return Peek::Skipped;
    }
    peek_text(path, apply_patch::PREVIEW_MAX)
}

/// `old` → `new` of `path` as unified diff hunks, lines numbered from
/// `first`.
pub fn unified(path: &str, old: &str, new: &str, first: usize) -> String {
    let diff = similar::TextDiff::from_lines(old, new);
    let mut out = format!("--- a/{path}\n+++ b/{path}\n");
    for group in diff.grouped_ops(3) {
        let (Some(a), Some(b)) = (group.first(), group.last()) else {
            continue;
        };
        let (o, n) = (
            a.old_range().start..b.old_range().end,
            a.new_range().start..b.new_range().end,
        );
        let at = |r: &std::ops::Range<usize>| {
            if r.is_empty() {
                r.start + first - 1
            } else {
                r.start + first
            }
        };
        out.push_str(&format!(
            "@@ -{},{} +{},{} @@\n",
            at(&o),
            o.len(),
            at(&n),
            n.len()
        ));
        for op in &group {
            for c in diff.iter_changes(op) {
                out.push(match c.tag() {
                    similar::ChangeTag::Equal => ' ',
                    similar::ChangeTag::Delete => '-',
                    similar::ChangeTag::Insert => '+',
                });
                out.push_str(c.value());
                if !c.value().ends_with('\n') {
                    out.push_str("\n\\ No newline at end of file\n");
                }
            }
        }
    }
    out
}

/// `d` cut to at most `max` bytes at a line end; whether it was cut.
pub fn cap(mut d: String, max: usize) -> (String, bool) {
    if d.len() <= max {
        return (d, false);
    }
    let mut end = max;
    while !d.is_char_boundary(end) {
        end -= 1;
    }
    let end = d[..end].rfind('\n').map_or(0, |i| i + 1);
    d.truncate(end);
    (d, true)
}

/// The diff for a call of tool `name` with `input` in `cwd`, if it can
/// be told.
pub fn for_call(name: &str, input: &Value, cwd: &Path) -> Option<String> {
    let name = name.rsplit(" › ").next().unwrap_or(name);
    let s = |k: &str| input.get(k).and_then(Value::as_str);
    if matches!(name, "patch" | "apply_patch") {
        let mut out = String::new();
        for p in apply_patch::preview_with(cwd, s("patchText")?, |p| current(p, cwd)) {
            let shown = p.path.strip_prefix(cwd).unwrap_or(&p.path);
            out.push_str(&unified(
                &shown.display().to_string(),
                p.old.as_deref().unwrap_or_default(),
                p.new.as_deref().unwrap_or_default(),
                1,
            ));
        }
        return (!out.is_empty()).then_some(out);
    }
    let rel = s("path")?;
    let path = cwd.join(rel);
    let shown = path
        .strip_prefix(cwd)
        .unwrap_or(&path)
        .display()
        .to_string();
    match name {
        "edit" => {
            let (old, new) = (s("oldString")?, s("newString")?);
            // Numbered from where the text sits in the file, when found.
            let first = match current(&path, cwd) {
                Peek::Text(src) => src.find(old).map(|i| src[..i].matches('\n').count() + 1),
                _ => None,
            }
            .unwrap_or(1);
            let line = |t: &str| {
                let mut t = t.to_string();
                if !t.ends_with('\n') {
                    t.push('\n');
                }
                t
            };
            Some(unified(&shown, &line(old), &line(new), first))
        }
        "write" => {
            let before = match current(&path, cwd) {
                Peek::Text(t) => t,
                Peek::Missing => String::new(),
                Peek::Skipped => return None,
            };
            Some(unified(&shown, &before, s("content")?, 1))
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn an_edit_is_numbered_where_it_sits() {
        let dir = tempfile::tempdir().unwrap();
        let cwd = dir.path().canonicalize().unwrap();
        std::fs::write(cwd.join("a.rs"), "one\ntwo\nthree\n").unwrap();
        let d = for_call(
            "edit",
            &json!({"path": "a.rs", "oldString": "three", "newString": "3"}),
            &cwd,
        )
        .unwrap();
        assert_eq!(d, "--- a/a.rs\n+++ b/a.rs\n@@ -3,1 +3,1 @@\n-three\n+3\n");
        // A subagent's call is named after it.
        assert!(for_call(
            "general › edit",
            &json!({"path": "a.rs", "oldString": "one", "newString": "1"}),
            &cwd
        )
        .unwrap()
        .contains("-one\n+1\n"));
    }

    #[test]
    fn a_write_diffs_against_the_file_and_a_new_one_against_nothing() {
        let dir = tempfile::tempdir().unwrap();
        let cwd = dir.path().canonicalize().unwrap();
        std::fs::write(cwd.join("f"), "old\n").unwrap();
        let d = for_call("write", &json!({"path": "f", "content": "new\n"}), &cwd).unwrap();
        assert!(d.contains("-old\n+new\n"), "{d}");
        let d = for_call("write", &json!({"path": "g", "content": "x"}), &cwd).unwrap();
        assert!(
            d.contains("@@ -0,0 +1,1 @@\n+x\n\\ No newline at end of file\n"),
            "{d}"
        );
        assert!(for_call("read", &json!({"path": "f"}), &cwd).is_none());
        assert!(for_call("write", &json!({"content": "x"}), &cwd).is_none());
    }

    #[test]
    fn a_patch_diffs_each_file() {
        let dir = tempfile::tempdir().unwrap();
        let cwd = dir.path().canonicalize().unwrap();
        std::fs::write(cwd.join("a.txt"), "a\nb\n").unwrap();
        let patch = "*** Begin Patch\n*** Update File: a.txt\n@@\n-b\n+c\n*** Add File: new.txt\n+hello\n*** End Patch";
        let d = for_call("patch", &json!({ "patchText": patch }), &cwd).unwrap();
        assert!(d.contains("--- a/a.txt\n+++ b/a.txt\n"), "{d}");
        assert!(d.contains("-b\n+c\n"), "{d}");
        assert!(d.contains("--- a/new.txt"), "{d}");
        assert!(d.contains("+hello\n"), "{d}");
    }

    // Security: nothing outside the directory, through a symlink, from a
    // FIFO, or under a secret guard is read into a diff.
    #[test]
    fn it_reads_nothing_it_should_not() {
        let dir = tempfile::tempdir().unwrap();
        let cwd = dir.path().canonicalize().unwrap();
        let outside = tempfile::tempdir().unwrap();
        let secret = outside.path().join("secret");
        std::fs::write(&secret, "a\nb\nSECRET\n").unwrap();
        std::os::unix::fs::symlink(&secret, cwd.join("link")).unwrap();
        assert!(for_call("write", &json!({"path": "link", "content": "x\n"}), &cwd).is_none());
        let d = for_call(
            "edit",
            &json!({"path": "link", "oldString": "SECRET", "newString": "y"}),
            &cwd,
        )
        .unwrap();
        assert!(
            d.contains("@@ -1,1 +1,1 @@"),
            "not numbered from the file: {d}"
        );
        let patch = "*** Begin Patch\n*** Update File: link\n@@\n-SECRET\n+y\n*** End Patch";
        assert!(for_call("patch", &json!({ "patchText": patch }), &cwd).is_none());
        let fifo = cwd.join("pipe");
        assert!(std::process::Command::new("mkfifo")
            .arg(&fifo)
            .status()
            .unwrap()
            .success());
        assert!(for_call("write", &json!({"path": "pipe", "content": "x"}), &cwd).is_none());
        // A `.env` is guarded: its text isn't put in a diff.
        std::fs::write(cwd.join(".env"), "KEY=hunter2\n").unwrap();
        assert!(for_call(
            "write",
            &json!({"path": ".env", "content": "KEY=x\n"}),
            &cwd
        )
        .is_none());
        let d = for_call(
            "edit",
            &json!({"path": ".env", "oldString": "KEY=x", "newString": "KEY=y"}),
            &cwd,
        )
        .unwrap();
        assert!(!d.contains("hunter2"), "{d}");
    }

    #[test]
    fn a_long_diff_is_cut_at_a_line() {
        let (d, cut) = cap("ab\ncd\nef\n".into(), 7);
        assert_eq!((d.as_str(), cut), ("ab\ncd\n", true));
        let (d, cut) = cap("ab\n".into(), 7);
        assert_eq!((d.as_str(), cut), ("ab\n", false));
        // Never in the middle of a character.
        let (d, cut) = cap("é\né\né\n".into(), 4);
        assert_eq!((d.as_str(), cut), ("é\n", true));
        let (d, _) = cap("x".repeat(10), 5);
        assert_eq!(d, "");
    }

    // Bounded property: a cut diff is a prefix of whole lines, within the
    // cap, for any text and cap.
    #[test]
    fn cutting_keeps_whole_lines_within_the_cap() {
        use rand::{Rng, SeedableRng};
        let mut rng = rand::rngs::StdRng::seed_from_u64(7);
        for _ in 0..500 {
            let n = rng.gen_range(0..200);
            let text: String = (0..n)
                .map(|_| match rng.gen_range(0..4) {
                    0 => '\n',
                    1 => 'é',
                    _ => 'a',
                })
                .collect();
            let max = rng.gen_range(0..250);
            let (d, cut) = cap(text.clone(), max);
            assert!(d.len() <= max.max(if cut { 0 } else { text.len() }));
            assert!(text.starts_with(&d));
            assert_eq!(cut, text.len() > max);
            if cut {
                assert!(d.is_empty() || d.ends_with('\n'));
            }
        }
    }
}
