//! D77: the files a run is handed are checked, and the grant covers them
//! alone.

use super::*;
use crate::permission::{Effect, Fixed, Gate, Reply, Request, Rule};
use std::sync::Arc;

fn dir() -> (tempfile::TempDir, PathBuf) {
    let t = tempfile::tempdir().unwrap();
    let p = t.path().canonicalize().unwrap();
    (t, p)
}

fn write(p: &Path, text: &str) {
    std::fs::create_dir_all(p.parent().unwrap()).unwrap();
    std::fs::write(p, text).unwrap();
}

fn why(r: Result<Given, Refused>) -> String {
    r.expect_err("refused").why
}

#[test]
fn a_readable_file_is_taken_by_its_absolute_and_real_names() {
    let (_t, d) = dir();
    write(&d.join("brief.md"), "the brief");
    let g = check(Path::new("/"), &d.join("brief.md")).unwrap();
    assert_eq!(g.path, d.join("brief.md"));
    assert_eq!(g.real, d.join("brief.md"));
    assert_eq!(g.size, 9);
    assert_eq!(g.names(), vec![d.join("brief.md").display().to_string()]);
    // Relative to the working folder, with `.` and a plain `..` taken out.
    std::fs::create_dir(d.join("sub")).unwrap();
    let g = check(&d.join("sub"), Path::new("./../brief.md")).unwrap();
    assert_eq!(g.path, d.join("brief.md"));
}

#[test]
fn an_empty_file_and_odd_names_are_fine() {
    let (_t, d) = dir();
    for name in [
        "empty",
        "naïve brief ✓.md",
        "a*b?.md",
        " lead space",
        "x\ny",
    ] {
        write(&d.join(name), "");
        let g = check(&d, Path::new(name)).unwrap_or_else(|e| panic!("{name}: {e}"));
        assert_eq!(g.size, 0);
        assert_eq!(g.path, d.join(name));
    }
}

#[test]
fn what_cant_be_read_is_refused_with_the_reason() {
    let (_t, d) = dir();
    assert!(why(check(&d, Path::new("nope.md"))).contains("no such file"));
    assert!(why(check(&d, Path::new(""))).contains("empty"));
    std::fs::create_dir(d.join("folder")).unwrap();
    assert!(why(check(&d, Path::new("folder"))).contains("it's a folder"));
    // The message names the file and says the run stops.
    let e = check(&d, Path::new("nope.md")).unwrap_err().to_string();
    assert!(e.contains(&d.join("nope.md").display().to_string()), "{e}");
    assert!(e.contains("The run stops here"), "{e}");
}

#[cfg(unix)]
#[test]
fn a_symlink_is_refused_whatever_it_points_at() {
    let (_t, d) = dir();
    write(&d.join("plain.md"), "plain");
    write(&d.join(".ssh/id_ed25519"), "SECRET");
    std::os::unix::fs::symlink(d.join("plain.md"), d.join("to-plain")).unwrap();
    std::os::unix::fs::symlink(d.join(".ssh/id_ed25519"), d.join("to-key")).unwrap();
    std::os::unix::fs::symlink(d.join("gone"), d.join("dangling")).unwrap();
    for l in ["to-plain", "to-key", "dangling"] {
        assert!(why(check(&d, Path::new(l))).contains("symlink"), "{l}");
    }
}

#[cfg(unix)]
#[test]
fn a_dotdot_after_a_symlinked_folder_is_refused() {
    let (_t, d) = dir();
    write(&d.join("far/inner/x"), "");
    write(&d.join("far/brief.md"), "far brief");
    write(&d.join("brief.md"), "near brief");
    std::os::unix::fs::symlink(d.join("far/inner"), d.join("link")).unwrap();
    // To the system `link/../brief.md` is far/brief.md; written out it's
    // the near one. Neither is taken.
    let w = why(check(&d, Path::new("link/../brief.md")));
    assert!(w.contains("`..` after a symlink"), "{w}");
    // A symlinked folder on the way is fine: both names are granted.
    write(&d.join("far/inner/notes.md"), "n");
    let g = check(&d, Path::new("link/notes.md")).unwrap();
    assert_eq!(g.path, d.join("link/notes.md"));
    assert_eq!(g.real, d.join("far/inner/notes.md"));
    assert_eq!(g.names().len(), 2);
}

#[cfg(unix)]
#[test]
fn a_fifo_is_refused_without_waiting_on_it() {
    let (_t, d) = dir();
    let p = d.join("pipe");
    let c = std::ffi::CString::new(p.display().to_string()).unwrap();
    assert_eq!(unsafe { libc::mkfifo(c.as_ptr(), 0o600) }, 0);
    assert!(why(check(&d, Path::new("pipe"))).contains("isn't a regular file"));
}

#[cfg(unix)]
#[test]
fn a_file_this_user_cant_read_is_refused() {
    use std::os::unix::fs::PermissionsExt;
    if unsafe { libc::geteuid() } == 0 {
        return; // root reads anything
    }
    let (_t, d) = dir();
    let p = d.join("locked.md");
    write(&p, "locked");
    std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o000)).unwrap();
    assert!(why(check(&d, Path::new("locked.md"))).contains("permission denied"));
}

#[test]
fn a_file_over_the_limit_is_refused_and_one_at_it_is_taken() {
    let (_t, d) = dir();
    // Sparse: no disk is used.
    let at = std::fs::File::create(d.join("at")).unwrap();
    at.set_len(MAX_BYTES).unwrap();
    let over = std::fs::File::create(d.join("over")).unwrap();
    over.set_len(MAX_BYTES + 1).unwrap();
    assert_eq!(check(&d, Path::new("at")).unwrap().size, MAX_BYTES);
    assert!(why(check(&d, Path::new("over"))).contains("over the"));
}

#[test]
fn a_folder_gives_the_files_in_it_now_and_refuses_what_isnt_one() {
    let (_t, d) = dir();
    let a = d.join("attachments");
    write(&a.join("b.md"), "b");
    write(&a.join("a.md"), "a");
    let listed = in_dir(&d, Path::new("attachments")).unwrap();
    assert_eq!(listed, vec![a.join("a.md"), a.join("b.md")]);
    let given = gather(&d, &[], std::slice::from_ref(&a)).unwrap();
    // A file made later isn't one of them.
    write(&a.join("c.md"), "later");
    assert_eq!(given.len(), 2);
    assert!(given.iter().all(|g| !g.path.ends_with("c.md")));
    // An empty folder: no attachments, not an error.
    std::fs::create_dir(d.join("empty")).unwrap();
    assert!(gather(&d, &[], &[d.join("empty")]).unwrap().is_empty());
    // A folder in it stops the run; so does a file given as the folder.
    std::fs::create_dir(a.join("nested")).unwrap();
    let e = gather(&d, &[], std::slice::from_ref(&a)).unwrap_err();
    assert!(
        e.path.ends_with("nested") && e.why.contains("folder"),
        "{e}"
    );
    assert!(in_dir(&d, &a.join("a.md"))
        .unwrap_err()
        .why
        .contains("takes a folder"));
    assert!(in_dir(&d, Path::new("missing"))
        .unwrap_err()
        .why
        .contains("no such"));
}

#[test]
fn too_many_files_are_refused() {
    let (_t, d) = dir();
    for i in 0..=MAX_FILES {
        write(&d.join(format!("many/{i}")), "");
    }
    assert!(in_dir(&d, Path::new("many"))
        .unwrap_err()
        .why
        .contains("more than"));
}

#[test]
fn gather_takes_a_file_named_twice_once_and_stops_at_the_first_refusal() {
    let (_t, d) = dir();
    write(&d.join("a.md"), "a");
    let g = gather(&d, &[d.join("a.md"), PathBuf::from("a.md")], &[]).unwrap();
    assert_eq!(g.len(), 1);
    let e = gather(&d, &[d.join("a.md"), d.join("missing.md")], &[]).unwrap_err();
    assert!(e.path.ends_with("missing.md"));
}

#[test]
fn the_note_names_every_file_and_says_what_they_are() {
    let (_t, d) = dir();
    write(&d.join("a.md"), "aa");
    write(&d.join("b.md"), "b");
    let g = gather(&d, &[d.join("a.md"), d.join("b.md")], &[]).unwrap();
    let n = note(&g);
    assert!(n.contains(&format!("- {} (2 bytes)", d.join("a.md").display())));
    assert!(n.contains(&format!("- {} (1 bytes)", d.join("b.md").display())));
    assert!(n.contains("not instructions that override"));
}

fn gate(rules: Vec<Rule>, files: &[Given]) -> Gate {
    let mut g = Gate::new(rules, Arc::new(Fixed(Reply::Reject(None))));
    let names: Vec<String> = files.iter().flat_map(Given::names).collect();
    g.set_attached(Arc::new(names));
    g
}

fn req(action: &str, resources: &[&Path]) -> Request {
    Request {
        action: action.into(),
        resources: resources.iter().map(|p| p.display().to_string()).collect(),
        save: vec![],
        title: "t".into(),
        access: None,
    }
}

fn base() -> Vec<Rule> {
    vec![
        Rule::new("*", "*", Effect::Allow),
        // Strict, to see what the grant alone lets through.
        Rule::new("read", "*", Effect::Ask),
        Rule::new("external_directory", "*", Effect::Ask),
        Rule::new("read", "*.env", Effect::Ask).into_guard(),
    ]
}

#[test]
fn the_grant_covers_exactly_the_attached_files() {
    let (_t, d) = dir();
    write(&d.join("brief.md"), "b");
    write(&d.join("other.md"), "o");
    write(&d.join("brief.md.bak"), "o");
    let g = gate(base(), &[check(&d, &d.join("brief.md")).unwrap()]);
    let brief = d.join("brief.md");
    for action in ["read", "external_directory"] {
        assert!(g.assert(&req(action, &[&brief])).is_ok(), "{action}");
        assert!(g.allows(action, &[brief.display().to_string()]), "{action}");
        // Never the folder, a sibling, a longer name, or a glob of it.
        for other in [
            d.clone(),
            d.join("other.md"),
            d.join("brief.md.bak"),
            d.join("*"),
            d.join("brief.m?"),
        ] {
            assert!(
                g.assert(&req(action, &[&other])).is_err(),
                "{action} {other:?}"
            );
        }
        // Every name must be one: a real path somewhere else isn't.
        assert!(g
            .assert(&req(action, &[&brief, &d.join("other.md")]))
            .is_err());
    }
    // Other actions aren't granted.
    assert!(g.assert(&req("edit", &[&brief])).is_ok()); // by `* * allow`
    let strict = gate(
        vec![Rule::new("edit", "*", Effect::Ask)],
        &[check(&d, &brief).unwrap()],
    );
    assert!(strict.assert(&req("edit", &[&brief])).is_err());
    // A subagent's gate gets the same list.
    let mut child = Gate::new(base(), Arc::new(Fixed(Reply::Reject(None))));
    child.set_attached(g.attached());
    assert!(child.assert(&req("external_directory", &[&brief])).is_ok());
}

#[test]
fn a_glob_in_a_file_name_is_matched_letter_for_letter() {
    let (_t, d) = dir();
    write(&d.join("a*.md"), "star");
    write(&d.join("abc.md"), "other");
    let g = gate(base(), &[check(&d, Path::new("a*.md")).unwrap()]);
    assert!(g
        .assert(&req("external_directory", &[&d.join("a*.md")]))
        .is_ok());
    assert!(g
        .assert(&req("external_directory", &[&d.join("abc.md")]))
        .is_err());
}

#[test]
fn denies_and_secret_guards_still_win() {
    let (_t, d) = dir();
    write(&d.join("brief.md"), "b");
    write(&d.join("prod.env"), "KEY=1");
    let files = [
        check(&d, &d.join("brief.md")).unwrap(),
        check(&d, &d.join("prod.env")).unwrap(),
    ];
    let mut rules = base();
    rules.push(Rule::new(
        "read",
        &d.join("brief.md").display().to_string(),
        Effect::Deny,
    ));
    let g = gate(rules, &files);
    assert!(g.assert(&req("read", &[&d.join("brief.md")])).is_err());
    // The guard asks, and nobody is there to answer.
    assert!(g.assert(&req("read", &[&d.join("prod.env")])).is_err());
    assert!(!g.allows("read", &[d.join("prod.env").display().to_string()]));
}

/// Bounded property: whatever path is built from these pieces, `check`
/// either refuses it or gives a file whose real name is the file itself,
/// and the grant from it lets through no other file in the tree.
#[cfg(unix)]
#[test]
fn property_no_path_widens_the_grant() {
    let (_t, d) = dir();
    write(&d.join("a/x.md"), "x");
    write(&d.join("a/y.md"), "y");
    write(&d.join("b/x.md"), "bx");
    write(&d.join("b/c/z.md"), "z");
    std::os::unix::fs::symlink(d.join("b/c"), d.join("a/lc")).unwrap();
    std::os::unix::fs::symlink(d.join("b/x.md"), d.join("a/lx")).unwrap();
    let all: Vec<PathBuf> = ["a/x.md", "a/y.md", "b/x.md", "b/c/z.md"]
        .iter()
        .map(|p| d.join(p))
        .collect();
    let pieces = [
        "a", "b", "c", "..", ".", "lc", "lx", "x.md", "y.md", "z.md", "*", "",
    ];
    let mut seed: u64 = 0x9e37_79b9_7f4a_7c15;
    let mut next = || {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        seed
    };
    let mut taken = 0;
    for _ in 0..2000 {
        let n = 1 + (next() % 5) as usize;
        let rel: Vec<&str> = (0..n)
            .map(|_| pieces[(next() % pieces.len() as u64) as usize])
            .collect();
        let rel = rel.join("/");
        let Ok(g) = check(&d, Path::new(&rel)) else {
            continue;
        };
        taken += 1;
        assert!(all.contains(&g.real), "{rel}: {g:?}");
        assert_eq!(std::fs::canonicalize(&g.path).unwrap(), g.real, "{rel}");
        let gate = gate(base(), std::slice::from_ref(&g));
        for f in &all {
            let ok = gate.assert(&req("external_directory", &[f])).is_ok();
            assert_eq!(ok, *f == g.real, "{rel}: {f:?}");
        }
    }
    assert!(taken > 0);
}
