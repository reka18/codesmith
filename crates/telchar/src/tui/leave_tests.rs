//! Tests for leaving the UI and upgrading from it (D93).

use super::*;
use crate::upgrade::{Detected, Method};

#[test]
fn exit_and_upgrade_alone_are_reserved() {
    for t in ["exit", "EXIT", " Exit ", "\texit\n"] {
        assert_eq!(reserved(t), Some("exit"), "{t:?}");
    }
    for t in ["upgrade", "Upgrade", "  UPGRADE "] {
        assert_eq!(reserved(t), Some("upgrade"), "{t:?}");
    }
    // With anything else, or another word: a message.
    for t in [
        "exit now",
        "please exit",
        "exit.",
        "exits",
        "quit",
        "upgrade telchar",
        "",
        "/exit",
    ] {
        assert_eq!(reserved(t), None, "{t:?}");
    }
}

#[test]
fn what_leaving_cuts_off_is_said_only_when_something_runs() {
    assert_eq!(cut_off(0, 0), None);
    assert_eq!(cut_off(1, 0).as_deref(), Some("A turn is running"));
    assert_eq!(
        cut_off(3, 0).as_deref(),
        Some("Turns are running in 3 tabs")
    );
    assert_eq!(
        cut_off(0, 1).as_deref(),
        Some("1 background command is running")
    );
    assert_eq!(
        cut_off(0, 4).as_deref(),
        Some("4 background commands are running")
    );
    assert_eq!(
        cut_off(1, 2).as_deref(),
        Some("A turn is running and 2 background commands are running")
    );
}

#[test]
fn only_a_copy_that_can_upgrade_itself_leaves_for_it() {
    assert_eq!(plan(&Detected::Method(Method::Binary)), Ok(Method::Binary));
    assert_eq!(plan(&Detected::Method(Method::Brew)), Ok(Method::Brew));
    assert_eq!(plan(&Detected::Method(Method::Cargo)), Ok(Method::Cargo));
    assert!(plan(&Detected::Source)
        .unwrap_err()
        .contains("source checkout"));
    assert!(plan(&Detected::System)
        .unwrap_err()
        .contains("package manager"));
    assert!(plan(&Detected::Unknown).is_err());
}

#[test]
fn each_package_manager_gets_its_own_command() {
    assert_eq!(manager_command(Method::Binary), None);
    assert_eq!(
        manager_command(Method::Brew),
        Some(("brew", vec!["upgrade", "reka18/tap/telchar"]))
    );
    let (prog, args) = manager_command(Method::Cargo).unwrap();
    assert_eq!(prog, "cargo");
    assert_eq!(args[0], "install");
    assert!(args.contains(&"--locked") && args.last() == Some(&"telchar"));
}

#[test]
fn the_new_telchar_starts_on_the_same_session() {
    assert_eq!(
        resume_args(Some("ses_1"), false, false),
        ["--session", "ses_1"]
    );
    assert_eq!(
        resume_args(Some("ses_1"), true, true),
        ["--session", "ses_1", "--any-folder", "--auto"]
    );
    // No session yet: a plain start.
    assert!(resume_args(None, false, false).is_empty());
    assert!(resume_args(Some(""), false, false).is_empty());
}
