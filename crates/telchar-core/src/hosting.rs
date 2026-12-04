//! The hosting settings (D92): where a phone may start background
//! sessions, what they start with, and how many may run at once. Kept in
//! `hosting.json` in the data folder (0600), written only by
//! `telchar configure`; no agent may change it (it's among
//! [`crate::host::protected_paths`]).
//!
//! Each allowed folder is canonical (symlinks resolved when added), under
//! the home folder and not the home folder itself. A start may be in a
//! listed folder or any folder under one, checked against the list as it
//! is then, every path resolved again ([`Settings::allows`]), so a symlink
//! can't lead out of one.

use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

/// The limit when none is set.
pub const DEFAULT_LIMIT: u32 = 5;
/// The most the limit may be.
pub const MAX_LIMIT: u32 = 50;

/// What `telchar configure` sets.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Settings {
    /// The allowed folders, canonical.
    #[serde(default)]
    pub folders: Vec<String>,
    /// The model a phone-started session starts with (`provider/model`);
    /// none means Telchar's default.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    /// The agent it starts with; none means the default agent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent: Option<String>,
    /// How many background sessions may run at once.
    #[serde(default = "default_limit")]
    pub limit: u32,
}

fn default_limit() -> u32 {
    DEFAULT_LIMIT
}

impl Default for Settings {
    fn default() -> Self {
        Settings {
            folders: Vec::new(),
            model: None,
            agent: None,
            limit: DEFAULT_LIMIT,
        }
    }
}

/// Why a folder can't be added, or a start isn't allowed in it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Refusal {
    /// It doesn't exist (or isn't a folder).
    Gone(String),
    /// Not under the home folder, or the home folder itself.
    OutsideHome(String),
    /// Not a listed folder or under one.
    NotAllowed(String),
}

impl std::fmt::Display for Refusal {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Refusal::Gone(p) => write!(f, "{p} isn't a folder"),
            Refusal::OutsideHome(p) => write!(
                f,
                "{p} isn't under your home folder (the home folder itself can't be listed)"
            ),
            Refusal::NotAllowed(p) => {
                write!(f, "{p} isn't an allowed folder or under one")
            }
        }
    }
}

/// `p` with a leading `~` (or `~/`) made the home folder.
pub fn expand(p: &str, home: &Path) -> PathBuf {
    if p == "~" {
        home.to_path_buf()
    } else if let Some(rest) = p.strip_prefix("~/") {
        home.join(rest)
    } else {
        PathBuf::from(p)
    }
}

/// `p` as shown: under home as `~/…`.
pub fn shown(p: &str, home: &Path) -> String {
    let home_c = home.canonicalize().unwrap_or_else(|_| home.to_path_buf());
    for h in [home, home_c.as_path()] {
        if let Ok(r) = Path::new(p).strip_prefix(h) {
            if r.as_os_str().is_empty() {
                return "~".into();
            }
            return format!("~/{}", r.display());
        }
    }
    p.to_string()
}

/// `p` resolved (symlinks too) to a folder strictly under the home folder.
fn under_home(p: &Path, home: &Path) -> Result<PathBuf, Refusal> {
    let shown = p.display().to_string();
    let c = p
        .canonicalize()
        .ok()
        .filter(|c| c.is_dir())
        .ok_or_else(|| Refusal::Gone(shown.clone()))?;
    let h = home
        .canonicalize()
        .map_err(|_| Refusal::OutsideHome(shown.clone()))?;
    if c == h || !c.starts_with(&h) {
        return Err(Refusal::OutsideHome(shown));
    }
    Ok(c)
}

impl Settings {
    /// Add the folder `p` (`~` allowed): resolved, and checked to be under
    /// `home`. Already listed is fine. What was listed.
    pub fn add(&mut self, p: &str, home: &Path) -> Result<String, Refusal> {
        let c = under_home(&expand(p.trim(), home), home)?;
        let s = c.display().to_string();
        if !self.folders.contains(&s) {
            self.folders.push(s.clone());
        }
        Ok(s)
    }

    /// Remove the listed folder at `index`.
    pub fn remove(&mut self, index: usize) -> Option<String> {
        (index < self.folders.len()).then(|| self.folders.remove(index))
    }

    /// Set the limit, kept between 1 and [`MAX_LIMIT`].
    pub fn set_limit(&mut self, n: u32) {
        self.limit = n.clamp(1, MAX_LIMIT);
    }

    /// Whether a background session may start in `p`: its resolved path
    /// inside a listed folder's resolved path, each still under `home`.
    /// The resolved folder.
    pub fn allows(&self, p: &Path, home: &Path) -> Result<PathBuf, Refusal> {
        let shown = p.display().to_string();
        let c = p
            .canonicalize()
            .ok()
            .filter(|c| c.is_dir())
            .ok_or_else(|| Refusal::Gone(shown.clone()))?;
        let ok = self
            .folders
            .iter()
            .filter_map(|f| under_home(Path::new(f), home).ok())
            .any(|f| c.starts_with(&f));
        if ok {
            Ok(c)
        } else {
            Err(Refusal::NotAllowed(shown))
        }
    }
}

/// The settings at `path`, and whether there are any (`telchar configure`
/// has saved them). Unreadable ones are the defaults.
pub fn load(path: &Path) -> (Settings, bool) {
    match std::fs::read(path) {
        Ok(b) => {
            let mut s: Settings = serde_json::from_slice(&b).unwrap_or_default();
            s.set_limit(s.limit);
            (s, true)
        }
        Err(_) => (Settings::default(), false),
    }
}

/// Save `s` at `path` (0600, atomically).
pub fn save(path: &Path, s: &Settings) -> std::io::Result<()> {
    let mut bytes = serde_json::to_vec_pretty(s).map_err(std::io::Error::other)?;
    bytes.push(b'\n');
    crate::paths::write_private(path, &bytes)
}

#[cfg(test)]
#[path = "hosting_tests.rs"]
mod tests;
