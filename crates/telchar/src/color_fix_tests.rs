//! Tests for the installers' screen and tmux fix (D83). Nothing here reads
//! the real environment, PATH or rc files: each test gives its own.

use super::*;
use std::collections::{HashMap, HashSet};

struct Fake {
    env: HashMap<String, String>,
    files: HashMap<PathBuf, String>,
    programs: HashSet<PathBuf>,
}

impl Fake {
    /// HOME is /home/u and PATH /usr/bin:/opt/bin, with nothing on it.
    fn new() -> Fake {
        let mut env = HashMap::new();
        env.insert("HOME".into(), "/home/u".into());
        env.insert("PATH".into(), "/usr/bin:/opt/bin".into());
        Fake {
            env,
            files: HashMap::new(),
            programs: HashSet::new(),
        }
    }
    fn var(mut self, k: &str, v: &str) -> Fake {
        self.env.insert(k.into(), v.into());
        self
    }
    fn unset(mut self, k: &str) -> Fake {
        self.env.remove(k);
        self
    }
    fn file(mut self, path: &str, text: &str) -> Fake {
        self.files.insert(PathBuf::from(path), text.into());
        self
    }
    fn program(mut self, path: &str) -> Fake {
        self.programs.insert(PathBuf::from(path));
        self
    }
    fn fixes(&self) -> Vec<Fix> {
        fixes(&Inputs {
            env: &|k| self.env.get(k).cloned(),
            read: &|p| self.files.get(p).cloned(),
            executable: &|p| self.programs.contains(p),
        })
    }
    fn commands(&self) -> Vec<String> {
        self.fixes().into_iter().map(|f| f.command).collect()
    }
}

const SCREEN_FIX: &str = "echo 'truecolor on' >> ~/.screenrc";
const TMUX_FIX: &str = "echo \"set -as terminal-features ',*:RGB'\" >> ~/.tmux.conf";

fn screen() -> Fake {
    Fake::new().program("/usr/bin/screen")
}

fn tmux() -> Fake {
    Fake::new().program("/opt/bin/tmux")
}

// --- screen ---

#[test]
fn screen_without_a_truecolor_line_gets_the_fix() {
    assert_eq!(screen().commands(), [SCREEN_FIX], "no ~/.screenrc");
    let f = screen().file("/home/u/.screenrc", "startup_message off\n# truecolor on\n");
    assert_eq!(f.commands(), [SCREEN_FIX], "a comment isn't a setting");
    let note = &screen().fixes()[0].note;
    assert!(note.contains("Ctrl-A :truecolor on"), "{note}");
}

#[test]
fn a_truecolor_line_on_or_off_means_no_screen_fix() {
    for line in [
        "truecolor on",
        "truecolor off",
        "  truecolor\ton",
        "truecolor",
    ] {
        let f = screen().file("/home/u/.screenrc", &format!("vbell off\n{line}\n"));
        assert!(f.fixes().is_empty(), "{line:?}");
    }
    // A word that only starts like it isn't the setting.
    let f = screen().file("/home/u/.screenrc", "truecolors on\n");
    assert_eq!(f.commands(), [SCREEN_FIX]);
}

#[test]
fn screenrc_names_the_file_read_and_shown() {
    let f = screen().var("SCREENRC", "/etc/u/screen.conf");
    assert_eq!(f.commands(), ["echo 'truecolor on' >> /etc/u/screen.conf"]);
    // ~/.screenrc isn't read when SCREENRC names another file.
    let f = screen()
        .var("SCREENRC", "/etc/u/screen.conf")
        .file("/home/u/.screenrc", "truecolor on\n");
    assert_eq!(f.commands().len(), 1);
    let f = screen()
        .var("SCREENRC", "/etc/u/screen.conf")
        .file("/etc/u/screen.conf", "truecolor on\n");
    assert!(f.fixes().is_empty());
    // A path the shell would split, expand or end early is quoted.
    for (path, shown) in [
        ("/my rc/it's", r"'/my rc/it'\''s'"),
        ("~/rc", "'~/rc'"),
        ("/a/$HOME", "'/a/$HOME'"),
    ] {
        let f = screen().var("SCREENRC", path);
        assert_eq!(
            f.commands(),
            [format!("echo 'truecolor on' >> {shown}")],
            "{path}"
        );
    }
}

#[test]
fn no_screen_on_path_no_screen_fix() {
    assert!(Fake::new().fixes().is_empty());
    // Elsewhere than PATH, or not executable (not in `programs`), it
    // doesn't count.
    assert!(Fake::new()
        .program("/usr/local/bin/screen")
        .fixes()
        .is_empty());
    let f = Fake::new().program("/usr/bin/screen").var("PATH", "");
    assert!(f.fixes().is_empty());
    // Empty PATH entries are skipped, not taken as the current folder.
    let f = Fake::new().program("screen").var("PATH", "::");
    assert!(f.fixes().is_empty());
}

#[test]
fn screen_without_a_home_or_screenrc_has_nothing_to_point_at() {
    assert!(screen().unset("HOME").fixes().is_empty());
    let f = screen().unset("HOME").var("SCREENRC", "/etc/s.conf");
    assert_eq!(f.commands(), ["echo 'truecolor on' >> /etc/s.conf"]);
}

// --- tmux ---

#[test]
fn tmux_without_an_rgb_line_gets_the_fix() {
    assert_eq!(tmux().commands(), [TMUX_FIX], "no config");
    for text in [
        "set -g mouse on\n",
        "# set -as terminal-features ',*:RGB'\n",
        "set -g default-terminal 'tmux-256color'\n",
        "set -as terminal-features ',xterm*:clipboard'\n",
        "set -g status-right 'RGB Tc'\n",
    ] {
        let f = tmux().file("/home/u/.tmux.conf", text);
        assert_eq!(f.commands(), [TMUX_FIX], "{text:?}");
    }
    let note = &tmux().fixes()[0].note;
    assert!(note.contains("tmux source-file ~/.tmux.conf"), "{note}");
}

#[test]
fn a_line_granting_rgb_or_tc_means_no_tmux_fix() {
    for text in [
        "set -as terminal-features ',*:RGB'\n",
        "set-option -sa terminal-features \",xterm-256color:RGB\"\n",
        "set -ga terminal-overrides ',xterm-256color:Tc'\n",
        "set -g terminal-overrides 'xterm*:Tc:smcup@:rmcup@'\n",
        "  set -as terminal-features 'xterm*:clipboard:RGB:usstyle'\n",
    ] {
        let f = tmux().file("/home/u/.tmux.conf", &format!("set -g mouse on\n{text}"));
        assert!(f.fixes().is_empty(), "{text:?}");
    }
}

#[test]
fn the_tmux_config_in_the_config_folder_when_only_that_one_exists() {
    let f = tmux().file("/home/u/.config/tmux/tmux.conf", "set -g mouse on\n");
    let fixes = f.fixes();
    assert!(
        fixes[0].command.ends_with(">> ~/.config/tmux/tmux.conf"),
        "{:?}",
        fixes[0]
    );
    assert!(fixes[0]
        .note
        .contains("source-file ~/.config/tmux/tmux.conf"));
    // It counts when it grants RGB.
    let f = tmux().file(
        "/home/u/.config/tmux/tmux.conf",
        "set -as terminal-features ',*:RGB'\n",
    );
    assert!(f.fixes().is_empty());
    // With both, ~/.tmux.conf is the one tmux reads.
    let f = tmux()
        .file(
            "/home/u/.config/tmux/tmux.conf",
            "set -as terminal-features ',*:RGB'\n",
        )
        .file("/home/u/.tmux.conf", "set -g mouse on\n");
    assert_eq!(f.commands(), [TMUX_FIX]);
    // XDG_CONFIG_HOME moves the config folder.
    let f = tmux()
        .var("XDG_CONFIG_HOME", "/cfg")
        .file("/cfg/tmux/tmux.conf", "");
    assert!(f.commands()[0].ends_with(">> /cfg/tmux/tmux.conf"));
    // Under the home folder it's shown with ~, when it's typeable bare.
    let f = tmux()
        .var("XDG_CONFIG_HOME", "/home/u/my cfg")
        .file("/home/u/my cfg/tmux/tmux.conf", "");
    assert!(f.commands()[0].ends_with(">> '/home/u/my cfg/tmux/tmux.conf'"));
}

#[test]
fn no_tmux_or_no_home_no_tmux_fix() {
    assert!(Fake::new().program("/opt/tmux").fixes().is_empty());
    assert!(tmux().unset("HOME").fixes().is_empty());
}

// --- Both, and the text ---

#[test]
fn both_come_screen_first() {
    let f = screen().program("/opt/bin/tmux");
    assert_eq!(f.commands(), [SCREEN_FIX, TMUX_FIX]);
}

#[test]
fn every_fix_appends_and_never_starts_with_a_bang() {
    let f = screen()
        .program("/opt/bin/tmux")
        .var("SCREENRC", "/x/it's here");
    for c in f.commands() {
        assert!(c.contains(" >> "), "{c}");
        assert!(!c.contains(" > "), "{c}");
        assert!(!c.starts_with('!'), "{c}");
        assert!(c.starts_with("echo "), "{c}");
    }
}

#[test]
fn the_text_is_each_note_then_its_command_indented() {
    assert_eq!(text(&[]), "");
    let fixes = screen().program("/opt/bin/tmux").fixes();
    let t = text(&fixes);
    let lines: Vec<&str> = t.lines().collect();
    assert_eq!(lines.len(), 6, "{t}");
    assert_eq!(lines[0], "");
    assert_eq!(lines[2], format!("  {SCREEN_FIX}"));
    assert_eq!(lines[3], "");
    assert_eq!(lines[5], format!("  {TMUX_FIX}"));
    // Short notes: each fits a common 100-column window.
    for f in &fixes {
        assert!(f.note.chars().count() <= 100, "{}", f.note);
    }
}

/// Bounded property: for random config texts (lines built from a small
/// vocabulary, with a fixed seed), the fix shows exactly when no line,
/// comments aside, is the setting.
#[test]
fn random_configs_get_the_fix_exactly_when_the_setting_is_missing() {
    const SCREEN_WORDS: &[&str] = &[
        "truecolor",
        "truecolors",
        "#",
        "# truecolor",
        "vbell",
        "on",
        "off",
        "\t",
        "defscrollback 5000",
    ];
    const TMUX_WORDS: &[&str] = &[
        "set",
        "-as",
        "terminal-features",
        "terminal-overrides",
        "',*:RGB'",
        "',xterm*:Tc'",
        "'xterm*:clipboard'",
        "#",
        "mouse",
        "RGB",
        "status-right",
    ];
    let mut seed: u64 = 0x2545_f491_4f6c_dd1d;
    let mut next = move || {
        seed ^= seed >> 12;
        seed ^= seed << 25;
        seed ^= seed >> 27;
        seed.wrapping_mul(0x9e37_79b9_7f4a_7c15)
    };
    let config = |words: &[&str], next: &mut dyn FnMut() -> u64| {
        (0..next() % 5)
            .map(|_| {
                (0..1 + next() % 4)
                    .map(|_| words[(next() % words.len() as u64) as usize])
                    .collect::<Vec<_>>()
                    .join(" ")
            })
            .collect::<Vec<_>>()
            .join("\n")
    };
    for _ in 0..500 {
        let text = config(SCREEN_WORDS, &mut next);
        let has = text
            .lines()
            .any(|l| l.split_whitespace().next() == Some("truecolor"));
        let f = screen().file("/home/u/.screenrc", &text);
        assert_eq!(f.fixes().is_empty(), has, "{text:?}");

        let text = config(TMUX_WORDS, &mut next);
        let grants = text.lines().any(|l| {
            let l = l.trim_start();
            !l.starts_with('#')
                && ["terminal-features", "terminal-overrides"].iter().any(|k| {
                    l.find(k).is_some_and(|i| {
                        let rest = &l[i..];
                        rest.contains(":RGB") || rest.contains(":Tc") || rest.contains(" RGB")
                    })
                })
        });
        let f = tmux().file("/home/u/.tmux.conf", &text);
        assert_eq!(f.fixes().is_empty(), grants, "{text:?}");
    }
}

#[test]
fn a_real_executable_check_needs_the_execute_bit() {
    let dir = tempfile::tempdir().unwrap();
    let p = dir.path().join("screen");
    std::fs::write(&p, "#!/bin/sh\n").unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o644)).unwrap();
        assert!(!is_executable(&p));
        std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    assert!(is_executable(&p));
    assert!(!is_executable(dir.path()), "a folder isn't a program");
    assert!(!is_executable(&dir.path().join("missing")));
}
