//! Tests for headless agents' folders, answers and launch (D101). Every
//! test works in a folder of its own; nothing reads or writes the real
//! data folder, home, GPG home or service manager.

use super::*;
use std::os::unix::fs::PermissionsExt;

struct World {
    _dir: tempfile::TempDir,
    root: PathBuf,
    home: PathBuf,
    repo: PathBuf,
}

fn world() -> World {
    let dir = tempfile::tempdir().unwrap();
    let base = dir.path().canonicalize().unwrap();
    let home = base.join("home");
    let repo = home.join("code/app");
    std::fs::create_dir_all(repo.join(".git")).unwrap();
    World {
        root: base.join("data/agents"),
        home,
        repo,
        _dir: dir,
    }
}

fn user(w: &World) -> UserSetup {
    UserSetup {
        providers: serde_json::from_value(json!({
            "gateway": {"settings": {"baseURL": "http://127.0.0.1:1/v1", "apiKey": "{env:GATEWAY_KEY}"}},
            "other": {"settings": {"apiKey": "not-copied"}}
        }))
        .unwrap(),
        mcp: serde_json::from_value(json!({
            "fs": {"type": "local", "command": ["fs-server"]},
            "secret": {"type": "remote", "url": "https://example.test/mcp"}
        }))
        .unwrap(),
        homes: vec![w.home.clone()],
        ..Default::default()
    }
}

fn full(w: &World) -> Answers {
    let mut a = Answers::new("worker-1");
    a.repository = Some(w.repo.clone());
    a.provider = Some("gateway".into());
    a.model = Some("vendor-model".into());
    a.effort = Some("high".into());
    a.agent = Some("build".into());
    a.read_only = true;
    a.claude_tools = Some(ClaudeTools::Telchar);
    a.asks = Asks::Auto;
    a.deny = vec![Deny {
        action: "shell".into(),
        resource: "git push --force*".into(),
    }];
    a.steps = Some(400);
    a.websearch = Some("off".into());
    a.sandbox_write = vec!["~/scratch".into()];
    a.mcp = vec!["fs".into(), "missing".into()];
    a.skills = vec!["/opt/skills".into()];
    a.git = Git {
        name: Some("Agent Worker".into()),
        email: Some("agent@example.test".into()),
        signoff: true,
    };
    a.signing = Signing::Agent {
        subkey: "0123456789ABCDEF0123456789ABCDEF01234567".into(),
    };
    a.path = Some("/opt/bin:/usr/bin:/bin".into());
    a
}

fn mode(p: &Path) -> u32 {
    std::fs::symlink_metadata(p).unwrap().permissions().mode() & 0o777
}

#[test]
fn answers_round_trip_in_full_and_with_every_default() {
    let w = world();
    let a = full(&w);
    let text = serde_json::to_string(&a).unwrap();
    let back: Answers = serde_json::from_str(&text).unwrap();
    assert_eq!(back, a);
    // Only a name: every default.
    let d: Answers = serde_json::from_str(r#"{"name": "solo"}"#).unwrap();
    assert_eq!(d, Answers::new("solo"));
    assert_eq!(d.version, VERSION);
    assert_eq!(d.asks, Asks::Sender);
    assert_eq!(
        d.signing,
        Signing::User {
            profile: Profile::default()
        }
    );
    assert!(!d.read_only && !d.git.signoff && !d.has_key());
    assert_eq!(d.model_spec(), None);
    // The defaults are left out when written.
    let v = serde_json::to_value(Answers::new("solo")).unwrap();
    let keys: Vec<&String> = v.as_object().unwrap().keys().collect();
    assert_eq!(
        keys,
        ["asks", "git", "name", "read_only", "signing", "version"]
    );
    assert_eq!(v["signing"], json!({"by": "user", "profile": {}}));
}

#[test]
fn unknown_fields_are_kept_when_saved_again() {
    let a: Answers =
        serde_json::from_str(r#"{"name": "n", "future_setting": {"x": [1, 2]}, "another": true}"#)
            .unwrap();
    assert_eq!(a.extra["future_setting"], json!({"x": [1, 2]}));
    let v = serde_json::to_value(&a).unwrap();
    assert_eq!(v["future_setting"], json!({"x": [1, 2]}));
    assert_eq!(v["another"], json!(true));
    // A field of the wrong type is an error, not silently dropped.
    assert!(serde_json::from_str::<Answers>(r#"{"name": "n", "read_only": "yes"}"#).is_err());
    assert!(serde_json::from_str::<Answers>(r#"{"name": "n", "asks": "always"}"#).is_err());
    assert!(serde_json::from_str::<Answers>(r#"{"read_only": true}"#).is_err());
}

#[test]
fn the_model_spec_joins_provider_model_and_effort() {
    let mut a = Answers::new("n");
    a.model = Some("m".into());
    assert_eq!(a.model_spec().as_deref(), Some("m"));
    a.provider = Some("p".into());
    assert_eq!(a.model_spec().as_deref(), Some("p/m"));
    a.effort = Some("low".into());
    assert_eq!(a.model_spec().as_deref(), Some("p/m#low"));
}

#[test]
fn names_are_the_local_buses_names() {
    for ok in ["a", "worker", "worker-2", "a1-b2-c3", &"x".repeat(48)] {
        assert!(valid_name(ok), "{ok}");
    }
    for bad in [
        "",
        "Worker",
        "1abc",
        "-a",
        "a-",
        "a--b",
        "a_b",
        "a.b",
        "a b",
        "../x",
        "a/b",
        ".",
        "..",
        "ä",
        &"x".repeat(49),
    ] {
        assert!(!valid_name(bad), "{bad:?}");
        assert!(Layout::new(Path::new("/r"), bad).is_err(), "{bad:?}");
    }
}

/// Bounded property: generated names are valid exactly when they follow
/// the rule, and a valid name's folder is always a direct child of the
/// root (nothing escapes it).
#[test]
fn property_generated_names_follow_the_rule_and_stay_in_the_root() {
    let alphabet: Vec<char> = "ab-1Z_./ ".chars().collect();
    let mut seed: u64 = 0x9e37_79b9_7f4a_7c15;
    let mut next = || {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        seed
    };
    let root = Path::new("/agents-root");
    for _ in 0..5000 {
        let len = (next() % 12) as usize;
        let name: String = (0..len)
            .map(|_| alphabet[(next() % alphabet.len() as u64) as usize])
            .collect();
        let expected = !name.is_empty()
            && name.starts_with(|c: char| c.is_ascii_lowercase())
            && name
                .chars()
                .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-')
            && !name.ends_with('-')
            && !name.contains("--");
        assert_eq!(valid_name(&name), expected, "{name:?}");
        if let Ok(l) = Layout::new(root, &name) {
            assert_eq!(l.dir().parent(), Some(root), "{name:?}");
            assert_eq!(l.dir().components().count(), 3, "{name:?}");
        }
    }
}

#[test]
fn the_home_folder_and_root_are_refused_as_the_repository() {
    let w = world();
    let homes = vec![w.home.clone()];
    std::fs::create_dir_all(w.home.join(".git")).unwrap();
    let e = check_repository(&w.home, &w.root, &homes).unwrap_err();
    assert!(e.contains("home folder"), "{e}");
    let e = check_repository(Path::new("/"), &w.root, &homes).unwrap_err();
    assert!(e.contains("/"), "{e}");
    // Through a symlink to either.
    let links = w.home.parent().unwrap().join("links");
    std::fs::create_dir_all(&links).unwrap();
    std::os::unix::fs::symlink(&w.home, links.join("h")).unwrap();
    std::os::unix::fs::symlink("/", links.join("slash")).unwrap();
    assert!(check_repository(&links.join("h"), &w.root, &homes)
        .unwrap_err()
        .contains("home folder"));
    assert!(check_repository(&links.join("slash"), &w.root, &homes).is_err());
    // A path with `..` that lands on the home folder.
    let dotted = w.repo.join("../..");
    assert!(check_repository(&dotted, &w.root, &homes).is_err());
    // Relative, missing, not a repository, or in the agents' folder.
    assert!(check_repository(Path::new("code/app"), &w.root, &homes).is_err());
    assert!(check_repository(&w.home.join("nope"), &w.root, &homes).is_err());
    let plain = w.home.join("plain");
    std::fs::create_dir_all(&plain).unwrap();
    assert!(check_repository(&plain, &w.root, &homes)
        .unwrap_err()
        .contains("isn't a git repository"));
    let inside = w.root.join("x/workspace");
    std::fs::create_dir_all(inside.join(".git")).unwrap();
    assert!(check_repository(&inside, &w.root, &homes)
        .unwrap_err()
        .contains("agents' folder"));
    // A real repository is fine, and so is a symlink to one.
    check_repository(&w.repo, &w.root, &homes).unwrap();
    std::os::unix::fs::symlink(&w.repo, links.join("app")).unwrap();
    check_repository(&links.join("app"), &w.root, &homes).unwrap();
}

#[test]
fn bad_answers_are_refused_before_anything_is_written() {
    let w = world();
    let u = user(&w);
    let mut cases: Vec<Answers> = Vec::new();
    let base = || {
        let mut a = Answers::new("bad");
        a.model = Some("m".into());
        a
    };
    let mut a = base();
    a.git.name = Some("A\nB".into());
    cases.push(a);
    let mut a = base();
    a.git.email = Some("x@y\r".into());
    cases.push(a);
    let mut a = base();
    a.signing = Signing::Agent {
        subkey: "not-hex".into(),
    };
    cases.push(a);
    let mut a = base();
    a.signing = Signing::Agent {
        subkey: "ABCD".into(),
    };
    cases.push(a);
    let mut a = base();
    a.steps = Some(0);
    cases.push(a);
    let mut a = base();
    a.provider = Some("a/b".into());
    cases.push(a);
    let mut a = base();
    a.model = Some("has space".into());
    cases.push(a);
    let mut a = base();
    a.effort = Some("hi#gh".into());
    cases.push(a);
    let mut a = Answers::new("bad");
    a.effort = Some("high".into());
    cases.push(a);
    let mut a = base();
    a.deny = vec![Deny {
        action: "shell".into(),
        resource: " ".into(),
    }];
    cases.push(a);
    let mut a = base();
    a.sandbox_write = vec!["relative/x".into()];
    cases.push(a);
    let mut a = base();
    a.path = Some("/bin\n/evil".into());
    cases.push(a);
    let mut a = base();
    a.version = VERSION + 1;
    cases.push(a);
    let mut a = base();
    a.repository = Some(w.home.clone());
    cases.push(a);
    let mut a = base();
    a.signing = Signing::User {
        profile: Profile {
            gnupghome: Some("/x\0y".into()),
            ..Default::default()
        },
    };
    cases.push(a);
    for a in cases {
        assert!(save(&w.root, &a, Mode::New, &u).is_err(), "{a:?}");
        assert!(!w.root.join("bad").exists(), "{a:?}");
    }
}

#[test]
fn saving_makes_owner_only_folders_and_files_and_loads_back() {
    let w = world();
    let a = full(&w);
    let l = save(&w.root, &a, Mode::New, &user(&w)).unwrap();
    for d in [
        w.root.clone(),
        l.dir(),
        l.home(),
        l.workspace(),
        l.secrets(),
        l.worktrees(),
        l.gnupg(),
        l.home().join(".config"),
        l.config_dir(),
    ] {
        assert!(d.is_dir(), "{}", d.display());
        assert_eq!(mode(&d), 0o700, "{}", d.display());
    }
    for f in [
        l.answers(),
        l.log(),
        l.gitconfig(),
        l.config_dir().join("telchar.json"),
        l.config_dir().join("AGENTS.md"),
    ] {
        assert!(f.is_file(), "{}", f.display());
        assert_eq!(mode(&f), 0o600, "{}", f.display());
    }
    assert_eq!(load(&w.root, "worker-1").unwrap(), a);
    assert_eq!(list(&w.root), ["worker-1"]);
    // No key: no GPG home.
    let mut b = Answers::new("plain");
    b.model = Some("m".into());
    let l = save(&w.root, &b, Mode::New, &user(&w)).unwrap();
    assert!(!l.gnupg().exists());
    assert_eq!(list(&w.root), ["plain", "worker-1"]);
}

#[test]
fn a_name_is_made_once_and_changed_only_if_it_exists() {
    let w = world();
    let u = user(&w);
    let mut a = Answers::new("dup");
    save(&w.root, &a, Mode::New, &u).unwrap();
    let e = save(&w.root, &a, Mode::New, &u).unwrap_err();
    assert!(e.contains("already an agent called dup"), "{e}");
    a.steps = Some(9);
    save(&w.root, &a, Mode::Update, &u).unwrap();
    assert_eq!(load(&w.root, "dup").unwrap().steps, Some(9));
    let e = save(&w.root, &Answers::new("ghost"), Mode::Update, &u).unwrap_err();
    assert!(e.contains("no agent called ghost"), "{e}");
    assert!(load(&w.root, "ghost")
        .unwrap_err()
        .contains("no agent called ghost"));
    // A file that names another agent is refused.
    let l = Layout::new(&w.root, "dup").unwrap();
    std::fs::write(l.answers(), r#"{"name": "other"}"#).unwrap();
    assert!(load(&w.root, "dup")
        .unwrap_err()
        .contains("names the agent"));
    std::fs::write(l.answers(), "{").unwrap();
    assert!(load(&w.root, "dup").is_err());
}

/// A symlink planted at any of the agent's paths is never written
/// through: what it points to is untouched, and the save either refuses
/// or replaces the link itself with a file.
#[test]
fn no_file_is_written_through_a_symlink_planted_anywhere() {
    let w = world();
    let u = user(&w);
    let rel_paths = [
        "",
        "home",
        "workspace",
        "secrets",
        "worktrees",
        "home/.config",
        "home/.config/telchar",
        "home/.gnupg",
        "agent.json",
        "agent.log",
        "home/.gitconfig",
        "home/.config/telchar/telchar.json",
        "home/.config/telchar/AGENTS.md",
    ];
    for (i, rel) in rel_paths.iter().enumerate() {
        let w = world();
        let victim_dir = w.home.join(format!("victim{i}"));
        std::fs::create_dir_all(&victim_dir).unwrap();
        let victim_file = victim_dir.join("file");
        std::fs::write(&victim_file, "precious").unwrap();
        let mut a = full(&w);
        a.name = "target".into();
        // Saved once, so the folders exist; then the link is planted.
        if !rel.is_empty() {
            save(&w.root, &a, Mode::New, &u).unwrap();
        }
        let at = if rel.is_empty() {
            w.root.join("target")
        } else {
            w.root.join("target").join(rel)
        };
        let is_dir = !rel.contains('.') || rel.ends_with(".config") || rel.ends_with(".gnupg");
        let is_dir = is_dir && !rel.ends_with(".json") && !rel.ends_with(".log");
        if at.exists() {
            if at.is_dir() {
                std::fs::remove_dir_all(&at).unwrap();
            } else {
                std::fs::remove_file(&at).unwrap();
            }
        }
        std::fs::create_dir_all(at.parent().unwrap()).unwrap();
        let target = if is_dir { &victim_dir } else { &victim_file };
        std::os::unix::fs::symlink(target, &at).unwrap();
        let mode = if rel.is_empty() {
            Mode::New
        } else {
            Mode::Update
        };
        let r = save(&w.root, &a, mode, &u);
        assert_eq!(
            std::fs::read_to_string(&victim_file).unwrap(),
            "precious",
            "{rel}: {r:?}"
        );
        assert_eq!(
            std::fs::read_dir(&victim_dir).unwrap().count(),
            1,
            "{rel}: something was written in the victim folder"
        );
        match r {
            Err(_) => {}
            // A link to a file was replaced by a file.
            Ok(_) => {
                let m = std::fs::symlink_metadata(&at).unwrap();
                assert!(!m.file_type().is_symlink(), "{rel} is still a link");
                assert!(m.is_file(), "{rel}");
                assert!(!is_dir, "{rel}: a linked folder must be refused");
            }
        }
    }
    // And the agents' folder itself.
    let victim = w.home.join("victim-root");
    std::fs::create_dir_all(&victim).unwrap();
    std::fs::create_dir_all(w.root.parent().unwrap()).unwrap();
    std::os::unix::fs::symlink(&victim, &w.root).unwrap();
    assert!(save(&w.root, &Answers::new("x"), Mode::New, &u).is_err());
    assert_eq!(std::fs::read_dir(&victim).unwrap().count(), 0);
    assert!(load(&w.root, "x").is_err());
}

#[test]
fn loading_refuses_a_linked_answers_file() {
    let w = world();
    let u = user(&w);
    let l = save(&w.root, &Answers::new("a"), Mode::New, &u).unwrap();
    let elsewhere = w.home.join("other.json");
    std::fs::write(&elsewhere, r#"{"name": "a", "read_only": true}"#).unwrap();
    std::fs::remove_file(l.answers()).unwrap();
    std::os::unix::fs::symlink(&elsewhere, l.answers()).unwrap();
    assert!(load(&w.root, "a").unwrap_err().contains("symlink"));
}

#[test]
fn the_generated_config_carries_the_answers() {
    let w = world();
    let a = full(&w);
    let l = Layout::new(&w.root, &a.name).unwrap();
    let c = config_json(&a, &l, &user(&w));
    assert_eq!(c["model"], "gateway/vendor-model#high");
    assert_eq!(c["default_agent"], "build");
    assert_eq!(c["bus"], true);
    assert_eq!(c["tailbus"], false);
    // Only the chosen provider, with its key reference as written.
    assert_eq!(
        c["providers"]["gateway"]["settings"]["apiKey"],
        "{env:GATEWAY_KEY}"
    );
    assert!(c["providers"].get("other").is_none());
    assert_eq!(
        c["providers"]["claude-agent"]["settings"]["tools"],
        "telchar"
    );
    assert_eq!(
        c["permissions"],
        json!([{"action": "shell", "resource": "git push --force*", "effect": "deny"}])
    );
    assert_eq!(c["agents"]["build"]["steps"], 400);
    assert_eq!(c["websearch"]["mode"], "off");
    // The repository's git folder, so commits in worktrees work.
    assert_eq!(
        c["sandbox"]["write"],
        json!(["~/scratch", w.repo.join(".git").display().to_string()])
    );
    // Only chosen servers the user has.
    assert_eq!(
        c["mcp"]["servers"],
        json!({"fs": {"type": "local", "command": ["fs-server"]}})
    );
    assert_eq!(c["skills"], json!(["/opt/skills"]));
    // A bare agent's config has only the fixed settings.
    let b = Answers::new("bare");
    let c = config_json(&b, &Layout::new(&w.root, "bare").unwrap(), &user(&w));
    let keys: Vec<&String> = c.as_object().unwrap().keys().collect();
    assert_eq!(keys, ["$comment", "bus", "repo_warning", "tailbus"]);
    // And it parses as Telchar config.
    let text = serde_json::to_string(&config_json(&a, &l, &user(&w))).unwrap();
    let cfg: crate::config::Config =
        serde_json::from_value(crate::config::parse(&text, &w.root).unwrap()).unwrap();
    assert_eq!(cfg.bus, Some(true));
    assert_eq!(cfg.tailbus, Some(false));
}

#[test]
fn the_user_setup_is_read_without_filling_in_secrets() {
    std::env::set_var("TELCHAR_AGENTS_TEST_SECRET", "s3cret");
    let text = r#"{
        // a comment
        "providers": {"p": {"settings": {"apiKey": "{env:TELCHAR_AGENTS_TEST_SECRET}"}}},
        "mcp": {"servers": {"m": {"type": "local", "command": ["x"]}}},
    }"#;
    let u = UserSetup::from_config_text(text, Path::new("/"), vec![]);
    assert_eq!(
        u.providers["p"]["settings"]["apiKey"],
        "{env:TELCHAR_AGENTS_TEST_SECRET}"
    );
    assert!(u.mcp.contains_key("m"));
    let u = UserSetup::from_config_text("not json", Path::new("/"), vec![]);
    assert!(u.providers.is_empty() && u.mcp.is_empty());
}

#[test]
fn signing_shapes_the_git_config_and_agents_md() {
    let w = world();
    let mut a = full(&w);
    let l = Layout::new(&w.root, &a.name).unwrap();
    let g = gitconfig(&a);
    assert!(g.contains("[user]\n\tname = \"Agent Worker\"\n\temail = \"agent@example.test\"\n"));
    assert!(g.contains("\tsigningkey = \"0123456789ABCDEF0123456789ABCDEF01234567!\"\n"));
    assert!(g.contains("[commit]\n\tgpgsign = true\n[tag]\n\tgpgSign = true\n"));
    let md = agents_md(&a, &l);
    assert!(md.contains("git commit -s"), "{md}");
    assert!(md.contains("signed with your own key"), "{md}");
    assert!(
        md.contains(&format!("git -C {} worktree add", w.repo.display())),
        "{md}"
    );
    // You sign (the default): unsigned, never pushed.
    a.signing = Signing::default();
    a.git.signoff = false;
    let g = gitconfig(&a);
    assert!(!g.contains("signingkey"));
    assert!(g.contains("[commit]\n\tgpgsign = false\n[tag]\n\tgpgSign = false\n"));
    let md = agents_md(&a, &l);
    assert!(md.contains("Commit unsigned"), "{md}");
    assert!(md.contains("never push"), "{md}");
    assert!(!md.contains("commit -s"), "{md}");
    // No repository: the workspace.
    a.repository = None;
    assert!(agents_md(&a, &l).contains(&l.workspace().display().to_string()));
    // Quotes and backslashes can't break out of a value.
    a.git.name = Some("A \"B\" \\ C".into());
    assert!(gitconfig(&a).contains("name = \"A \\\"B\\\" \\\\ C\"\n"));
    // An empty identity writes no [user] section.
    assert!(!gitconfig(&Answers::new("x")).contains("[user]"));
}

fn user_dirs() -> UserDirs {
    UserDirs {
        data: PathBuf::from("/u/data"),
        state: PathBuf::from("/u/state"),
        services: PathBuf::from("/u/services"),
    }
}

#[test]
fn the_launch_with_a_key_and_auto_and_read_only() {
    let w = world();
    let a = full(&w);
    let l = Layout::new(&w.root, &a.name).unwrap();
    let r = launch(&a, &l, &user_dirs());
    assert_eq!(r.cwd, l.worktrees());
    assert_eq!(r.set["HOME"], l.home().display().to_string());
    assert_eq!(r.set["GNUPGHOME"], l.gnupg().display().to_string());
    assert_eq!(r.set["PATH"], "/opt/bin:/usr/bin:/bin");
    assert_eq!(r.set[NAME_VAR], "worker-1");
    assert_eq!(r.set[USER_DATA_VAR], "/u/data");
    assert_eq!(r.set[USER_STATE_VAR], "/u/state");
    assert_eq!(r.set[USER_SERVICE_VAR], "/u/services");
    assert!(r.gpg_first);
    assert!(r.read_only && r.auto && r.bus_forced);
    assert!(r.remove.contains(&"TAILBUS_AGENT".to_string()));
    assert!(!r.remove.contains(&"GNUPGHOME".to_string()));
    for v in [
        "XDG_CONFIG_HOME",
        "XDG_DATA_HOME",
        "TELCHAR_CONFIG_DIR",
        "TELCHAR_DB",
    ] {
        assert!(r.remove.contains(&v.to_string()), "{v}");
    }
    // The bus switch is left for the agent's commands; the process ignores it.
    assert!(!r.remove.contains(&"TELCHAR_BUS".to_string()));
    assert!(!r.set.contains_key("TELCHAR_BUS"));
    assert_eq!(
        r.args(),
        [
            "--headless",
            "--name",
            "worker-1",
            "-m",
            "gateway/vendor-model#high",
            "--agent",
            "build",
            "--read-only",
            "--auto"
        ]
    );
}

#[test]
fn the_launch_without_a_key_asks_the_sender_and_never_gets_the_users_gpg_home() {
    let w = world();
    let mut a = Answers::new("plain");
    a.model = Some("m".into());
    let l = Layout::new(&w.root, "plain").unwrap();
    let r = launch(&a, &l, &user_dirs());
    assert_eq!(r.cwd, l.workspace());
    assert!(!r.set.contains_key("GNUPGHOME"));
    assert!(r.remove.contains(&"GNUPGHOME".to_string()));
    assert!(!r.set.contains_key("PATH"), "no saved PATH: the service's");
    assert!(!r.gpg_first && !r.auto && !r.read_only);
    assert_eq!(r.args(), ["--headless", "--name", "plain", "-m", "m"]);
    // Nothing is both set and removed.
    assert!(r.remove.iter().all(|k| !r.set.contains_key(k)));
}

#[test]
fn the_protected_entries_cover_the_folder_and_carve_out_each_agents_work() {
    let w = world();
    let u = user(&w);
    for n in ["a", "b"] {
        save(&w.root, &Answers::new(n), Mode::New, &u).unwrap();
    }
    let services = w.home.join("svc");
    let p = protected_in(
        std::slice::from_ref(&w.root),
        std::slice::from_ref(&services),
    );
    let r = w.root.display().to_string();
    for e in [
        r.clone(),
        format!("{r}/*"),
        format!("!{r}/a/workspace/*"),
        format!("!{r}/a/worktrees/*"),
        format!("!{r}/b/workspace/*"),
        format!("!{r}/b/worktrees/*"),
    ] {
        assert!(p.contains(&e), "{e} in {p:?}");
    }
    assert!(p
        .iter()
        .any(|e| e.starts_with(&services.display().to_string()) && e.contains('*')));
    // Judged by the guard Telchar's gate and Claude Code's hook share.
    let g = telchar_ai::claude_agent::guard::Guard::new(&p, Some(w.home.clone()));
    assert!(g.protects(&w.root.join("a/agent.json")).is_some());
    assert!(g.protects(&w.root.join("b/home/.gitconfig")).is_some());
    assert!(g.protects(&w.root.join("c/agent.json")).is_some());
    assert!(g.protects(&w.root.join("a/worktrees/t/x.rs")).is_none());
    let svc = services.join(crate::agent_service::file_name(
        crate::agent_service::Os::here(),
        "a",
    ));
    assert!(g.protects(&svc).is_some());
}

#[test]
fn this_processs_protected_paths_include_the_agents() {
    let p = crate::host::protected_paths();
    let r = root().display().to_string();
    assert!(p.contains(&r), "{p:?}");
    assert!(p.contains(&format!("{r}/*")), "{p:?}");
    let pattern = crate::agent_service::file_pattern(crate::agent_service::Os::here());
    assert!(p.iter().any(|e| e.ends_with(&pattern)), "{p:?}");
}

/// Stress: many agents saved, changed and loaded at once, each load a
/// whole file.
#[test]
fn many_agents_saved_and_loaded_concurrently_stay_whole() {
    let w = world();
    let u = std::sync::Arc::new(user(&w));
    let root = std::sync::Arc::new(w.root.clone());
    let threads: Vec<_> = (0..16)
        .map(|t| {
            let (u, root) = (u.clone(), root.clone());
            std::thread::spawn(move || {
                let name = format!("agent-{t}");
                let mut a = Answers::new(&name);
                save(&root, &a, Mode::New, &u).unwrap();
                for i in 0..20u32 {
                    a.steps = Some(i + 1);
                    save(&root, &a, Mode::Update, &u).unwrap();
                    let back = load(&root, &name).unwrap();
                    assert_eq!(back.name, name);
                    // Another thread's agent, mid-change, is whole too.
                    let other = format!("agent-{}", (t + 1) % 16);
                    if let Ok(o) = load(&root, &other) {
                        assert_eq!(o.name, other);
                    }
                }
            })
        })
        .collect();
    for t in threads {
        t.join().unwrap();
    }
    assert_eq!(list(&w.root).len(), 16);
    for t in 0..16 {
        assert_eq!(
            load(&w.root, &format!("agent-{t}")).unwrap().steps,
            Some(20)
        );
    }
    // Racing to make the same name: exactly one wins.
    let wins: usize = (0..8)
        .map(|_| {
            let (u, root) = (u.clone(), root.clone());
            std::thread::spawn(move || save(&root, &Answers::new("same"), Mode::New, &u).is_ok())
        })
        .collect::<Vec<_>>()
        .into_iter()
        .map(|t| t.join().unwrap() as usize)
        .sum();
    assert_eq!(wins, 1);
}

#[test]
fn a_gateway_url_lands_in_the_providers_settings_and_is_checked() {
    let w = world();
    let mut a = Answers::new("gw");
    a.provider = Some("bifrost".into());
    a.base_url = Some("http://127.0.0.1:8080".into());
    let l = Layout::new(&w.root, "gw").unwrap();
    let c = config_json(&a, &l, &user(&w));
    assert_eq!(
        c["providers"]["bifrost"]["settings"]["baseURL"],
        "http://127.0.0.1:8080"
    );
    // A user definition keeps its other settings, the URL replacing theirs.
    a.provider = Some("gateway".into());
    let c = config_json(&a, &l, &user(&w));
    assert_eq!(
        c["providers"]["gateway"]["settings"]["baseURL"],
        "http://127.0.0.1:8080"
    );
    assert_eq!(
        c["providers"]["gateway"]["settings"]["apiKey"],
        "{env:GATEWAY_KEY}"
    );
    a.check(&w.root, std::slice::from_ref(&w.home)).unwrap();
    for bad in ["ftp://x", "http://a b", "localhost:1", "http://x\n"] {
        a.base_url = Some(bad.into());
        assert!(a.check(&w.root, &[]).is_err(), "{bad}");
    }
    let mut b = Answers::new("gw");
    b.base_url = Some("http://x".into());
    assert!(b
        .check(&w.root, &[])
        .unwrap_err()
        .contains("needs a provider"));
}

#[test]
fn the_users_own_agent_is_copied_with_its_step_limit() {
    let w = world();
    let mut u = user(&w);
    u.agents = serde_json::from_value(json!({
        "fixer": {"system": "You fix things.", "steps": 50},
        "build": {"system": "never copied: build is built in"}
    }))
    .unwrap();
    let mut a = Answers::new("x");
    a.agent = Some("fixer".into());
    let l = Layout::new(&w.root, "x").unwrap();
    let c = config_json(&a, &l, &u);
    assert_eq!(c["agents"]["fixer"]["system"], "You fix things.");
    assert_eq!(c["agents"]["fixer"]["steps"], 50);
    a.steps = Some(7);
    let c = config_json(&a, &l, &u);
    assert_eq!(c["agents"]["fixer"]["steps"], 7);
    a.agent = Some("build".into());
    let c = config_json(&a, &l, &u);
    assert_eq!(c["agents"], json!({"build": {"steps": 7}}));
    // An agent the user hasn't got is named, not invented.
    a.agent = Some("nobody".into());
    a.steps = None;
    let c = config_json(&a, &l, &u);
    assert!(c.get("agents").is_none());
    assert_eq!(c["default_agent"], "nobody");
}

#[test]
fn the_user_setup_has_their_agents_files_and_skills() {
    let w = world();
    let dir = w.home.join(".config/telchar");
    std::fs::create_dir_all(dir.join("agents")).unwrap();
    std::fs::write(
        dir.join("agents/writer.md"),
        "---\ndescription: Writes\n---\nYou write.\n",
    )
    .unwrap();
    let u = UserSetup::from_config_text(
        r#"{"skills": ["~/skills", 3], "agents": {"fixer": {"system": "s"}}}"#,
        &dir,
        vec![],
    );
    assert_eq!(u.skills, vec!["~/skills".to_string()]);
    assert!(u.agents.contains_key("fixer"));
    assert!(u.agents.contains_key("writer"), "{:?}", u.agents);
}

#[test]
fn an_mcp_servers_secrets_are_found_once_each_and_rewritten_to_its_copies() {
    let def = json!({
        "type": "remote",
        "url": "https://example.invalid/mcp",
        "headers": {
            "Authorization": "Bearer {env:MCP_TOKEN}",
            "X-Again": "{env:MCP_TOKEN}",
            "X-Key": "{file:~/keys/api key.txt}",
            "X-Other": "{file:keys/api key.txt}"
        }
    });
    let refs = secret_refs("remote one", &def);
    assert_eq!(refs.len(), 3, "{refs:?}");
    assert_eq!(refs[0].source, SecretSource::Env("MCP_TOKEN".into()));
    assert_eq!(refs[0].file, "mcp-remote_one-MCP_TOKEN");
    assert_eq!(
        refs[1].source,
        SecretSource::File("~/keys/api key.txt".into())
    );
    assert_eq!(refs[1].file, "mcp-remote_one-api_key_txt");
    assert_eq!(refs[2].file, "mcp-remote_one-api_key_txt-2");
    // No file name can lead out of `secrets`.
    for r in &refs {
        assert!(!r.file.contains('/') && !r.file.contains(".."), "{r:?}");
    }
    let secrets = Path::new("/data/agents/x/secrets");
    let out = with_copied_secrets("remote one", &def, secrets);
    assert_eq!(
        out["headers"]["Authorization"],
        "Bearer {file:/data/agents/x/secrets/mcp-remote_one-MCP_TOKEN}"
    );
    assert_eq!(
        out["headers"]["X-Again"],
        "{file:/data/agents/x/secrets/mcp-remote_one-MCP_TOKEN}"
    );
    assert_eq!(
        out["headers"]["X-Other"],
        "{file:/data/agents/x/secrets/mcp-remote_one-api_key_txt-2}"
    );
    assert_eq!(out["url"], "https://example.invalid/mcp");
    assert!(secret_refs("plain", &json!({"command": ["x"]})).is_empty());
}

#[test]
fn copied_secrets_are_used_only_for_the_servers_chosen() {
    let w = world();
    let mut u = user(&w);
    u.mcp.insert(
        "tok".into(),
        json!({"type": "remote", "url": "https://example.invalid", "headers": {"A": "{env:TOK}"}}),
    );
    let mut a = Answers::new("x");
    a.mcp = vec!["tok".into(), "fs".into()];
    let l = Layout::new(&w.root, "x").unwrap();
    let c = config_json(&a, &l, &u);
    assert_eq!(c["mcp"]["servers"]["tok"]["headers"]["A"], "{env:TOK}");
    a.mcp_secrets = vec!["tok".into()];
    a.check(&w.root, &[]).unwrap();
    let c = config_json(&a, &l, &u);
    assert_eq!(
        c["mcp"]["servers"]["tok"]["headers"]["A"],
        format!("{{file:{}}}", l.secrets().join("mcp-tok-TOK").display())
    );
    // Copying the secrets of a server it doesn't get is refused.
    a.mcp_secrets = vec!["fs-not-chosen".into()];
    assert!(a.check(&w.root, &[]).is_err());
}
