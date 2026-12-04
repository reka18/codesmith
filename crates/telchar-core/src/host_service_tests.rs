use super::*;

fn spec() -> Spec {
    Spec {
        program: PathBuf::from("/Users/me/.local/bin/telchar"),
        log: PathBuf::from("/Users/me/.local/state/telchar/host/host.log"),
        path: "/opt/homebrew/bin:/usr/bin:/bin".into(),
        lang: "en_US.UTF-8".into(),
    }
}

#[test]
fn the_launchd_agent_runs_the_host_at_login_and_after_failures() {
    let p = plist(&spec());
    assert!(p.contains(&format!("<string>{LABEL}</string>")));
    assert!(
        p.contains("<string>/Users/me/.local/bin/telchar</string>\n\t\t<string>__host</string>")
    );
    assert!(p.contains("<key>RunAtLoad</key>\n\t<true/>"));
    // Only a failure brings it back: a second host leaves with success.
    assert!(p.contains("<key>SuccessfulExit</key>\n\t\t<false/>"));
    assert!(p.contains("<string>/opt/homebrew/bin:/usr/bin:/bin</string>"));
    assert!(p.contains("<string>en_US.UTF-8</string>"));
    assert!(p.contains("<string>/Users/me/.local/state/telchar/host/host.log</string>"));
}

#[test]
fn the_plist_escapes_what_xml_would_read_as_markup() {
    let mut s = spec();
    s.program = PathBuf::from("/Users/a&b/<x>/telchar");
    s.path = "/a\"b:/c</string><key>".into();
    let p = plist(&s);
    assert!(p.contains("/Users/a&amp;b/&lt;x&gt;/telchar"));
    assert!(p.contains("/a&quot;b:/c&lt;/string&gt;&lt;key&gt;"));
    // No injected element survives.
    assert_eq!(
        p.matches("<key>").count(),
        plist(&spec()).matches("<key>").count()
    );
}

#[test]
fn the_systemd_unit_runs_the_host_and_restarts_it_on_failure() {
    let u = unit(&spec());
    assert!(u.contains("ExecStart=\"/Users/me/.local/bin/telchar\" __host\n"));
    assert!(u.contains("Environment=\"PATH=/opt/homebrew/bin:/usr/bin:/bin\"\n"));
    assert!(u.contains("Environment=\"LANG=en_US.UTF-8\"\n"));
    assert!(u.contains("Restart=on-failure\n"));
    // Restarting the host leaves tmux's server, and its sessions, running.
    assert!(u.contains("KillMode=process\n"));
    assert!(u.contains("WantedBy=default.target\n"));
}

#[test]
fn the_unit_quotes_what_systemd_would_split_or_expand() {
    let mut s = spec();
    s.program = PathBuf::from("/home/a b/%h/te\"l\\char");
    s.path = "/x\ny".into();
    let u = unit(&s);
    assert!(u.contains("ExecStart=\"/home/a b/%%h/te\\\"l\\\\char\" __host\n"));
    // A newline can't start a new directive.
    assert!(u.contains("Environment=\"PATH=/x y\"\n"));
    assert_eq!(u.lines().filter(|l| l.starts_with("ExecStart=")).count(), 1);
}

#[test]
fn the_manager_commands_name_this_users_service() {
    let file = Path::new("/Users/me/Library/LaunchAgents/x.plist");
    let install = install_cmds(file, 501);
    let restart = restart_cmds(501);
    let remove = uninstall_cmds(501);
    if cfg!(target_os = "macos") {
        assert_eq!(
            install,
            vec![
                cmd(&[
                    "launchctl",
                    "bootout",
                    "gui/501/com.skepticdogsoftware.telchar.host"
                ]),
                cmd(&[
                    "launchctl",
                    "bootstrap",
                    "gui/501",
                    "/Users/me/Library/LaunchAgents/x.plist"
                ]),
            ]
        );
        assert_eq!(
            restart,
            vec![cmd(&[
                "launchctl",
                "kickstart",
                "-k",
                "gui/501/com.skepticdogsoftware.telchar.host"
            ])]
        );
        assert_eq!(
            remove,
            vec![cmd(&[
                "launchctl",
                "bootout",
                "gui/501/com.skepticdogsoftware.telchar.host"
            ])]
        );
        assert!(after_uninstall_cmds().is_empty());
    } else {
        assert_eq!(
            install.last().unwrap(),
            &cmd(&[
                "systemctl",
                "--user",
                "enable",
                "--now",
                "telchar-host.service"
            ])
        );
        assert_eq!(
            restart,
            vec![cmd(&[
                "systemctl",
                "--user",
                "restart",
                "telchar-host.service"
            ])]
        );
        assert_eq!(
            remove,
            vec![cmd(&[
                "systemctl",
                "--user",
                "disable",
                "--now",
                "telchar-host.service"
            ])]
        );
    }
}

#[test]
fn homebrews_versioned_folder_is_recognised() {
    assert!(versioned(Path::new(
        "/opt/homebrew/Cellar/telchar/1.0.0/bin/telchar"
    )));
    assert!(!versioned(Path::new("/Users/me/.local/bin/telchar")));
    assert!(!versioned(Path::new("/usr/bin/telchar")));
    // A folder merely containing the word isn't it.
    assert!(!versioned(Path::new("/Users/me/Cellars/telchar")));
}

#[test]
fn the_service_file_matches_the_platform() {
    let t = file_text(&spec());
    if cfg!(target_os = "macos") {
        assert!(t.starts_with("<?xml"));
    } else {
        assert!(t.starts_with("[Unit]"));
    }
}
