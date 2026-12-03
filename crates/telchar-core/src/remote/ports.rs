//! The gateway's UDP ports, kept across restarts (D94), so a phone's saved
//! direct routes (LAN, tailnet) still reach it after Telchar or the Mac
//! restarts. The first start takes free ports and saves them; each later
//! start binds the same ones, and only takes fresh ones (saving those)
//! when they're taken.

use serde::{Deserialize, Serialize};
use std::net::SocketAddr;
use std::path::{Path, PathBuf};

/// Where the ports are kept, by default: the state folder, which survives
/// a reboot (the gateway's own folder is a temporary one).
pub fn default_path() -> PathBuf {
    crate::paths::state_dir().join("remote").join("ports.json")
}

/// The saved ports: `0` for a family with none.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Ports {
    #[serde(default)]
    pub v4: u16,
    #[serde(default)]
    pub v6: u16,
}

impl Ports {
    /// The ports `bound` uses (the first of each family that isn't
    /// loopback-only).
    pub fn of(bound: &[SocketAddr]) -> Ports {
        let pick = |v6: bool| {
            bound
                .iter()
                .find(|a| a.is_ipv6() == v6 && a.port() != 0)
                .map(|a| a.port())
                .unwrap_or(0)
        };
        Ports {
            v4: pick(false),
            v6: pick(true),
        }
    }

    pub fn is_empty(&self) -> bool {
        self.v4 == 0 && self.v6 == 0
    }
}

/// The ports saved at `path`; none when it's missing or unreadable.
pub fn load(path: &Path) -> Ports {
    std::fs::read(path)
        .ok()
        .and_then(|b| serde_json::from_slice(&b).ok())
        .unwrap_or_default()
}

/// Save `ports` at `path` (only readable by you).
pub fn save(path: &Path, ports: Ports) -> std::io::Result<()> {
    if let Some(dir) = path.parent() {
        #[cfg(unix)]
        crate::daemon::fs::secure_dir(dir)?;
        #[cfg(not(unix))]
        std::fs::create_dir_all(dir)?;
    }
    crate::paths::write_private(
        path,
        &serde_json::to_vec(&ports).map_err(std::io::Error::other)?,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_ports_of_the_bound_sockets() {
        let a: Vec<SocketAddr> = ["0.0.0.0:5000", "[::]:6000"]
            .iter()
            .map(|s| s.parse().unwrap())
            .collect();
        assert_eq!(Ports::of(&a), Ports { v4: 5000, v6: 6000 });
        let a: Vec<SocketAddr> = vec!["0.0.0.0:5000".parse().unwrap()];
        assert_eq!(Ports::of(&a), Ports { v4: 5000, v6: 0 });
        assert!(Ports::of(&[]).is_empty());
    }

    #[test]
    fn saved_ports_load_back_and_bad_files_are_none() {
        let d = tempfile::tempdir().unwrap();
        let p = d.path().join("remote").join("ports.json");
        assert!(load(&p).is_empty());
        save(&p, Ports { v4: 5000, v6: 6000 }).unwrap();
        assert_eq!(load(&p), Ports { v4: 5000, v6: 6000 });
        for bad in [&b"{"[..], b"[]", b"{\"v4\": 70000}", b"\"x\""] {
            std::fs::write(&p, bad).unwrap();
            assert!(load(&p).is_empty(), "{}", String::from_utf8_lossy(bad));
        }
        std::fs::write(&p, b"{\"v4\": 5000}").unwrap();
        assert_eq!(load(&p), Ports { v4: 5000, v6: 0 });
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            save(&p, Ports { v4: 1, v6: 2 }).unwrap();
            assert_eq!(
                std::fs::metadata(&p).unwrap().permissions().mode() & 0o777,
                0o600
            );
        }
    }
}
