//! Saving the wizard's plan, in temporary folders with a service runner
//! that only records: never the real launchd, systemd, data folder, GPG
//! home or git config. The signing paths use throwaway GPG homes and are
//! skipped without gpg (unless `TELCHAR_REQUIRE_GPG=1`).

use super::super::signing::tests::{base, have_gpg, home, primary};
use super::*;
use serde_json::json;
use std::os::unix::fs::PermissionsExt;
use std::sync::Mutex;
use telchar_core::agent_service::{Cmd, Os};

#[derive(Default)]
pub(crate) struct Recorder {
    pub cmds: Mutex<Vec<String>>,
}

impl Runner for Recorder {
    fn run(&self, c: &Cmd) -> Result<String, String> {
        self.cmds.lock().unwrap().push(c.join(" "));
        Ok(String::new())
    }
}

pub(crate) struct World {
    pub _dir: tempfile::TempDir,
    pub base: PathBuf,
    pub root: PathBuf,
    pub home: PathBuf,
    pub repo: PathBuf,
    pub places: Places,
}

pub(crate) fn world() -> World {
    let dir = base();
    let b = dir.path().canonicalize().unwrap();
    let home = b.join("home");
    let repo = home.join("code/app");
    std::fs::create_dir_all(repo.join(".git")).unwrap();
    std::fs::write(home.join("k.txt"), "file-secret\n").unwrap();
    World {
        // Short, so the agents' GPG homes fit gpg's sockets.
        root: b.join("a"),
        places: Places {
            os: Os::here(),
            dir: b.join("services"),
            uid: 501,
        },
        home,
        repo,
        base: b,
        _dir: dir,
    }
}

pub(crate) fn user(w: &World) -> UserSetup {
    UserSetup {
        providers: serde_json::from_value(json!({
            "gateway": {"settings": {"baseURL": "http://127.0.0.1:9/v1"}}
        }))
        .unwrap(),
        mcp: serde_json::from_value(json!({
            "tok": {"type": "remote", "url": "https://example.invalid/mcp", "headers": {"A": "Bearer {env:TELCHAR_TEST_MCP_TOKEN}"}},
            "filed": {"type": "local", "command": ["x"], "environment": {"K": "{file:~/k.txt}"}},
            "plain": {"type": "local", "command": ["y"]}
        }))
        .unwrap(),
        homes: vec![w.home.clone()],
        ..Default::default()
    }
}

pub(crate) fn dirs(w: &World) -> UserDirs {
    UserDirs {
        data: w.base.clone(),
        state: w.base.join("state"),
        services: w.places.dir.clone(),
    }
}

pub(crate) fn answers(w: &World, name: &str) -> Answers {
    let mut a = Answers::new(name);
    a.repository = Some(w.repo.clone());
    a.provider = Some("gateway".into());
    a.model = Some("model".into());
    a.git.name = Some("Agent".into());
    a.git.email = Some("agent@example.invalid".into());
    a.path = Some("/usr/bin:/bin".into());
    a
}

pub(crate) async fn run(w: &World, r: &Recorder, gpg: Gpg, plan: &Plan) -> Result<Saved, String> {
    let said = Mutex::new(Vec::<String>::new());
    let env = |k: &str| match k {
        "TELCHAR_TEST_MCP_TOKEN" => Some("env-secret".to_string()),
        _ => None,
    };
    let pass = |_: &str| Ok("pw".to_string());
    let say = |m: &str| said.lock().unwrap().push(m.to_string());
    let ctx = Ctx {
        root: w.root.clone(),
        user: user(w),
        user_dirs: dirs(w),
        places: w.places.clone(),
        runner: r,
        cwd: w.base.clone(),
        user_gpg: gpg,
        terminal: false,
        env: &env,
        user_home: w.home.clone(),
        user_config_dir: w.home.join(".config/telchar"),
        passphrase: &pass,
        say: &say,
    };
    save(&ctx, plan).await
}

/// A made-up token of a real token's shape.
const TOKEN: &str = "sk-ant-oat01-AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA-BBBBBBAA";

fn no_gpg() -> Gpg {
    Gpg::new("/nonexistent/gpg", None)
}

fn mode(p: &Path) -> u32 {
    std::fs::symlink_metadata(p).unwrap().permissions().mode() & 0o777
}

/// Every file under `dir`, with its text.
fn all_files(dir: &Path) -> Vec<(PathBuf, String)> {
    let mut out = Vec::new();
    let mut stack = vec![dir.to_path_buf()];
    while let Some(d) = stack.pop() {
        for e in std::fs::read_dir(&d).unwrap().flatten() {
            let p = e.path();
            if e.file_type().unwrap().is_dir() {
                stack.push(p);
            } else {
                let t = String::from_utf8_lossy(&std::fs::read(&p).unwrap()).into_owned();
                out.push((p, t));
            }
        }
    }
    out
}

#[tokio::test(flavor = "multi_thread")]
async fn a_new_agent_is_saved_with_its_key_secrets_and_service() {
    let w = world();
    let r = Recorder::default();
    let mut a = answers(&w, "worker");
    a.mcp = vec!["tok".into(), "filed".into(), "plain".into()];
    a.mcp_secrets = vec!["tok".into(), "filed".into()];
    let plan = Plan {
        mode: Mode::New,
        answers: a,
        cred: Cred::Key(Secret("sk-test-SECRET-123".into())),
        sign: SignPlan::YouSign,
    };
    let s = run(&w, &r, no_gpg(), &plan).await.unwrap();
    let l = &s.layout;
    for f in [
        l.answers(),
        l.config_dir().join("telchar.json"),
        l.config_dir().join("AGENTS.md"),
        l.gitconfig(),
        l.log(),
    ] {
        assert!(f.is_file(), "{}", f.display());
        assert_eq!(mode(&f), 0o600, "{}", f.display());
    }
    // The key is in its auth store alone, owner-only.
    let auth = telchar_core::home::auth_file(&l.home());
    assert_eq!(mode(&auth), 0o600);
    let holders: Vec<PathBuf> = all_files(&l.dir())
        .into_iter()
        .filter(|(_, t)| t.contains("sk-test-SECRET-123"))
        .map(|(p, _)| p)
        .collect();
    assert_eq!(holders, vec![auth.clone()]);
    let entry = telchar_core::auth::entry_in(&auth, "gateway").unwrap();
    assert!(entry.to_string().contains("sk-test-SECRET-123"));
    // The MCP secrets chosen are copied, 0600, and its config reads them.
    let tok = l.secrets().join("mcp-tok-TELCHAR_TEST_MCP_TOKEN");
    assert_eq!(std::fs::read_to_string(&tok).unwrap(), "env-secret");
    assert_eq!(mode(&tok), 0o600);
    let filed = l.secrets().join("mcp-filed-k_txt");
    assert_eq!(std::fs::read_to_string(&filed).unwrap(), "file-secret");
    let cfg: serde_json::Value =
        serde_json::from_slice(&std::fs::read(l.config_dir().join("telchar.json")).unwrap())
            .unwrap();
    assert_eq!(
        cfg["mcp"]["servers"]["tok"]["headers"]["A"],
        format!("Bearer {{file:{}}}", tok.display())
    );
    assert_eq!(cfg["mcp"]["servers"]["plain"]["command"], json!(["y"]));
    // You sign: unsigned commits, and the rule.
    let git = std::fs::read_to_string(l.gitconfig()).unwrap();
    assert!(
        git.contains("gpgsign = false") && git.contains("gpgSign = false"),
        "{git}"
    );
    let md = std::fs::read_to_string(l.config_dir().join("AGENTS.md")).unwrap();
    assert!(md.contains("Commit unsigned"), "{md}");
    assert!(!l.gnupg().exists());
    // Its service, in the test's folder, through the recording runner.
    assert_eq!(s.service, w.places.file("worker"));
    let text = std::fs::read_to_string(&s.service).unwrap();
    assert!(text.contains(agents::CHILD_ARG) && text.contains("worker"));
    let cmds = r.cmds.lock().unwrap().clone();
    assert_eq!(
        cmds,
        w.places
            .install_cmds("worker")
            .iter()
            .map(|c| c.join(" "))
            .collect::<Vec<_>>()
    );
    // Saved again as new: refused.
    let e = run(&w, &r, no_gpg(), &plan).await.unwrap_err();
    assert!(e.contains("already an agent"), "{e}");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_bad_plan_writes_nothing() {
    let w = world();
    let r = Recorder::default();
    let plan = Plan {
        mode: Mode::New,
        answers: answers(&w, "worker"),
        cred: Cred::None,
        sign: SignPlan::YouSign,
    };
    // A secret file that can't be read.
    let mut p = plan.clone();
    p.answers.mcp = vec!["filed".into()];
    p.answers.mcp_secrets = vec!["filed".into()];
    std::fs::remove_file(w.home.join("k.txt")).unwrap();
    let e = run(&w, &r, no_gpg(), &p).await.unwrap_err();
    assert!(e.contains("k.txt"), "{e}");
    assert!(!w.root.exists(), "nothing written");
    // The home folder as its repository.
    let mut p = plan.clone();
    p.answers.repository = Some(w.home.clone());
    assert!(run(&w, &r, no_gpg(), &p).await.is_err());
    assert!(!w.root.exists());
    // Changing an agent that isn't there.
    let mut p = plan.clone();
    p.mode = Mode::Update;
    let e = run(&w, &r, no_gpg(), &p).await.unwrap_err();
    assert!(e.contains("no agent called"), "{e}");
    // Keeping a key it hasn't got.
    let mut p = plan.clone();
    p.sign = SignPlan::Keep;
    assert!(run(&w, &r, no_gpg(), &p).await.is_err());
    assert!(!w.root.exists());
    // A subkey with no gpg to make it: the staging home is cleared away.
    let mut p = plan.clone();
    p.answers = answers(&w, "wk");
    p.sign = SignPlan::Subkey {
        primary: "0123456789ABCDEF0123456789ABCDEF01234567".into(),
    };
    let e = run(&w, &r, no_gpg(), &p).await.unwrap_err();
    assert!(e.contains("/nonexistent/gpg"), "{e}");
    assert!(agents::list(&w.root).is_empty(), "no agent folder");
    assert!(
        std::fs::read_dir(&w.root).unwrap().next().is_none(),
        "nothing is left in the agents' folder"
    );
    assert!(r.cmds.lock().unwrap().is_empty(), "no service touched");
    // A name too long for gpg's sockets, with a key: refused first.
    let mut p = p.clone();
    p.answers = answers(&w, &"k".repeat(48));
    let runtime = Path::new(&format!("/run/user/{}", telchar_core::daemon::fs::euid())).is_dir();
    if !runtime {
        let e = run(&w, &r, no_gpg(), &p).await.unwrap_err();
        assert!(e.contains("too long for its sockets"), "{e}");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn changing_an_agent_restarts_its_service_and_keeps_its_sign_in() {
    let w = world();
    let r = Recorder::default();
    let plan = Plan {
        mode: Mode::New,
        answers: answers(&w, "worker"),
        cred: Cred::Token(Secret(TOKEN.into())),
        sign: SignPlan::YouSign,
    };
    let s = run(&w, &r, no_gpg(), &plan).await.unwrap();
    let auth = telchar_core::home::auth_file(&s.layout.home());
    let before = std::fs::read(&auth).unwrap();
    assert!(String::from_utf8_lossy(&before).contains(TOKEN));
    r.cmds.lock().unwrap().clear();
    let mut a = s.answers.clone();
    a.read_only = true;
    a.steps = Some(9);
    let plan = Plan {
        mode: Mode::Update,
        answers: a,
        cred: Cred::Keep,
        sign: SignPlan::YouSign,
    };
    run(&w, &r, no_gpg(), &plan).await.unwrap();
    assert!(agents::load(&w.root, "worker").unwrap().read_only);
    assert_eq!(std::fs::read(&auth).unwrap(), before, "its sign-in is kept");
    let cmds = r.cmds.lock().unwrap().clone();
    let mut want: Vec<String> = w
        .places
        .stop_cmds("worker")
        .iter()
        .map(|c| c.join(" "))
        .collect();
    want.extend(w.places.install_cmds("worker").iter().map(|c| c.join(" ")));
    assert_eq!(cmds, want);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_subkey_is_made_checked_and_moved_into_the_agents_home() {
    if !have_gpg() {
        return;
    }
    let w = world();
    let r = Recorder::default();
    let user_home = home(&w.base, "u");
    let fpr = primary(&user_home);
    let plan = Plan {
        mode: Mode::New,
        answers: answers(&w, "sg"),
        cred: Cred::None,
        sign: SignPlan::Subkey {
            primary: fpr.clone(),
        },
    };
    let s = run(&w, &r, user_home.gpg.clone(), &plan).await.unwrap();
    let Signing::Agent { subkey } = &s.answers.signing else {
        panic!("{:?}", s.answers.signing)
    };
    assert_eq!(
        agents::load(&w.root, "sg").unwrap().signing,
        s.answers.signing
    );
    // Its GPG home: 0700, the subkey's secret alone, no passphrase, and
    // never a pinentry.
    let g = s.layout.gnupg();
    assert_eq!(mode(&g), 0o700);
    let agent = Gpg::new("gpg", Some(g.clone()));
    let keys = agent.secret_keys().unwrap();
    assert!(keys.iter().any(|k| !k.sub && !k.secret && k.fpr == fpr));
    let secret: Vec<&String> = keys.iter().filter(|k| k.secret).map(|k| &k.fpr).collect();
    assert_eq!(secret, vec![subkey]);
    assert!(agent.signs_unattended(subkey));
    assert!(std::fs::read_to_string(g.join("gpg.conf"))
        .unwrap()
        .contains("pinentry-mode error"));
    let git = std::fs::read_to_string(s.layout.gitconfig()).unwrap();
    assert!(
        git.contains(&format!("signingkey = \"{subkey}!\"")),
        "{git}"
    );
    assert!(git.contains("gpgsign = true") && git.contains("gpgSign = true"));
    assert!(s
        .notes
        .iter()
        .any(|n| n.contains(&format!("gpg --armor --export {fpr}"))));
    // Nothing staged is left beside the agents.
    let left: Vec<String> = std::fs::read_dir(&w.root)
        .unwrap()
        .flatten()
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .collect();
    assert_eq!(left, vec!["sg".to_string()]);
    agent.kill_agent();

    // Back to "you sign": its key goes.
    let plan = Plan {
        mode: Mode::Update,
        answers: s.answers.clone(),
        cred: Cred::Keep,
        sign: SignPlan::YouSign,
    };
    let s = run(&w, &r, no_gpg(), &plan).await.unwrap();
    assert!(!s.layout.gnupg().exists());
    assert!(!s.answers.has_key());
    let git = std::fs::read_to_string(s.layout.gitconfig()).unwrap();
    assert!(git.contains("gpgsign = false"), "{git}");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_key_file_is_imported_and_removed_only_when_asked() {
    if !have_gpg() {
        return;
    }
    let w = world();
    let r = Recorder::default();
    let user_home = home(&w.base, "u");
    let fpr = primary(&user_home);
    let sub = user_home.gpg.add_signing_subkey(&fpr, false).unwrap();
    let out = user_home
        .gpg
        .cmd()
        .args(&user_home.gpg.unlock)
        .args([
            "--batch",
            "--armor",
            "--export-secret-subkeys",
            &format!("{sub}!"),
        ])
        .stdin(std::process::Stdio::null())
        .output()
        .unwrap();
    let file = w.base.join("key.asc");
    for (name, delete) in [("kp", false), ("rm", true)] {
        std::fs::write(&file, &out.stdout).unwrap();
        let plan = Plan {
            mode: Mode::New,
            answers: answers(&w, name),
            cred: Cred::None,
            sign: SignPlan::Import {
                file: file.clone(),
                delete,
            },
        };
        let s = run(&w, &r, Gpg::new("gpg", Some(w.base.join("none"))), &plan)
            .await
            .unwrap();
        assert_eq!(
            s.answers.signing,
            Signing::Agent {
                subkey: sub.clone()
            }
        );
        Gpg::new("gpg", Some(s.layout.gnupg())).kill_agent();
        assert_eq!(file.exists(), !delete, "{name}");
    }
    // A wrong file: refused, and no agent.
    let wrong = w.base.join("wrong.asc");
    std::fs::write(&wrong, "not a key").unwrap();
    let plan = Plan {
        mode: Mode::New,
        answers: answers(&w, "wr"),
        cred: Cred::None,
        sign: SignPlan::Import {
            file: wrong.clone(),
            delete: true,
        },
    };
    assert!(
        run(&w, &r, Gpg::new("gpg", Some(w.base.join("none"))), &plan)
            .await
            .is_err()
    );
    assert!(!agents::list(&w.root).contains(&"wr".to_string()));
    assert!(wrong.exists(), "a refused file is never removed");
}

#[test]
fn a_gpg_home_too_deep_for_its_sockets_is_caught() {
    assert!(gpg_home_fits(Path::new("/h/a/x/home/.gnupg")));
    let deep = PathBuf::from(format!("/{}/home/.gnupg", "d".repeat(100)));
    let runtime = Path::new(&format!("/run/user/{}", telchar_core::daemon::fs::euid())).is_dir();
    assert_eq!(gpg_home_fits(&deep), runtime);
}

#[test]
fn the_files_listed_for_review_follow_the_plan() {
    let w = world();
    let l = Layout::new(&w.root, "x").unwrap();
    let mut a = answers(&w, "x");
    a.mcp = vec!["tok".into()];
    a.mcp_secrets = vec!["tok".into()];
    let plan = Plan {
        mode: Mode::New,
        answers: a,
        cred: Cred::Key(Secret("the-key".into())),
        sign: SignPlan::Subkey {
            primary: "0123456789ABCDEF".into(),
        },
    };
    let f = files(&plan, &l, &w.places).join("\n");
    assert!(f.contains("agent.json") && f.contains("telchar.json") && f.contains("AGENTS.md"));
    assert!(f.contains("auth.json") && f.contains("mcp-tok-") && f.contains(".gnupg"));
    assert!(f.contains(&w.places.file("x").display().to_string()));
    assert!(!f.contains("the-key"));
    assert!(!plan.cred.describe().contains("the-key"));
    assert!(!format!("{plan:?}").contains("the-key"), "never in Debug");
    let plan = Plan {
        cred: Cred::Keep,
        sign: SignPlan::YouSign,
        ..plan
    };
    let f = files(&plan, &l, &w.places).join("\n");
    assert!(!f.contains("auth.json") && !f.contains(".gnupg"));
}

#[test]
fn the_log_tail_is_its_last_lines_without_control_characters() {
    let w = world();
    let p = w.base.join("agent.log");
    let text: String = (0..100).map(|i| format!("line {i}\x1b[31m\n")).collect();
    std::fs::write(&p, text).unwrap();
    assert_eq!(log_tail(&p, 3), "line 97[31m\nline 98[31m\nline 99[31m");
    assert_eq!(log_tail(&w.base.join("missing"), 3), "");
}
