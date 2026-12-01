//! `GNUPGHOME` on a command line: the GPG home folders the scan finds,
//! which the sandbox gives GPG its access in (`crate::sandbox` and the
//! GPG tests in `sandbox/gpg_tests.rs`). A field run set
//! `GNUPGHOME=/x/gnupg git -c gpg.program=… commit -S` inline, and the
//! sandbox, which only read `GNUPGHOME` from the environment, never saw
//! it.

use super::{analyze, Analysis};
use std::path::Path;

fn full(src: &str) -> Analysis {
    analyze(src, Path::new("/workspace")).unwrap_or_else(|e| panic!("{src:?}: {e}"))
}

/// The homes found, `None` for one only the run knows.
fn homes(src: &str) -> Vec<Option<String>> {
    let mut v: Vec<Option<String>> = full(src).gnupg_homes.into_iter().map(|h| h.path).collect();
    v.dedup();
    v
}

fn home() -> String {
    dirs::home_dir().unwrap().display().to_string()
}

fn one(p: &str) -> Vec<Option<String>> {
    vec![Some(p.to_string())]
}

#[test]
fn the_field_reports_command_names_its_home() {
    let src = "GNUPGHOME=/Users/x/Tools/gnupg git -c gpg.program=/opt/homebrew/bin/gpg \
               -c user.signingkey=ABCDEF0123456789 commit -S -s -m msg";
    assert_eq!(homes(src), one("/Users/x/Tools/gnupg"));
}

#[test]
fn every_way_of_setting_it_before_a_command() {
    for src in [
        "GNUPGHOME=/g/h git commit -S",
        "export GNUPGHOME=/g/h; git commit -S",
        "export GNUPGHOME=/g/h && git commit -S",
        "export GNUPGHOME=/g/h\ngit commit -S",
        "declare -x GNUPGHOME=/g/h; git commit -S",
        "typeset -x GNUPGHOME=/g/h; git commit -S",
        "GNUPGHOME=/g/h; export GNUPGHOME; git commit -S",
        "env GNUPGHOME=/g/h git commit -S",
        "/usr/bin/env GNUPGHOME=/g/h git commit -S",
        "env -i PATH=/usr/bin GNUPGHOME=/g/h git commit -S",
        "sudo GNUPGHOME=/g/h gpg --list-keys",
        "LC_ALL=C GNUPGHOME=/g/h git commit -S",
        "git status && GNUPGHOME=/g/h git commit -S",
        "(GNUPGHOME=/g/h git commit -S)",
        "{ GNUPGHOME=/g/h git commit -S; }",
        "sh -c 'GNUPGHOME=/g/h git commit -S'",
        "bash -c \"export GNUPGHOME=/g/h; git commit -S\"",
        "if true; then GNUPGHOME=/g/h git commit -S; fi",
        "GNUPGHOME=/g/h gpg --clearsign f | cat",
    ] {
        assert_eq!(homes(src), one("/g/h"), "{src}");
    }
}

#[test]
fn quoting_is_removed() {
    for src in [
        "GNUPGHOME='/g/h' git commit -S",
        "GNUPGHOME=\"/g/h\" git commit -S",
        "GNUPGHOME=/g/'h' git commit -S",
        "export GNUPGHOME=\"/g/h\"; git commit -S",
        "env 'GNUPGHOME=/g/h' git commit -S",
    ] {
        assert_eq!(homes(src), one("/g/h"), "{src}");
    }
    assert_eq!(
        homes("GNUPGHOME='/g/with space' git commit -S"),
        one("/g/with space")
    );
}

#[test]
fn the_home_folder_spelled_as_the_shell_expands_it() {
    let h = home();
    for src in [
        "GNUPGHOME=~/Tools/gnupg git commit -S",
        "GNUPGHOME=$HOME/Tools/gnupg git commit -S",
        "GNUPGHOME=${HOME}/Tools/gnupg git commit -S",
        "GNUPGHOME=\"$HOME/Tools/gnupg\" git commit -S",
        "GNUPGHOME=\"${HOME}/Tools/gnupg\" git commit -S",
        "export GNUPGHOME=~/Tools/gnupg; git commit -S",
    ] {
        assert_eq!(homes(src), one(&format!("{h}/Tools/gnupg")), "{src}");
    }
    assert_eq!(homes("GNUPGHOME=~ gpg -k"), one(&h));
    assert_eq!(homes("GNUPGHOME=$HOME gpg -k"), one(&h));
    // Quoted, `~` is just a character.
    assert_eq!(homes("GNUPGHOME='~/g' gpg -k"), one("~/g"));
}

#[test]
fn a_value_only_the_run_knows_has_no_path() {
    for src in [
        "GNUPGHOME=$(mktemp -d) gpg -k",
        "GNUPGHOME=`pwd`/g gpg -k",
        "GNUPGHOME=$G gpg -k",
        "GNUPGHOME=\"$G\" gpg -k",
        "GNUPGHOME=$HOMEX/g gpg -k",
        "GNUPGHOME=$HOME/$G gpg -k",
        "GNUPGHOME=${HOME}$(echo /x) gpg -k",
        "GNUPGHOME=~root/g gpg -k",
        "GNUPGHOME=/g/* gpg -k",
        "GNUPGHOME+=/x gpg -k",
        "export GNUPGHOME=$(cat f); gpg -k",
    ] {
        assert_eq!(homes(src), vec![None], "{src}");
    }
}

#[test]
fn relative_and_empty_values_are_kept_as_written() {
    assert_eq!(homes("GNUPGHOME=g gpg -k"), one("g"));
    assert_eq!(homes("GNUPGHOME=../g gpg -k"), one("../g"));
    assert_eq!(homes("GNUPGHOME= gpg -k"), one(""));
}

#[test]
fn several_homes_are_all_found() {
    assert_eq!(
        homes("GNUPGHOME=/a gpg -k; GNUPGHOME=/b gpg -k"),
        vec![Some("/a".into()), Some("/b".into())]
    );
}

#[test]
fn other_variables_and_mentions_are_not_homes() {
    for src in [
        "git commit -S",
        "echo GNUPGHOME=/g/h",
        "printf '%s' GNUPGHOME=/g/h",
        "GNUPGHOMEX=/g/h gpg -k",
        "XGNUPGHOME=/g/h gpg -k",
        "gpg --homedir /g/h -k",
        "cat GNUPGHOME=/g/h",
    ] {
        assert!(homes(src).is_empty(), "{src}: {:?}", homes(src));
    }
}

/// Bounded property test: a `GNUPGHOME` set in any of the ways above,
/// with any static value (spaces, quotes, unicode), around any other
/// commands, is found with exactly that value; any value holding an
/// expansion has no path.
#[test]
fn found_with_its_value_over_random_lines() {
    let mut seed: u64 = 0x5eed_9a9d;
    let mut next = || {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        seed
    };
    let parts = ["g", "Tools", "gnu pg", "é", "x.y", "a-b", "..", "."];
    let forms: [&dyn Fn(&str) -> String; 6] = [
        &|v| format!("GNUPGHOME={v} git commit -S -m m"),
        &|v| format!("export GNUPGHOME={v}; git commit -S"),
        &|v| format!("env GNUPGHOME={v} gpg --clearsign f"),
        &|v| format!("declare -x GNUPGHOME={v}\ngpg -k"),
        &|v| format!("sh -c \"GNUPGHOME={v} gpg -k\""),
        &|v| format!("git add . && GNUPGHOME={v} git commit -S | cat"),
    ];
    let around = ["", "ls; ", "cd sub && ", "true || "];
    for _ in 0..400 {
        let n = 1 + next() % 4;
        let mut path = String::new();
        for _ in 0..n {
            path.push('/');
            path.push_str(parts[(next() % parts.len() as u64) as usize]);
        }
        let form = forms[(next() % forms.len() as u64) as usize];
        let pre = around[(next() % around.len() as u64) as usize];
        let dynamic = next() % 3 == 0;
        let (value, want) = if dynamic {
            (format!("'{path}'$(id -u)"), None)
        } else if form("x").starts_with("sh -c") {
            // Inside double quotes already: escape nothing, quote with '.
            (format!("'{path}'"), Some(path.clone()))
        } else {
            (format!("\"{path}\""), Some(path.clone()))
        };
        let src = format!("{pre}{}", form(&value));
        let a = match analyze(&src, Path::new("/workspace")) {
            Ok(a) => a,
            Err(e) => panic!("{src:?}: {e}"),
        };
        let found: Vec<Option<String>> = a.gnupg_homes.iter().map(|h| h.path.clone()).collect();
        if found.is_empty() {
            // `sh -c "…$(id -u)…"`: the outer shell expands it, so the
            // string is only known at run time, and the line asks.
            assert!(dynamic && a.dynamic.is_some(), "{src:?}: {a:?}");
            continue;
        }
        assert!(found.iter().all(|f| *f == want), "{src:?}: {found:?}");
    }
}
