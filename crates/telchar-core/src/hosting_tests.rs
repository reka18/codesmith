use super::*;

struct World {
    _dir: tempfile::TempDir,
    home: PathBuf,
    outside: PathBuf,
}

fn world() -> World {
    let dir = tempfile::tempdir().unwrap();
    let home = dir.path().join("home");
    let outside = dir.path().join("outside");
    for d in ["code/app/src", "code/site", "notes"] {
        std::fs::create_dir_all(home.join(d)).unwrap();
    }
    std::fs::create_dir_all(&outside).unwrap();
    World {
        home: home.canonicalize().unwrap(),
        outside: outside.canonicalize().unwrap(),
        _dir: dir,
    }
}

#[test]
fn a_folder_under_home_is_added_resolved_and_once() {
    let w = world();
    let mut s = Settings::default();
    let added = s.add("~/code/app", &w.home).unwrap();
    assert_eq!(added, w.home.join("code/app").display().to_string());
    // The same folder, spelled another way, isn't listed twice.
    s.add(&format!("{}/code/app/", w.home.display()), &w.home)
        .unwrap();
    s.add("~/code/app/src/..", &w.home).unwrap();
    assert_eq!(s.folders, vec![added]);
}

#[test]
fn home_itself_outside_home_and_missing_folders_are_refused() {
    let w = world();
    let mut s = Settings::default();
    assert!(matches!(s.add("~", &w.home), Err(Refusal::OutsideHome(_))));
    assert!(matches!(
        s.add(&w.outside.display().to_string(), &w.home),
        Err(Refusal::OutsideHome(_))
    ));
    assert!(matches!(s.add("/", &w.home), Err(Refusal::OutsideHome(_))));
    assert!(matches!(
        s.add("~/code/nope", &w.home),
        Err(Refusal::Gone(_))
    ));
    // A file isn't a folder.
    std::fs::write(w.home.join("f.txt"), "x").unwrap();
    assert!(matches!(s.add("~/f.txt", &w.home), Err(Refusal::Gone(_))));
    // `..` can't climb out.
    assert!(matches!(
        s.add("~/code/../..", &w.home),
        Err(Refusal::OutsideHome(_))
    ));
    assert!(s.folders.is_empty());
}

#[cfg(unix)]
#[test]
fn a_symlink_out_of_home_is_refused_when_added() {
    let w = world();
    std::os::unix::fs::symlink(&w.outside, w.home.join("escape")).unwrap();
    let mut s = Settings::default();
    assert!(matches!(
        s.add("~/escape", &w.home),
        Err(Refusal::OutsideHome(_))
    ));
}

#[test]
fn a_start_is_allowed_in_a_listed_folder_or_under_one_only() {
    let w = world();
    let mut s = Settings::default();
    s.add("~/code/app", &w.home).unwrap();
    assert!(s.allows(&w.home.join("code/app"), &w.home).is_ok());
    assert!(s.allows(&w.home.join("code/app/src"), &w.home).is_ok());
    // A sibling whose name starts the same isn't under it.
    std::fs::create_dir_all(w.home.join("code/app2")).unwrap();
    for p in [
        w.home.join("code/app2"),
        w.home.join("code/site"),
        w.home.join("code"),
        w.home.clone(),
        w.outside.clone(),
        w.home.join("code/app/src/../.."),
    ] {
        assert!(
            matches!(s.allows(&p, &w.home), Err(Refusal::NotAllowed(_))),
            "{}",
            p.display()
        );
    }
    assert!(matches!(
        s.allows(&w.home.join("code/app/gone"), &w.home),
        Err(Refusal::Gone(_))
    ));
    // With nothing listed, nothing is allowed.
    assert!(Settings::default()
        .allows(&w.home.join("code/app"), &w.home)
        .is_err());
}

#[cfg(unix)]
#[test]
fn a_symlink_inside_an_allowed_folder_cant_lead_out_of_it() {
    let w = world();
    let mut s = Settings::default();
    s.add("~/code/app", &w.home).unwrap();
    std::os::unix::fs::symlink(&w.outside, w.home.join("code/app/out")).unwrap();
    std::os::unix::fs::symlink(w.home.join("notes"), w.home.join("code/app/notes")).unwrap();
    assert!(matches!(
        s.allows(&w.home.join("code/app/out"), &w.home),
        Err(Refusal::NotAllowed(_))
    ));
    assert!(matches!(
        s.allows(&w.home.join("code/app/notes"), &w.home),
        Err(Refusal::NotAllowed(_))
    ));
}

#[cfg(unix)]
#[test]
fn a_listed_folder_swapped_for_a_symlink_out_is_checked_again() {
    let w = world();
    let mut s = Settings::default();
    s.add("~/code/site", &w.home).unwrap();
    std::fs::remove_dir(w.home.join("code/site")).unwrap();
    std::os::unix::fs::symlink(&w.outside, w.home.join("code/site")).unwrap();
    // The listed path now leads outside home: it allows nothing, not even
    // what it leads to.
    assert!(s.allows(&w.outside, &w.home).is_err());
    assert!(s.allows(&w.home.join("code/site"), &w.home).is_err());
}

#[test]
fn the_limit_stays_in_range() {
    let mut s = Settings::default();
    assert_eq!(s.limit, DEFAULT_LIMIT);
    s.set_limit(0);
    assert_eq!(s.limit, 1);
    s.set_limit(10_000);
    assert_eq!(s.limit, MAX_LIMIT);
    s.set_limit(7);
    assert_eq!(s.limit, 7);
}

#[test]
fn removing_takes_the_one_named_and_ignores_past_the_end() {
    let w = world();
    let mut s = Settings::default();
    s.add("~/code/app", &w.home).unwrap();
    s.add("~/code/site", &w.home).unwrap();
    assert_eq!(s.remove(5), None);
    let gone = s.remove(0).unwrap();
    assert!(gone.ends_with("code/app"));
    assert_eq!(s.folders.len(), 1);
}

#[test]
fn settings_round_trip_privately_and_bad_files_are_the_defaults() {
    let w = world();
    let path = w.home.join("data/hosting.json");
    assert_eq!(load(&path), (Settings::default(), false));
    let mut s = Settings::default();
    s.add("~/code/app", &w.home).unwrap();
    s.model = Some("prov/model-a".into());
    s.agent = Some("plan".into());
    s.set_limit(3);
    save(&path, &s).unwrap();
    assert_eq!(load(&path), (s, true));
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = std::fs::metadata(&path).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o600);
    }
    std::fs::write(&path, "{not json").unwrap();
    assert_eq!(load(&path), (Settings::default(), true));
    // A hand-edited limit is kept in range.
    std::fs::write(&path, r#"{"folders": [], "limit": 999}"#).unwrap();
    assert_eq!(load(&path).0.limit, MAX_LIMIT);
}

#[test]
fn paths_are_shown_under_home_with_a_tilde() {
    let w = world();
    let p = w.home.join("code/app").display().to_string();
    assert_eq!(shown(&p, &w.home), "~/code/app");
    assert_eq!(shown(&w.home.display().to_string(), &w.home), "~");
    assert_eq!(shown("/elsewhere/x", &w.home), "/elsewhere/x");
    assert_eq!(expand("~", &w.home), w.home);
    assert_eq!(expand("~/a", &w.home), w.home.join("a"));
    assert_eq!(expand("/a", &w.home), PathBuf::from("/a"));
}

#[test]
fn many_folders_and_many_checks_stay_correct() {
    // Bounded stress: 60 listed folders, every one allows itself and its
    // subfolder and none allows its unlisted sibling.
    let w = world();
    let mut s = Settings::default();
    for i in 0..60 {
        std::fs::create_dir_all(w.home.join(format!("p/{i}/sub"))).unwrap();
        std::fs::create_dir_all(w.home.join(format!("q/{i}"))).unwrap();
        s.add(&format!("~/p/{i}"), &w.home).unwrap();
    }
    assert_eq!(s.folders.len(), 60);
    for i in 0..60 {
        assert!(s
            .allows(&w.home.join(format!("p/{i}/sub")), &w.home)
            .is_ok());
        assert!(s.allows(&w.home.join(format!("q/{i}")), &w.home).is_err());
    }
}
