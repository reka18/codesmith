//! Headless agents ([D101](../../../DECISIONLOG.md#d101)): the folder each
//! one lives in, its saved answers (`agent.json`), the files generated from
//! them, and how `telchar __agent NAME` runs it.
//!
//! An agent's folder is `agents/NAME` in the user's data folder:
//!
//! - `agent.json`: the answers the wizard saved ([`Answers`]);
//! - `home/`: the agent's `HOME`. Its Telchar config
//!   (`home/.config/telchar/telchar.json` and `AGENTS.md`), its git config
//!   (`home/.gitconfig`), its saved keys and sessions, and its GPG home
//!   (`home/.gnupg`) when it has a key;
//! - `secrets/`: keys kept for it;
//! - `workspace/`: where it works when it has no repository;
//! - `worktrees/`: one git worktree of the repository per task;
//! - `agent.log`: its login service's output.
//!
//! Every folder is 0700 and every file 0600, and nothing is written through
//! a symlink: each folder is checked to be a real folder of this user's,
//! and files are replaced by renaming a new file over them.
//!
//! The settings are applied when the answers are saved ([`save`]), by
//! generating the agent's own config, `AGENTS.md` and git config, so
//! `telchar __agent` only sets the environment ([`launch`]) and runs.
//!
//! No agent may change any of it, the agent itself included: the folder
//! (but each agent's `workspace` and `worktrees`, where it works) and the
//! login services are among [`crate::host::protected_paths`].

use serde::{Deserialize, Serialize};
use serde_json::{json, Map, Value};
use std::collections::BTreeMap;
use std::path::{Component, Path, PathBuf};

/// The hidden subcommand the login service runs: `telchar __agent NAME`.
pub const CHILD_ARG: &str = "__agent";
/// The saved answers' file in an agent's folder.
pub const FILE: &str = "agent.json";
/// The answers' format.
pub const VERSION: u32 = 1;

/// Set by `telchar __agent` for the agent's own Telchar, whose `HOME` is
/// the agent's: the user's data folder, where `agents/` and the hosting
/// settings are, so they stay protected from the agent.
pub const USER_DATA_VAR: &str = "TELCHAR_USER_DATA_DIR";
/// The same for the user's state folder (the host's list).
pub const USER_STATE_VAR: &str = "TELCHAR_USER_STATE_DIR";
/// The same for the folder the login services are in.
pub const USER_SERVICE_VAR: &str = "TELCHAR_USER_SERVICE_DIR";
/// Set by `telchar __agent` to the agent's name.
pub const NAME_VAR: &str = "TELCHAR_AGENT";

/// The environment `telchar __agent` removes, besides what it sets: the
/// agent never joins tailbus, and finds its config, data and database
/// under its own `HOME`.
pub const REMOVED_VARS: &[&str] = &[
    "TAILBUS_AGENT",
    "TELCHAR_RELAY_HOME",
    "TELCHAR_CONFIG_DIR",
    "TELCHAR_DB",
    "XDG_CONFIG_HOME",
    "XDG_DATA_HOME",
    "XDG_STATE_HOME",
    "XDG_CACHE_HOME",
];

/// `var` as an absolute folder without `..`, when set.
fn env_dir(var: &str) -> Option<PathBuf> {
    let v = std::env::var_os(var).filter(|v| !v.is_empty())?;
    let p = PathBuf::from(v);
    (p.is_absolute() && !p.components().any(|c| c == Component::ParentDir)).then_some(p)
}

/// The user's data folder: [`USER_DATA_VAR`] in an agent's own Telchar,
/// else [`crate::paths::data_dir`].
pub fn user_data_dir() -> PathBuf {
    env_dir(USER_DATA_VAR).unwrap_or_else(crate::paths::data_dir)
}

/// The user's state folder: [`USER_STATE_VAR`] in an agent's own Telchar,
/// else [`crate::paths::state_dir`].
pub fn user_state_dir() -> PathBuf {
    env_dir(USER_STATE_VAR).unwrap_or_else(crate::paths::state_dir)
}

/// The folder every agent's folder is in: `agents/` in the user's data
/// folder.
pub fn root() -> PathBuf {
    user_data_dir().join("agents")
}

/// Whether `name` can name an agent: its name on the local bus, so the
/// bus's rule (lowercase letters, digits and single `-`, starting with a
/// letter, at most 48 characters).
pub fn valid_name(name: &str) -> bool {
    crate::bus::protocol::valid_name(name)
}

/// Where one agent's things are.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Layout {
    pub root: PathBuf,
    pub name: String,
}

impl Layout {
    /// Agent `name`'s folder in `root`; `Err` for a name that can't be one.
    pub fn new(root: &Path, name: &str) -> Result<Layout, String> {
        if !valid_name(name) {
            return Err(format!(
                "{name:?} can't name an agent: use lowercase letters, digits and single dashes, starting with a letter (at most {} characters)",
                crate::bus::protocol::MAX_NAME
            ));
        }
        Ok(Layout {
            root: root.to_path_buf(),
            name: name.to_string(),
        })
    }

    pub fn dir(&self) -> PathBuf {
        self.root.join(&self.name)
    }
    pub fn answers(&self) -> PathBuf {
        self.dir().join(FILE)
    }
    pub fn home(&self) -> PathBuf {
        self.dir().join("home")
    }
    pub fn workspace(&self) -> PathBuf {
        self.dir().join("workspace")
    }
    pub fn secrets(&self) -> PathBuf {
        self.dir().join("secrets")
    }
    pub fn worktrees(&self) -> PathBuf {
        self.dir().join("worktrees")
    }
    pub fn log(&self) -> PathBuf {
        self.dir().join("agent.log")
    }
    /// The agent's GPG home, when it has a key.
    pub fn gnupg(&self) -> PathBuf {
        self.home().join(".gnupg")
    }
    /// The agent's Telchar config folder.
    pub fn config_dir(&self) -> PathBuf {
        self.home().join(".config").join("telchar")
    }
    pub fn gitconfig(&self) -> PathBuf {
        self.home().join(".gitconfig")
    }
    /// Where the agent's session runs: the folder of its worktrees when it
    /// has a repository, else its workspace.
    pub fn working_folder(&self, a: &Answers) -> PathBuf {
        if a.repository.is_some() {
            self.worktrees()
        } else {
            self.workspace()
        }
    }
}

/// What the agent does with a permission request no rule decides.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Asks {
    /// Ask the session that sent the request (refused when nobody can be
    /// asked).
    #[default]
    Sender,
    /// Approve what no rule denies (`--auto`).
    Auto,
}

/// Whose tools Claude Code runs on the `claude-agent` provider (D96).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ClaudeTools {
    Claude,
    Telchar,
}

/// A path or command the agent must never touch: a `deny` rule.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Deny {
    pub action: String,
    pub resource: String,
}

/// The agent's git identity.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Git {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub email: Option<String>,
    /// Commits carry a `Signed-off-by` line (`git commit -s`).
    #[serde(default)]
    pub signoff: bool,
}

/// Who signs the agent's work as the user, for `telchar headless sign`.
/// Empty fields fall back to the user's own git config.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Profile {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub email: Option<String>,
    /// The signing key (`user.signingkey`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub key: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub gnupghome: Option<String>,
    /// `gpg.program`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub program: Option<String>,
}

/// How the agent's commits are signed.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "by", rename_all = "lowercase")]
pub enum Signing {
    /// The default: the agent commits unsigned, and the user signs its
    /// work as `profile`.
    User {
        #[serde(default)]
        profile: Profile,
    },
    /// The agent signs with a key in its own GPG home: this subkey's
    /// fingerprint.
    Agent { subkey: String },
}

impl Default for Signing {
    fn default() -> Self {
        Signing::User {
            profile: Profile::default(),
        }
    }
}

fn version() -> u32 {
    VERSION
}

/// An agent's saved answers (`agent.json`). Everything but the name is
/// optional, with Telchar's defaults. Fields this Telchar doesn't know
/// (from a newer one) are kept as they are when the answers are saved
/// again.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Answers {
    #[serde(default = "version")]
    pub version: u32,
    pub name: String,
    /// The repository it works in (in worktrees of it); none: its
    /// workspace.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub repository: Option<PathBuf>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub provider: Option<String>,
    /// The provider's URL, for one with no default host (Bifrost's
    /// gateway): `providers.PROVIDER.settings.baseURL` in its config.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub base_url: Option<String>,
    /// The model's id at the provider.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub effort: Option<String>,
    /// The agent it runs as (build, plan, review, or one of the user's).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent: Option<String>,
    /// `--read-only` (D97).
    #[serde(default)]
    pub read_only: bool,
    /// On `claude-agent`: Claude Code's own tools or Telchar's (D96).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub claude_tools: Option<ClaudeTools>,
    #[serde(default)]
    pub asks: Asks,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub deny: Vec<Deny>,
    /// The step limit of the agent it runs as.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub steps: Option<u32>,
    /// The web search mode (`websearch.mode`), or `off`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub websearch: Option<String>,
    /// More folders its commands may write (`sandbox.write`).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub sandbox_write: Vec<String>,
    /// The user's MCP servers it gets, by name.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub mcp: Vec<String>,
    /// The MCP servers whose secrets were copied into its `secrets`
    /// folder: their `{env:…}` and `{file:…}` read the copies
    /// ([`secret_refs`]). The others' are left as written.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub mcp_secrets: Vec<String>,
    /// Skill folders or catalog URLs it gets (`skills`).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub skills: Vec<String>,
    #[serde(default)]
    pub git: Git,
    #[serde(default)]
    pub signing: Signing,
    /// The `PATH` of the terminal it was set up from.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub path: Option<String>,
    /// Answers a newer Telchar saved, kept as they are.
    #[serde(flatten)]
    pub extra: BTreeMap<String, Value>,
}

impl Answers {
    /// An agent called `name` with every default.
    pub fn new(name: &str) -> Answers {
        Answers {
            version: VERSION,
            name: name.into(),
            repository: None,
            provider: None,
            base_url: None,
            model: None,
            effort: None,
            agent: None,
            read_only: false,
            claude_tools: None,
            asks: Asks::default(),
            deny: Vec::new(),
            steps: None,
            websearch: None,
            sandbox_write: Vec::new(),
            mcp: Vec::new(),
            mcp_secrets: Vec::new(),
            skills: Vec::new(),
            git: Git::default(),
            signing: Signing::default(),
            path: None,
            extra: BTreeMap::new(),
        }
    }

    /// The model as `provider/model#effort`, when one is chosen.
    pub fn model_spec(&self) -> Option<String> {
        let model = self.model.as_deref()?;
        let mut s = match &self.provider {
            Some(p) => format!("{p}/{model}"),
            None => model.to_string(),
        };
        if let Some(e) = &self.effort {
            s.push('#');
            s.push_str(e);
        }
        Some(s)
    }

    /// Whether the agent signs with a key of its own.
    pub fn has_key(&self) -> bool {
        matches!(self.signing, Signing::Agent { .. })
    }

    /// Whether these answers can be saved, with `homes` the home folders a
    /// repository may not be (see [`crate::folder::homes`]) and `root`
    /// the agents' folder. `Err` says what's wrong.
    pub fn check(&self, root: &Path, homes: &[PathBuf]) -> Result<(), String> {
        Layout::new(root, &self.name)?;
        if self.version > VERSION {
            return Err(format!(
                "{} was saved by a newer Telchar (format {}); upgrade Telchar to change it",
                self.name, self.version
            ));
        }
        if let Some(r) = &self.repository {
            check_repository(r, root, homes)?;
        }
        for (what, v) in [
            ("provider", &self.provider),
            ("model", &self.model),
            ("effort", &self.effort),
            ("agent", &self.agent),
            ("web search mode", &self.websearch),
        ] {
            if let Some(v) = v {
                if v.is_empty() || v.chars().any(|c| c.is_whitespace() || c.is_control()) {
                    return Err(format!("the {what} {v:?} has blanks or control characters"));
                }
            }
        }
        if self.provider.as_deref().is_some_and(|p| p.contains('/')) {
            return Err("the provider can't have a /".into());
        }
        if self
            .effort
            .as_deref()
            .is_some_and(|e| e.contains(['/', '#']))
        {
            return Err("the effort can't have a / or #".into());
        }
        if self.effort.is_some() && self.model.is_none() {
            return Err("an effort needs a model".into());
        }
        if self.steps == Some(0) {
            return Err("the step limit must be at least 1".into());
        }
        for d in &self.deny {
            if d.action.trim().is_empty() || d.resource.trim().is_empty() {
                return Err("a deny rule needs an action and a resource".into());
            }
            line("a deny rule", &d.action)?;
            line("a deny rule", &d.resource)?;
        }
        for w in &self.sandbox_write {
            line("a sandbox write folder", w)?;
            if !(w.starts_with('/') || w.starts_with("~/")) {
                return Err(format!(
                    "the sandbox write folder {w:?} must be absolute or start with ~/"
                ));
            }
        }
        for m in &self.mcp {
            line("an MCP server name", m)?;
        }
        for m in &self.mcp_secrets {
            if !self.mcp.contains(m) {
                return Err(format!(
                    "the secrets of {m:?} are copied, but it isn't among its MCP servers"
                ));
            }
        }
        if let Some(u) = &self.base_url {
            line("the provider's URL", u)?;
            if !(u.starts_with("http://") || u.starts_with("https://"))
                || u.contains(char::is_whitespace)
            {
                return Err(format!("the provider's URL {u:?} isn't an http(s) URL"));
            }
            if self.provider.is_none() {
                return Err("a provider URL needs a provider".into());
            }
        }
        for s in &self.skills {
            line("a skill", s)?;
        }
        for v in [&self.git.name, &self.git.email].into_iter().flatten() {
            line("the git identity", v)?;
        }
        match &self.signing {
            Signing::User { profile } => {
                for v in [
                    &profile.name,
                    &profile.email,
                    &profile.key,
                    &profile.gnupghome,
                    &profile.program,
                ]
                .into_iter()
                .flatten()
                {
                    line("the signing profile", v)?;
                }
            }
            Signing::Agent { subkey } => {
                let hex = subkey.trim_end_matches('!');
                if !(16..=40).contains(&hex.len()) || !hex.chars().all(|c| c.is_ascii_hexdigit()) {
                    return Err(format!(
                        "{subkey:?} isn't a key fingerprint (16 to 40 hex digits)"
                    ));
                }
            }
        }
        if let Some(p) = &self.path {
            line("the PATH", p)?;
        }
        Ok(())
    }
}

/// `Err` when `v` has a line break or another control character.
fn line(what: &str, v: &str) -> Result<(), String> {
    if v.chars().any(char::is_control) {
        Err(format!("{what} has a line break or control character"))
    } else {
        Ok(())
    }
}

/// Whether `repo` can be an agent's repository: an existing git
/// repository, by its real path neither `/` nor a home folder (as
/// `telchar run` refuses them), nor in the agents' folder.
pub fn check_repository(repo: &Path, root: &Path, homes: &[PathBuf]) -> Result<(), String> {
    if !repo.is_absolute() {
        return Err(format!(
            "the repository {} must be absolute",
            repo.display()
        ));
    }
    let real = repo
        .canonicalize()
        .map_err(|e| format!("the repository {}: {e}", repo.display()))?;
    let homes_real: Vec<PathBuf> = homes
        .iter()
        .flat_map(|h| [h.clone(), h.canonicalize().unwrap_or_else(|_| h.clone())])
        .collect();
    for p in [repo, real.as_path()] {
        if p.parent().is_none() {
            return Err("an agent can't work in /: pick a repository".into());
        }
        if homes_real.iter().any(|h| h == p) {
            return Err(format!(
                "an agent can't work in your home folder ({}): pick a repository",
                p.display()
            ));
        }
    }
    let root_real = root.canonicalize().unwrap_or_else(|_| root.to_path_buf());
    if real.starts_with(&root_real) || repo.starts_with(root) {
        return Err("an agent's repository can't be in the agents' folder".into());
    }
    if !real.is_dir() {
        return Err(format!("{} isn't a folder", repo.display()));
    }
    if std::fs::symlink_metadata(real.join(".git")).is_err() {
        return Err(format!("{} isn't a git repository", repo.display()));
    }
    Ok(())
}

/// What a user has that an agent may be given a copy of: their provider,
/// MCP server and agent definitions and skills (from their own
/// `telchar.json`, and agents from its folder's Markdown files), and their
/// home folders (which can't be a repository).
#[derive(Debug, Clone, Default)]
pub struct UserSetup {
    pub providers: Map<String, Value>,
    pub mcp: Map<String, Value>,
    /// Agent definitions by id; the chosen one is copied.
    pub agents: Map<String, Value>,
    /// The user's own `skills` entries, to pick from.
    pub skills: Vec<String>,
    pub homes: Vec<PathBuf>,
}

impl UserSetup {
    /// From the user's own global config file's text (JSON(C), in folder
    /// `base`). `{env:…}` and `{file:…}` are kept as written: no secret is
    /// copied.
    pub fn from_config_text(text: &str, base: &Path, homes: Vec<PathBuf>) -> UserSetup {
        let v: Value = crate::config::parse_as(text, base, crate::config::Fill::Literal)
            .unwrap_or(Value::Null);
        let obj = |v: &Value| v.as_object().cloned().unwrap_or_default();
        let mut agents = obj(&crate::agent::documents(base)["agents"]);
        for (k, def) in obj(&v["agents"]) {
            agents.insert(k, def);
        }
        UserSetup {
            providers: obj(&v["providers"]),
            mcp: obj(&v["mcp"]["servers"]),
            agents,
            skills: v["skills"]
                .as_array()
                .map(|a| {
                    a.iter()
                        .filter_map(|s| s.as_str().map(str::to_string))
                        .collect()
                })
                .unwrap_or_default(),
            homes,
        }
    }
}

/// Where an MCP server's secret comes from, as its definition writes it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SecretSource {
    /// `{env:VAR}`: the variable, in the user's environment.
    Env(String),
    /// `{file:PATH}`: the file (`~/` is the user's home; relative to the
    /// user's config folder otherwise).
    File(String),
}

/// One secret an MCP server's definition reads, and the file in the
/// agent's `secrets` folder a copy of it goes in.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SecretRef {
    /// As written: `{env:VAR}` or `{file:PATH}`.
    pub placeholder: String,
    pub source: SecretSource,
    /// The copy's file name in `secrets/`.
    pub file: String,
}

/// The secrets MCP server `server`'s definition `def` reads, each once, in
/// the order written.
pub fn secret_refs(server: &str, def: &Value) -> Vec<SecretRef> {
    let text = def.to_string();
    let re = regex::Regex::new(r"\{(env|file):([^}]+)\}").unwrap();
    let mut out: Vec<SecretRef> = Vec::new();
    let safe = |s: &str| -> String {
        s.chars()
            .map(|c| {
                if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                    c
                } else {
                    '_'
                }
            })
            .collect()
    };
    for c in re.captures_iter(&text) {
        let placeholder = c[0].to_string();
        if out.iter().any(|r| r.placeholder == placeholder) {
            continue;
        }
        let (source, file) = if &c[1] == "env" {
            let var = c[2].to_string();
            let file = format!("mcp-{}-{}", safe(server), safe(&var));
            (SecretSource::Env(var), file)
        } else {
            let raw = c[2].to_string();
            let base = Path::new(&raw)
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_else(|| "file".into());
            let mut file = format!("mcp-{}-{}", safe(server), safe(&base));
            let mut n = 2;
            while out.iter().any(|r| r.file == file) {
                file = format!("mcp-{}-{}-{n}", safe(server), safe(&base));
                n += 1;
            }
            (SecretSource::File(raw), file)
        };
        out.push(SecretRef {
            placeholder,
            source,
            file,
        });
    }
    out
}

/// `def` with every secret it reads replaced by a `{file:…}` of its copy in
/// `secrets` ([`secret_refs`]).
pub fn with_copied_secrets(server: &str, def: &Value, secrets: &Path) -> Value {
    let mut text = def.to_string();
    for r in secret_refs(server, def) {
        let to = format!("{{file:{}}}", secrets.join(&r.file).display());
        // The placeholder sits inside a JSON string, so the path is escaped
        // as one.
        let to = serde_json::to_string(&to).unwrap();
        text = text.replace(&r.placeholder, &to[1..to.len() - 1]);
    }
    serde_json::from_str(&text).unwrap_or_else(|_| def.clone())
}

/// The agent's own `telchar.json`, from its answers and the user's setup:
/// the chosen provider's and MCP servers' definitions are copied in.
pub fn config_json(a: &Answers, layout: &Layout, user: &UserSetup) -> Value {
    let mut c = Map::new();
    c.insert(
        "$comment".into(),
        json!(format!(
            "Written by telchar headless for the agent {} from its agent.json; changes here are replaced when it's saved again.",
            a.name
        )),
    );
    if let Some(m) = a.model_spec() {
        c.insert("model".into(), json!(m));
    }
    if let Some(ag) = &a.agent {
        c.insert("default_agent".into(), json!(ag));
    }
    // On the local bus only, never on tailbus; no folder warning for its
    // own folders.
    c.insert("bus".into(), json!(true));
    c.insert("tailbus".into(), json!(false));
    c.insert("repo_warning".into(), json!(false));
    let mut providers = Map::new();
    if let Some(p) = &a.provider {
        if let Some(def) = user.providers.get(p) {
            providers.insert(p.clone(), def.clone());
        }
        if let Some(url) = &a.base_url {
            let entry = providers.entry(p.clone()).or_insert_with(|| json!({}));
            if !entry.is_object() {
                *entry = json!({});
            }
            let settings = entry
                .as_object_mut()
                .unwrap()
                .entry("settings".to_string())
                .or_insert_with(|| json!({}));
            if !settings.is_object() {
                *settings = json!({});
            }
            settings
                .as_object_mut()
                .unwrap()
                .insert("baseURL".into(), json!(url));
        }
    }
    if let Some(t) = a.claude_tools {
        let entry = providers
            .entry("claude-agent".to_string())
            .or_insert_with(|| json!({}));
        if !entry.is_object() {
            *entry = json!({});
        }
        let settings = entry
            .as_object_mut()
            .unwrap()
            .entry("settings".to_string())
            .or_insert_with(|| json!({}));
        if !settings.is_object() {
            *settings = json!({});
        }
        settings.as_object_mut().unwrap().insert(
            "tools".into(),
            json!(match t {
                ClaudeTools::Claude => "claude",
                ClaudeTools::Telchar => "telchar",
            }),
        );
    }
    if !providers.is_empty() {
        c.insert("providers".into(), Value::Object(providers));
    }
    if !a.deny.is_empty() {
        c.insert(
            "permissions".into(),
            Value::Array(
                a.deny
                    .iter()
                    .map(|d| json!({"action": d.action, "resource": d.resource, "effect": "deny"}))
                    .collect(),
            ),
        );
    }
    // The user's own agent it runs as is copied in; a built-in one needs
    // nothing.
    let mut agents = Map::new();
    if let Some(ag) = &a.agent {
        if !crate::agent::BUILTIN.contains(&ag.as_str()) {
            if let Some(def) = user.agents.get(ag).filter(|d| d.is_object()) {
                agents.insert(ag.clone(), def.clone());
            }
        }
    }
    if let Some(n) = a.steps {
        let agent = a.agent.clone().unwrap_or_else(|| "build".into());
        let entry = agents.entry(agent).or_insert_with(|| json!({}));
        if let Some(o) = entry.as_object_mut() {
            o.insert("steps".into(), json!(n));
        }
    }
    if !agents.is_empty() {
        c.insert("agents".into(), Value::Object(agents));
    }
    if let Some(w) = &a.websearch {
        c.insert("websearch".into(), json!({"mode": w}));
    }
    // Commits in a worktree write the repository's git folder, outside
    // the worktree.
    let mut write = a.sandbox_write.clone();
    if let Some(r) = &a.repository {
        let git = r.join(".git").display().to_string();
        if !write.contains(&git) {
            write.push(git);
        }
    }
    if !write.is_empty() {
        c.insert("sandbox".into(), json!({"write": write}));
    }
    let servers: Map<String, Value> = a
        .mcp
        .iter()
        .filter_map(|n| {
            user.mcp.get(n).map(|d| {
                let d = if a.mcp_secrets.contains(n) {
                    with_copied_secrets(n, d, &layout.secrets())
                } else {
                    d.clone()
                };
                (n.clone(), d)
            })
        })
        .collect();
    if !servers.is_empty() {
        c.insert("mcp".into(), json!({"servers": servers}));
    }
    if !a.skills.is_empty() {
        c.insert("skills".into(), json!(a.skills));
    }
    Value::Object(c)
}

/// The agent's own `AGENTS.md`: how it works in worktrees, how it commits
/// and signs.
pub fn agents_md(a: &Answers, layout: &Layout) -> String {
    let mut out = format!(
        "# Headless agent {}\n\nWritten by `telchar headless` from this agent's answers; changes here are replaced when they're saved again.\n\nYou are a headless agent: you take requests from the user's own Telchar sessions on this machine, over the local bus. Answer each request with what you did, what you didn't and why.\n",
        a.name
    );
    match &a.repository {
        Some(r) => out.push_str(&format!(
            "\n## Where you work\n\n- The repository is `{repo}`. Never change its own checkout there.\n- For each task, make a git worktree on a new branch, in this folder:\n  `git -C {repo} worktree add {wt}/TASK -b {name}/TASK`\n  and work only in that worktree.\n- Name the branch in your answer.\n",
            repo = r.display(),
            wt = layout.worktrees().display(),
            name = a.name,
        )),
        None => out.push_str(&format!(
            "\n## Where you work\n\nYou work in `{}`.\n",
            layout.workspace().display()
        )),
    }
    out.push_str("\n## Commits\n\n");
    if a.git.signoff {
        out.push_str("- Sign off every commit: `git commit -s`.\n");
    }
    match &a.signing {
        Signing::User { .. } => out.push_str(
            "- Commit unsigned: your git config sets `commit.gpgsign false`, and the user signs your work afterwards. Don't try to sign.\n- Commit on your task's branch, never push it, and name the branch in your answer.\n",
        ),
        Signing::Agent { .. } => out.push_str(
            "- Your commits and tags are signed with your own key, as your git config sets. If signing fails, stop and say what failed.\n- Never push unless the request asks you to.\n",
        ),
    }
    out
}

/// `v` as a git config value: quoted, `\` and `"` escaped.
fn git_value(v: &str) -> String {
    format!("\"{}\"", v.replace('\\', "\\\\").replace('"', "\\\""))
}

/// The agent's own git config: its identity and how it signs.
pub fn gitconfig(a: &Answers) -> String {
    let mut out = String::from("# Written by telchar headless from this agent's answers.\n");
    let mut user = Vec::new();
    if let Some(n) = &a.git.name {
        user.push(format!("\tname = {}\n", git_value(n)));
    }
    if let Some(e) = &a.git.email {
        user.push(format!("\temail = {}\n", git_value(e)));
    }
    if let Signing::Agent { subkey } = &a.signing {
        let k = subkey.trim_end_matches('!');
        user.push(format!("\tsigningkey = {}\n", git_value(&format!("{k}!"))));
    }
    if !user.is_empty() {
        out.push_str("[user]\n");
        out.extend(user);
    }
    let sign = if a.has_key() { "true" } else { "false" };
    out.push_str(&format!(
        "[commit]\n\tgpgsign = {sign}\n[tag]\n\tgpgSign = {sign}\n"
    ));
    out
}

/// Whether to make a new agent or change an existing one.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    New,
    Update,
}

/// Make `dir` a private (0700) folder of this user's that isn't a
/// symlink, creating it; its parent must exist.
#[cfg(unix)]
fn private_folder(dir: &Path) -> Result<(), String> {
    crate::daemon::fs::secure_dir(dir).map_err(|e| format!("{}: {e}", dir.display()))
}

#[cfg(not(unix))]
fn private_folder(dir: &Path) -> Result<(), String> {
    std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))
}

/// Replace `path` with `bytes` (0600), never through a symlink: a new file
/// renamed over it.
fn write_file(path: &Path, bytes: &[u8]) -> Result<(), String> {
    if std::fs::symlink_metadata(path).is_ok_and(|m| m.is_dir()) {
        return Err(format!("{} is a folder", path.display()));
    }
    crate::paths::write_private(path, bytes).map_err(|e| format!("{}: {e}", path.display()))
}

/// Make `path` an empty 0600 file if it isn't there; refuse a symlink or
/// anything but a file.
fn touch_private(path: &Path) -> Result<(), String> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        std::fs::OpenOptions::new()
            .append(true)
            .create(true)
            .mode(0o600)
            .custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC)
            .open(path)
            .map_err(|e| format!("{}: {e}", path.display()))?;
        let m = std::fs::symlink_metadata(path).map_err(|e| e.to_string())?;
        if !m.is_file() {
            return Err(format!("{} isn't a file", path.display()));
        }
        crate::paths::tighten(path).map_err(|e| e.to_string())
    }
    #[cfg(not(unix))]
    {
        std::fs::OpenOptions::new()
            .append(true)
            .create(true)
            .open(path)
            .map(|_| ())
            .map_err(|e| format!("{}: {e}", path.display()))
    }
}

/// The names of the agents in `root`, sorted.
pub fn list(root: &Path) -> Vec<String> {
    let Ok(rd) = std::fs::read_dir(root) else {
        return Vec::new();
    };
    let mut out: Vec<String> = rd
        .filter_map(|e| e.ok())
        .filter(|e| e.file_type().is_ok_and(|t| t.is_dir()))
        .filter_map(|e| e.file_name().into_string().ok())
        .filter(|n| valid_name(n))
        .collect();
    out.sort();
    out
}

/// Save `a` in `root` (new, or changing an existing agent), with its
/// folders, log and generated files, and the answers last. Nothing is
/// written when the answers can't be saved.
pub fn save(root: &Path, a: &Answers, mode: Mode, user: &UserSetup) -> Result<Layout, String> {
    a.check(root, &user.homes)?;
    let layout = Layout::new(root, &a.name)?;
    let text = gitconfig(a);
    let md = agents_md(a, &layout);
    let cfg =
        serde_json::to_vec_pretty(&config_json(a, &layout, user)).map_err(|e| e.to_string())?;
    let answers = serde_json::to_vec_pretty(a).map_err(|e| e.to_string())?;
    if let Some(parent) = root.parent() {
        std::fs::create_dir_all(parent).map_err(|e| format!("{}: {e}", parent.display()))?;
    }
    private_folder(root)?;
    let dir = layout.dir();
    match mode {
        Mode::New => {
            // Made here and only here: two wizards making the same name
            // can't both succeed.
            #[cfg(unix)]
            let made = {
                use std::os::unix::fs::DirBuilderExt;
                std::fs::DirBuilder::new().mode(0o700).create(&dir)
            };
            #[cfg(not(unix))]
            let made = std::fs::create_dir(&dir);
            match made {
                Ok(()) => {}
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
                    return Err(format!("there's already an agent called {}", a.name))
                }
                Err(e) => return Err(format!("{}: {e}", dir.display())),
            }
        }
        Mode::Update => {
            if std::fs::symlink_metadata(layout.answers()).is_err() {
                return Err(format!("there's no agent called {}", a.name));
            }
        }
    }
    private_folder(&dir)?;
    for d in [
        layout.home(),
        layout.workspace(),
        layout.secrets(),
        layout.worktrees(),
        layout.home().join(".config"),
        layout.config_dir(),
    ] {
        private_folder(&d)?;
    }
    if a.has_key() {
        private_folder(&layout.gnupg())?;
    }
    touch_private(&layout.log())?;
    write_file(&layout.config_dir().join("telchar.json"), &cfg)?;
    write_file(&layout.config_dir().join("AGENTS.md"), md.as_bytes())?;
    write_file(&layout.gitconfig(), text.as_bytes())?;
    write_file(&layout.answers(), &answers)?;
    Ok(layout)
}

/// Agent `name`'s answers in `root`. Refused when its folder or file is a
/// symlink, or the file names another agent.
pub fn load(root: &Path, name: &str) -> Result<Answers, String> {
    let layout = Layout::new(root, name)?;
    for p in [root.to_path_buf(), layout.dir(), layout.answers()] {
        let m = std::fs::symlink_metadata(&p).map_err(|e| match e.kind() {
            std::io::ErrorKind::NotFound => format!("there's no agent called {name}"),
            _ => format!("{}: {e}", p.display()),
        })?;
        if m.file_type().is_symlink() {
            return Err(format!("{} is a symlink; refusing it", p.display()));
        }
    }
    let bytes = read_nofollow(&layout.answers())?;
    let a: Answers = serde_json::from_slice(&bytes)
        .map_err(|e| format!("{}: {e}", layout.answers().display()))?;
    if a.name != name {
        return Err(format!(
            "{} names the agent {:?}, not {name}",
            layout.answers().display(),
            a.name
        ));
    }
    Ok(a)
}

fn read_nofollow(path: &Path) -> Result<Vec<u8>, String> {
    use std::io::Read;
    let mut o = std::fs::OpenOptions::new();
    o.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        o.custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC);
    }
    let mut f = o
        .open(path)
        .map_err(|e| format!("{}: {e}", path.display()))?;
    let mut out = Vec::new();
    f.by_ref()
        .take(1024 * 1024)
        .read_to_end(&mut out)
        .map_err(|e| format!("{}: {e}", path.display()))?;
    Ok(out)
}

/// The user's folders an agent's own Telchar is told about, so it keeps
/// them protected (its own `HOME` is the agent's).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UserDirs {
    pub data: PathBuf,
    pub state: PathBuf,
    pub services: PathBuf,
}

impl UserDirs {
    /// This process's.
    pub fn here() -> Option<UserDirs> {
        Some(UserDirs {
            data: user_data_dir(),
            state: user_state_dir(),
            services: crate::agent_service::user_dir()?,
        })
    }
}

/// How `telchar __agent` runs an agent: the environment it sets and
/// removes, the folder, and the headless session's settings.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Launch {
    pub name: String,
    pub cwd: PathBuf,
    pub set: BTreeMap<String, String>,
    pub remove: Vec<String>,
    /// Start the agent's `gpg-agent` (`gpg-connect-agent /bye`) first.
    pub gpg_first: bool,
    /// `-m`: `provider/model#effort`.
    pub model: Option<String>,
    /// `--agent`.
    pub agent: Option<String>,
    pub read_only: bool,
    /// `--auto`: approve what no rule denies.
    pub auto: bool,
    /// On the local bus whatever config or `TELCHAR_BUS` say (this process
    /// only: the variable is left for its commands). Always.
    pub bus_forced: bool,
}

impl Launch {
    /// The `telchar --headless` flags it amounts to (for the log and the
    /// wizard's review screen). `--name` is the agent's name: which session
    /// it continues after a restart, its title and its name on the local
    /// bus.
    pub fn args(&self) -> Vec<String> {
        let mut out = vec![
            "--headless".to_string(),
            "--name".to_string(),
            self.name.clone(),
        ];
        if let Some(m) = &self.model {
            out.extend(["-m".into(), m.clone()]);
        }
        if let Some(a) = &self.agent {
            out.extend(["--agent".into(), a.clone()]);
        }
        if self.read_only {
            out.push("--read-only".into());
        }
        if self.auto {
            out.push("--auto".into());
        }
        out
    }
}

/// How agent `a` in `layout` runs, for a user with folders `user`. Pure:
/// [`apply`] makes it so.
pub fn launch(a: &Answers, layout: &Layout, user: &UserDirs) -> Launch {
    let mut set = BTreeMap::new();
    let mut remove: Vec<String> = REMOVED_VARS.iter().map(|s| s.to_string()).collect();
    set.insert("HOME".into(), layout.home().display().to_string());
    if a.has_key() {
        set.insert("GNUPGHOME".into(), layout.gnupg().display().to_string());
    } else {
        // Never the user's own GPG home.
        remove.push("GNUPGHOME".into());
    }
    if let Some(p) = &a.path {
        set.insert("PATH".into(), p.clone());
    }
    set.insert(NAME_VAR.into(), a.name.clone());
    set.insert(USER_DATA_VAR.into(), user.data.display().to_string());
    set.insert(USER_STATE_VAR.into(), user.state.display().to_string());
    set.insert(USER_SERVICE_VAR.into(), user.services.display().to_string());
    remove.retain(|r| !set.contains_key(r));
    Launch {
        name: a.name.clone(),
        cwd: layout.working_folder(a),
        set,
        remove,
        gpg_first: a.has_key(),
        model: a.model_spec(),
        agent: a.agent.clone(),
        read_only: a.read_only,
        auto: a.asks == Asks::Auto,
        bus_forced: true,
    }
}

/// Make this process's environment `l`'s. Only before any other thread
/// starts (`telchar __agent` does it first thing).
pub fn apply(l: &Launch) {
    for k in &l.remove {
        std::env::remove_var(k);
    }
    for (k, v) in &l.set {
        std::env::set_var(k, v);
    }
}

/// Start the agent's `gpg-agent` with `gpg-connect-agent /bye` (in the
/// environment [`apply`] set). A failure is reported, not fatal: signing
/// then fails and says why.
pub fn start_gpg_agent() -> Result<(), String> {
    let out = std::process::Command::new("gpg-connect-agent")
        .arg("/bye")
        .stdin(std::process::Stdio::null())
        .output()
        .map_err(|e| format!("running gpg-connect-agent: {e}"))?;
    if out.status.success() {
        Ok(())
    } else {
        Err(format!(
            "gpg-connect-agent failed: {}",
            String::from_utf8_lossy(&out.stderr).trim()
        ))
    }
}

/// The request `telchar headless` sends a new or changed agent, to show
/// it answers.
pub const TRY_BODY: &str = "This is a test from `telchar headless`, which just set you up. Reply with one short sentence saying you're ready; don't use any tools.";

/// Send agent `name` a request on the local bus, as the user's foreground
/// session at the terminal (`telchar headless` is run by the user there,
/// so it joins as an interactive session, which the agent serves), and
/// wait for its answer: first up to `join` for the agent to be on the
/// bus, then up to `answer` for the response. `dir`: the bus folder
/// (tests), where a broker must run already: none is started there. On a
/// timeout the request is called off.
#[cfg(unix)]
pub async fn try_request(
    name: &str,
    body: &str,
    dir: Option<PathBuf>,
    join: std::time::Duration,
    answer: std::time::Duration,
) -> Result<String, String> {
    use crate::bus::{client, Kind, SessionKind};
    use std::time::{Duration, Instant};
    let session = client::transient_id("ses_headless");
    let mut m = client::session_member(&session, Some("telchar headless"), "", "build", "", false);
    m.kind = Some(SessionKind::Interactive);
    let b = client::Bus::join(
        m,
        client::Options {
            start: dir.is_none(),
            reconnect: false,
            dir,
            state_home: user_state_dir().parent().map(Path::to_path_buf),
            ..Default::default()
        },
    );
    if !matches!(
        b.ready(Duration::from_secs(10)).await,
        client::Joined::On(_)
    ) {
        return Err(format!("couldn't join the local bus ({:?})", b.status()));
    }
    let start = Instant::now();
    loop {
        let peers = b.peers().await.unwrap_or_default();
        if peers.iter().any(|p| p.name == name) {
            break;
        }
        if start.elapsed() > join {
            return Err(format!(
                "{name} didn't come on the local bus within {} seconds",
                join.as_secs()
            ));
        }
        tokio::time::sleep(Duration::from_millis(200)).await;
    }
    let sent = b.send(name, Kind::Request, body, None, 0).await?;
    let id = sent
        .first()
        .and_then(|s| s["id"].as_str())
        .ok_or("the bus didn't take the request")?
        .to_string();
    let start = Instant::now();
    while start.elapsed() < answer {
        if let Some(r) = b.wait(Duration::from_secs(2), Some(&id)).await {
            if r.kind == Kind::Response {
                return Ok(r.body);
            }
        }
    }
    let _ = b.send(name, Kind::Cancel, "", Some(&id), 0).await;
    Err(format!(
        "{name} didn't answer within {} seconds",
        answer.as_secs()
    ))
}

/// What no agent may change of the agents' (see the module docs), as
/// [`crate::host::protected_paths`] entries: the agents' folder whole, a
/// carve-out (`!…/*`) for each agent's `workspace` and `worktrees`, and
/// the login services by name. For the agents' folders in `roots` and the
/// service folders in `services`.
pub fn protected_in(roots: &[PathBuf], services: &[PathBuf]) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    let mut push = |s: String| {
        if !out.contains(&s) {
            out.push(s);
        }
    };
    for root in roots {
        let r = root.display().to_string();
        push(r.clone());
        push(format!("{r}/*"));
        for name in list(root) {
            push(format!("!{r}/{name}/workspace/*"));
            push(format!("!{r}/{name}/worktrees/*"));
        }
    }
    for s in services {
        push(
            s.join(crate::agent_service::file_pattern(
                crate::agent_service::Os::here(),
            ))
            .display()
            .to_string(),
        );
    }
    out
}

/// [`protected_in`] for this process: the user's agents' folder (and this
/// `HOME`'s, when it differs) and the user's service folders.
pub fn protected_paths() -> Vec<String> {
    let mut roots = vec![root()];
    let own = crate::paths::data_dir().join("agents");
    if !roots.contains(&own) {
        roots.push(own);
    }
    protected_in(&roots, &crate::agent_service::user_dirs())
}

#[cfg(test)]
#[path = "agents_tests.rs"]
mod tests;
