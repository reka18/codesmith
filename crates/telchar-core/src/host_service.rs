//! The host's login service (D92): a launchd agent on macOS, a systemd
//! user unit on Linux, that runs `telchar __host` at login and again if it
//! fails. `telchar configure` installs, restarts and removes it.
//!
//! The service gets the `PATH` and locale of the terminal that installed
//! it, so background sessions find the same tools a terminal session does
//! (launchd and systemd start services with a bare `PATH`), and tmux keeps
//! UTF-8.
//!
//! [`LOG_VAR`] is a test hook: set, the service manager's commands are
//! written to that file instead of run, so tests never touch the real
//! launchd or systemd.

use std::path::{Path, PathBuf};

/// launchd's label for the host.
pub const LABEL: &str = "com.skepticdogsoftware.telchar.host";
/// systemd's unit name for the host.
pub const UNIT: &str = "telchar-host.service";
/// The test hook (see the module docs).
pub const LOG_VAR: &str = "TELCHAR_SERVICE_LOG";

/// What the service runs, and with what.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Spec {
    /// The Telchar to run.
    pub program: PathBuf,
    /// Where its output goes.
    pub log: PathBuf,
    /// `PATH` for it and its sessions.
    pub path: String,
    /// `LANG` for it and its sessions.
    pub lang: String,
}

impl Spec {
    /// The spec for this Telchar, from this process's environment.
    pub fn here() -> Result<Spec, String> {
        let lang = std::env::var("LANG")
            .ok()
            .filter(|l| l.to_ascii_uppercase().contains("UTF-8") || l.contains("utf8"))
            .unwrap_or_else(|| "en_US.UTF-8".into());
        Ok(Spec {
            program: program()?,
            log: crate::host::state_path()
                .parent()
                .map(|d| d.join("host.log"))
                .ok_or("no state folder")?,
            path: std::env::var("PATH")
                .ok()
                .filter(|p| !p.is_empty())
                .unwrap_or_else(|| "/usr/bin:/bin:/usr/sbin:/sbin".into()),
            lang,
        })
    }
}

/// The Telchar a service should run: this one, by a path that survives
/// upgrades. Homebrew runs it from a versioned folder (`…/Cellar/telchar/
/// 1.2.3/bin/telchar`) that an upgrade removes, so there the `telchar` on
/// `PATH` that is this same file is used instead.
pub fn program() -> Result<PathBuf, String> {
    let exe = std::env::current_exe().map_err(|e| format!("finding Telchar: {e}"))?;
    let canon = exe.canonicalize().unwrap_or_else(|_| exe.clone());
    if !versioned(&canon) {
        return Ok(canon);
    }
    let on_path = std::env::var_os("PATH").and_then(|p| {
        std::env::split_paths(&p)
            .map(|d| d.join("telchar"))
            .find(|c| c.canonicalize().is_ok_and(|c| c == canon))
    });
    Ok(on_path.unwrap_or(canon))
}

/// Whether `p` is in a folder an upgrade replaces (Homebrew's Cellar).
pub fn versioned(p: &Path) -> bool {
    p.components().any(|c| c.as_os_str() == "Cellar")
}

/// `s` escaped for a plist's XML text.
pub(crate) fn xml(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

/// The launchd agent for `spec`.
pub fn plist(spec: &Spec) -> String {
    format!(
        r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
	<key>Label</key>
	<string>{LABEL}</string>
	<key>ProgramArguments</key>
	<array>
		<string>{program}</string>
		<string>{arg}</string>
	</array>
	<key>EnvironmentVariables</key>
	<dict>
		<key>PATH</key>
		<string>{path}</string>
		<key>LANG</key>
		<string>{lang}</string>
	</dict>
	<key>RunAtLoad</key>
	<true/>
	<key>KeepAlive</key>
	<dict>
		<key>SuccessfulExit</key>
		<false/>
	</dict>
	<key>ProcessType</key>
	<string>Interactive</string>
	<key>StandardOutPath</key>
	<string>{log}</string>
	<key>StandardErrorPath</key>
	<string>{log}</string>
</dict>
</plist>
"#,
        program = xml(&spec.program.display().to_string()),
        arg = crate::host::CHILD_ARG,
        path = xml(&spec.path),
        lang = xml(&spec.lang),
        log = xml(&spec.log.display().to_string()),
    )
}

/// `s` quoted for a systemd unit's `ExecStart`/`Environment` (C-style
/// double quotes; `%` doubled, since systemd expands it).
pub(crate) fn quoted(s: &str) -> String {
    let mut out = String::from("\"");
    for ch in s.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '%' => out.push_str("%%"),
            '\n' | '\r' => out.push(' '),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

/// The systemd user unit for `spec`.
pub fn unit(spec: &Spec) -> String {
    format!(
        "[Unit]\n\
         Description=Telchar's host of background sessions\n\
         \n\
         [Service]\n\
         ExecStart={program} {arg}\n\
         Environment={path}\n\
         Environment={lang}\n\
         Restart=on-failure\n\
         RestartSec=5\n\
         KillMode=process\n\
         StandardOutput=append:{log}\n\
         StandardError=append:{log}\n\
         \n\
         [Install]\n\
         WantedBy=default.target\n",
        program = quoted(&spec.program.display().to_string()),
        arg = crate::host::CHILD_ARG,
        path = quoted(&format!("PATH={}", spec.path)),
        lang = quoted(&format!("LANG={}", spec.lang)),
        log = spec.log.display(),
    )
}

/// The service file's text for this platform.
pub fn file_text(spec: &Spec) -> String {
    if cfg!(target_os = "macos") {
        plist(spec)
    } else {
        unit(spec)
    }
}

/// The service manager's commands, each as a program and its arguments.
pub type Cmd = Vec<String>;

fn cmd(parts: &[&str]) -> Cmd {
    parts.iter().map(|s| s.to_string()).collect()
}

fn gui(uid: u32) -> String {
    format!("gui/{uid}")
}

/// The commands that load the installed service (replacing a loaded one)
/// and start it.
pub fn install_cmds(file: &Path, uid: u32) -> Vec<Cmd> {
    if cfg!(target_os = "macos") {
        vec![
            cmd(&["launchctl", "bootout", &format!("{}/{LABEL}", gui(uid))]),
            cmd(&[
                "launchctl",
                "bootstrap",
                &gui(uid),
                &file.display().to_string(),
            ]),
        ]
    } else {
        vec![
            cmd(&["systemctl", "--user", "daemon-reload"]),
            cmd(&["systemctl", "--user", "enable", "--now", UNIT]),
        ]
    }
}

/// The commands that restart the host.
pub fn restart_cmds(uid: u32) -> Vec<Cmd> {
    if cfg!(target_os = "macos") {
        vec![cmd(&[
            "launchctl",
            "kickstart",
            "-k",
            &format!("{}/{LABEL}", gui(uid)),
        ])]
    } else {
        vec![cmd(&["systemctl", "--user", "restart", UNIT])]
    }
}

/// The commands that stop and unload the service (before its file goes).
pub fn uninstall_cmds(uid: u32) -> Vec<Cmd> {
    if cfg!(target_os = "macos") {
        vec![cmd(&[
            "launchctl",
            "bootout",
            &format!("{}/{LABEL}", gui(uid)),
        ])]
    } else {
        vec![cmd(&["systemctl", "--user", "disable", "--now", UNIT])]
    }
}

/// The commands to run after the file is removed.
pub fn after_uninstall_cmds() -> Vec<Cmd> {
    if cfg!(target_os = "macos") {
        Vec::new()
    } else {
        vec![cmd(&["systemctl", "--user", "daemon-reload"])]
    }
}

/// Run `c` (or, with [`LOG_VAR`] set, write it there). `quiet_fail`: a
/// failure doesn't count (unloading what isn't loaded).
fn run(c: &Cmd, quiet_fail: bool) -> Result<(), String> {
    if let Some(log) = std::env::var_os(LOG_VAR).filter(|v| !v.is_empty()) {
        use std::io::Write;
        let mut f = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(log)
            .map_err(|e| e.to_string())?;
        writeln!(f, "{}", c.join(" ")).map_err(|e| e.to_string())?;
        return Ok(());
    }
    let out = std::process::Command::new(&c[0])
        .args(&c[1..])
        .stdin(std::process::Stdio::null())
        .output()
        .map_err(|e| format!("running {}: {e}", c[0]))?;
    if out.status.success() || quiet_fail {
        return Ok(());
    }
    Err(format!(
        "{} failed: {}",
        c.join(" "),
        String::from_utf8_lossy(&out.stderr).trim()
    ))
}

fn uid() -> u32 {
    #[cfg(unix)]
    {
        crate::daemon::fs::euid()
    }
    #[cfg(not(unix))]
    {
        0
    }
}

/// Whether the service file is there.
pub fn installed() -> bool {
    crate::host::service_path().is_some_and(|p| p.is_file())
}

/// Whether a host runs now: someone holds its lock.
pub fn running() -> bool {
    #[cfg(unix)]
    {
        let Ok(dir) = crate::host::dir() else {
            return false;
        };
        let Ok(f) = std::fs::File::open(dir.join("host.lock")) else {
            return false;
        };
        !crate::daemon::fs::try_lock(&f)
    }
    #[cfg(not(unix))]
    {
        false
    }
}

/// Write the service file for `spec` and start the service.
pub fn install(spec: &Spec) -> Result<PathBuf, String> {
    let file = crate::host::service_path().ok_or("no home folder")?;
    if let Some(d) = spec.log.parent() {
        std::fs::create_dir_all(d).map_err(|e| format!("{}: {e}", d.display()))?;
    }
    if let Some(d) = file.parent() {
        std::fs::create_dir_all(d).map_err(|e| format!("{}: {e}", d.display()))?;
    }
    std::fs::write(&file, file_text(spec)).map_err(|e| format!("{}: {e}", file.display()))?;
    let cmds = install_cmds(&file, uid());
    for (i, c) in cmds.iter().enumerate() {
        // Unloading a service that isn't loaded fails; that's fine.
        let quiet = cfg!(target_os = "macos") && i == 0;
        run(c, quiet)?;
    }
    Ok(file)
}

/// Restart the host (background sessions keep running: they live in
/// tmux's server, and the new host finds them).
pub fn restart() -> Result<(), String> {
    restart_cmds(uid()).iter().try_for_each(|c| run(c, false))
}

/// Stop the service and remove its file.
pub fn uninstall() -> Result<(), String> {
    for c in uninstall_cmds(uid()) {
        run(&c, true)?;
    }
    if let Some(file) = crate::host::service_path() {
        match std::fs::remove_file(&file) {
            Ok(()) => {}
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(format!("{}: {e}", file.display())),
        }
    }
    after_uninstall_cmds().iter().try_for_each(|c| run(c, true))
}

#[cfg(test)]
#[path = "host_service_tests.rs"]
mod tests;
