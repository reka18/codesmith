//! Photos devices uploaded for a message they haven't sent yet
//! (`POST /v1/sessions/{id}/attachments`), kept by the gateway.
//!
//! Each is a cleaned photo ([`super::photo`]) in its own file, mode 0600,
//! in `remote-uploads` beside `remote.db` in the data folder (mode 0700),
//! never in a project. The index is in memory only, and the folder is
//! emptied when the gateway starts, so nothing outlives the gateway that
//! took it, and a file put in the folder by anything else is never an
//! upload. Each file's SHA-256 is checked when it's read back, so a file
//! changed meanwhile isn't sent.
//!
//! An upload belongs to one device and one session. It's deleted an hour
//! after it came if no message took it ([`Limits::ttl`]), when a message
//! that names it starts its turn, when its device is revoked, and when no
//! process holds its session any more. Each device may have
//! [`Limits::per_device`] waiting (and [`Limits::per_device_bytes`]), and
//! [`Limits::uploading`] arriving at once; the machine
//! [`Limits::total_bytes`] in all, so no phone can fill the disk.

use super::photo::Clean;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// The folder's name, beside `remote.db`.
pub const DIR: &str = super::UPLOADS_DIR;

#[derive(Debug, Clone)]
pub struct Limits {
    /// How long an upload waits for a message.
    pub ttl: Duration,
    /// Uploads one device may have waiting.
    pub per_device: usize,
    pub per_device_bytes: usize,
    /// Uploads one device may be sending at once.
    pub uploading: usize,
    /// All devices' uploads, waiting and arriving.
    pub total_bytes: usize,
}

impl Default for Limits {
    fn default() -> Self {
        Limits {
            ttl: Duration::from_secs(3600),
            per_device: 10,
            per_device_bytes: 50 * 1024 * 1024,
            uploading: 3,
            total_bytes: 256 * 1024 * 1024,
        }
    }
}

/// Why an upload, or a message's use of one, was refused.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Refusal {
    /// 429 `too_many_uploads`.
    Full(String),
    /// 404 `not_found`: no such upload of this device's in this session.
    NotFound,
    /// 409 `busy`: it's going with another message right now.
    InUse,
    /// 500: the disk failed.
    Io(String),
}

#[derive(Debug, Clone)]
struct Upload {
    device: String,
    session: String,
    mime: &'static str,
    bytes: usize,
    width: u32,
    height: u32,
    name: String,
    sha256: [u8; 32],
    at: Instant,
    /// A message naming it is with the session's owner.
    claimed: bool,
}

/// An upload read back for a message.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Loaded {
    pub id: String,
    pub mime: String,
    pub name: String,
    pub width: u32,
    pub height: u32,
    pub bytes: Vec<u8>,
}

#[derive(Default)]
struct Inner {
    uploads: HashMap<String, Upload>,
    /// Per device, how many and how many bytes are arriving.
    arriving: HashMap<String, (usize, usize)>,
}

pub struct Uploads {
    dir: PathBuf,
    limits: Limits,
    inner: Mutex<Inner>,
    /// One photo decoded at a time: a big one takes a few hundred MB.
    pub decoding: tokio::sync::Semaphore,
}

/// A place for one upload's bytes, held while it arrives and is cleaned;
/// given back when it's dropped.
pub struct Ticket {
    uploads: Arc<Uploads>,
    device: String,
    bytes: usize,
}

impl Drop for Ticket {
    fn drop(&mut self) {
        let mut g = self.uploads.inner.lock().unwrap();
        if let Some(a) = g.arriving.get_mut(&self.device) {
            a.0 = a.0.saturating_sub(1);
            a.1 = a.1.saturating_sub(self.bytes);
            if a.0 == 0 {
                g.arriving.remove(&self.device);
            }
        }
    }
}

impl Uploads {
    /// The uploads in `dir`, made private, and emptied of anything an
    /// earlier gateway left.
    pub fn open(dir: &Path, limits: Limits) -> std::io::Result<Uploads> {
        crate::daemon::fs::secure_dir(dir)?;
        for e in std::fs::read_dir(dir)?.flatten() {
            let p = e.path();
            if e.file_type().is_ok_and(|t| t.is_dir() && !t.is_symlink()) {
                let _ = std::fs::remove_dir_all(&p);
            } else {
                let _ = std::fs::remove_file(&p);
            }
        }
        Ok(Uploads {
            dir: dir.to_path_buf(),
            limits,
            inner: Default::default(),
            decoding: tokio::sync::Semaphore::new(1),
        })
    }

    pub fn limits(&self) -> &Limits {
        &self.limits
    }

    fn path(&self, id: &str) -> PathBuf {
        self.dir.join(id)
    }

    /// Room for one upload of `bytes` from `device`, before its body is
    /// read: refused when it would go over a limit, counting what's
    /// waiting and what's arriving.
    pub fn begin(self: &Arc<Self>, device: &str, bytes: usize) -> Result<Ticket, Refusal> {
        let mut g = self.inner.lock().unwrap();
        let l = &self.limits;
        let (n, b) = g
            .uploads
            .values()
            .filter(|u| u.device == device)
            .fold((0, 0), |(n, b), u| (n + 1, b + u.bytes));
        let (an, ab) = g.arriving.get(device).copied().unwrap_or((0, 0));
        let total: usize = g.uploads.values().map(|u| u.bytes).sum::<usize>()
            + g.arriving.values().map(|a| a.1).sum::<usize>();
        let full = |m: String| Err(Refusal::Full(m));
        if an >= l.uploading {
            return full(format!(
                "at most {} photos may be uploading at once",
                l.uploading
            ));
        }
        if n + an >= l.per_device || b + ab + bytes > l.per_device_bytes {
            return full(format!(
                "this device has {} photos waiting, the most it may; send or delete some first",
                n + an
            ));
        }
        if total + bytes > l.total_bytes {
            return full(
                "the machine has as many photos waiting as it keeps; try again later".into(),
            );
        }
        let a = g.arriving.entry(device.to_string()).or_default();
        a.0 += 1;
        a.1 += bytes;
        Ok(Ticket {
            uploads: self.clone(),
            device: device.to_string(),
            bytes,
        })
    }

    /// Keep `photo` for `session`, under `ticket`: its id and what a
    /// device is told about it.
    pub fn commit(
        &self,
        ticket: Ticket,
        session: &str,
        photo: Clean,
        name: &str,
    ) -> Result<(String, Value), Refusal> {
        let id = format!("att_{}", crate::paths::random_token(16));
        let sha256: [u8; 32] = Sha256::digest(&photo.bytes).into();
        write_new(&self.path(&id), &photo.bytes).map_err(|e| Refusal::Io(e.to_string()))?;
        let u = Upload {
            device: ticket.device.clone(),
            session: session.to_string(),
            mime: photo.mime,
            bytes: photo.bytes.len(),
            width: photo.width,
            height: photo.height,
            name: name.to_string(),
            sha256,
            at: Instant::now(),
            claimed: false,
        };
        let info = info(&id, &u);
        self.inner.lock().unwrap().uploads.insert(id.clone(), u);
        drop(ticket);
        Ok((id, info))
    }

    /// Take `ids` for a message from `device` to `session`: each must be
    /// that device's, in that session, not expired and not with another
    /// message. They stay taken until [`Uploads::finish`].
    pub fn claim(
        &self,
        device: &str,
        session: &str,
        ids: &[String],
    ) -> Result<Vec<Loaded>, Refusal> {
        let now = Instant::now();
        let picked: Vec<Upload> = {
            let mut g = self.inner.lock().unwrap();
            let mut out = Vec::new();
            for id in ids {
                match g.uploads.get(id) {
                    Some(u)
                        if u.device == device
                            && u.session == session
                            && now.duration_since(u.at) < self.limits.ttl =>
                    {
                        if u.claimed {
                            return Err(Refusal::InUse);
                        }
                        out.push(u.clone());
                    }
                    _ => return Err(Refusal::NotFound),
                }
            }
            for id in ids {
                if let Some(u) = g.uploads.get_mut(id) {
                    u.claimed = true;
                }
            }
            out
        };
        let mut loaded = Vec::new();
        for (id, u) in ids.iter().zip(picked) {
            let read = read_private(&self.path(id))
                .ok()
                .filter(|b| <[u8; 32]>::from(Sha256::digest(b)) == u.sha256);
            let Some(bytes) = read else {
                // Gone or changed on disk: it's no upload any more.
                self.finish(ids, false);
                self.remove_ids(std::slice::from_ref(id));
                return Err(Refusal::NotFound);
            };
            loaded.push(Loaded {
                id: id.clone(),
                mime: u.mime.to_string(),
                name: u.name,
                width: u.width,
                height: u.height,
                bytes,
            });
        }
        Ok(loaded)
    }

    /// The message that claimed `ids` is over: used, they're deleted;
    /// otherwise they wait again.
    pub fn finish(&self, ids: &[String], used: bool) {
        if used {
            self.remove_ids(ids);
            return;
        }
        let mut g = self.inner.lock().unwrap();
        for id in ids {
            if let Some(u) = g.uploads.get_mut(id) {
                u.claimed = false;
            }
        }
    }

    /// Delete `device`'s upload `id` in `session`; false when there's
    /// none (or it's with a message right now).
    pub fn delete(&self, device: &str, session: &str, id: &str) -> bool {
        let mine = {
            let g = self.inner.lock().unwrap();
            g.uploads
                .get(id)
                .is_some_and(|u| u.device == device && u.session == session && !u.claimed)
        };
        if mine {
            self.remove_ids(&[id.to_string()]);
        }
        mine
    }

    fn remove_where(&self, f: impl Fn(&Upload) -> bool) {
        let gone: Vec<String> = {
            let mut g = self.inner.lock().unwrap();
            let ids: Vec<String> = g
                .uploads
                .iter()
                .filter(|(_, u)| f(u))
                .map(|(id, _)| id.clone())
                .collect();
            for id in &ids {
                g.uploads.remove(id);
            }
            ids
        };
        for id in gone {
            let _ = std::fs::remove_file(self.path(&id));
        }
    }

    fn remove_ids(&self, ids: &[String]) {
        let mut g = self.inner.lock().unwrap();
        for id in ids {
            g.uploads.remove(id);
        }
        drop(g);
        for id in ids {
            let _ = std::fs::remove_file(self.path(id));
        }
    }

    /// Delete the uploads older than the ttl that no message has.
    pub fn sweep(&self) {
        let now = Instant::now();
        let ttl = self.limits.ttl;
        self.remove_where(|u| !u.claimed && now.duration_since(u.at) >= ttl);
    }

    /// `device` was revoked: its uploads go.
    pub fn drop_device(&self, device: &str) {
        self.remove_where(|u| u.device == device);
    }

    /// No process holds `session` any more: its uploads go.
    pub fn drop_session(&self, session: &str) {
        self.remove_where(|u| u.session == session);
    }

    /// The gateway is stopping: every upload goes.
    pub fn drop_all(&self) {
        self.remove_where(|_| true);
    }

    /// How many uploads are waiting, and their bytes (tests, status).
    pub fn count(&self) -> (usize, usize) {
        let g = self.inner.lock().unwrap();
        (g.uploads.len(), g.uploads.values().map(|u| u.bytes).sum())
    }

    pub fn dir(&self) -> &Path {
        &self.dir
    }
}

fn info(id: &str, u: &Upload) -> Value {
    json!({"id": id, "type": u.mime, "bytes": u.bytes, "name": u.name,
           "width": u.width, "height": u.height})
}

/// What a device is told about `l`, as a `user_message` lists it.
pub fn loaded_info(l: &Loaded) -> Value {
    json!({"id": l.id, "type": l.mime, "bytes": l.bytes.len(), "name": l.name,
           "width": l.width, "height": l.height})
}

/// Write a new file, mode 0600, refusing to follow or replace anything.
fn write_new(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    use std::io::Write;
    use std::os::unix::fs::OpenOptionsExt;
    let mut f = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC)
        .open(path)?;
    f.write_all(bytes)?;
    f.sync_all()
}

fn read_private(path: &Path) -> std::io::Result<Vec<u8>> {
    use std::io::Read;
    use std::os::unix::fs::OpenOptionsExt;
    let mut f = std::fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC)
        .open(path)?;
    let mut out = Vec::new();
    f.by_ref()
        .take(super::photo::MAX_BYTES as u64 + 1)
        .read_to_end(&mut out)?;
    Ok(out)
}

/// A photo's name as a device gave it (percent-decoded), for people: no
/// control or text-direction characters, no `/` or `\`, at most 128
/// characters; `photo.jpg` or `photo.png` when nothing's left.
pub fn clean_name(given: Option<&str>, mime: &str) -> String {
    let n: String = given
        .unwrap_or("")
        .chars()
        .filter(|c| {
            !c.is_control()
                && !matches!(c, '/' | '\\')
                && !matches!(*c as u32, 0x200e | 0x200f | 0x202a..=0x202e | 0x2066..=0x2069)
        })
        .take(128)
        .collect();
    let n = n.trim();
    if n.is_empty() || n == "." || n == ".." {
        if mime == "image/png" {
            "photo.png".into()
        } else {
            "photo.jpg".into()
        }
    } else {
        n.to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn clean_photo(n: usize) -> Clean {
        Clean {
            mime: "image/jpeg",
            bytes: vec![7; n],
            width: 1,
            height: 1,
        }
    }

    fn open(l: Limits) -> (tempfile::TempDir, Arc<Uploads>) {
        let t = tempfile::tempdir().unwrap();
        let u = Uploads::open(&t.path().join(DIR), l).unwrap();
        (t, Arc::new(u))
    }

    fn up(u: &Arc<Uploads>, device: &str, session: &str, n: usize) -> String {
        let t = u.begin(device, n).unwrap();
        u.commit(t, session, clean_photo(n), "p.jpg").unwrap().0
    }

    #[test]
    fn files_are_private_and_the_folder_starts_empty() {
        use std::os::unix::fs::PermissionsExt;
        let t = tempfile::tempdir().unwrap();
        let d = t.path().join(DIR);
        std::fs::create_dir_all(d.join("left")).unwrap();
        std::fs::write(d.join("att_old"), b"x").unwrap();
        let u = Arc::new(Uploads::open(&d, Limits::default()).unwrap());
        assert_eq!(std::fs::read_dir(&d).unwrap().count(), 0, "emptied");
        let mode = |p: &Path| std::fs::metadata(p).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode(&d), 0o700);
        let id = up(&u, "d1", "s1", 10);
        assert_eq!(mode(&d.join(&id)), 0o600);
        assert!(id.starts_with("att_") && id.len() == 36);
    }

    // Only the device and session it was sent from can use it, once;
    // a message that didn't run leaves it to send again.
    #[test]
    fn an_upload_is_its_devices_and_sessions_alone() {
        let (_t, u) = open(Limits::default());
        let id = up(&u, "d1", "s1", 10);
        let ids = vec![id.clone()];
        assert_eq!(u.claim("d2", "s1", &ids), Err(Refusal::NotFound));
        assert_eq!(u.claim("d1", "s2", &ids), Err(Refusal::NotFound));
        assert_eq!(
            u.claim("d1", "s1", &["att_nope".into()]),
            Err(Refusal::NotFound)
        );
        let got = u.claim("d1", "s1", &ids).unwrap();
        assert_eq!(got[0].bytes, vec![7; 10]);
        assert_eq!(u.claim("d1", "s1", &ids), Err(Refusal::InUse));
        assert!(!u.delete("d1", "s1", &id), "not while it's with a message");
        u.finish(&ids, false);
        assert!(u.claim("d1", "s1", &ids).is_ok(), "it waits again");
        u.finish(&ids, true);
        assert_eq!(u.claim("d1", "s1", &ids), Err(Refusal::NotFound), "used up");
        assert_eq!(u.count(), (0, 0));
        assert_eq!(std::fs::read_dir(u.dir()).unwrap().count(), 0);
    }

    #[test]
    fn expiry_revocation_and_session_close_delete_them() {
        let (_t, u) = open(Limits {
            ttl: Duration::from_millis(50),
            ..Default::default()
        });
        let old = up(&u, "d1", "s1", 10);
        let started = Instant::now();
        while started.elapsed() < Duration::from_millis(60) {
            std::thread::yield_now();
        }
        // Expired: refused even before the sweep.
        assert_eq!(
            u.claim("d1", "s1", std::slice::from_ref(&old)),
            Err(Refusal::NotFound)
        );
        u.sweep();
        assert!(!u.dir().join(&old).exists());
        let (_t, u) = open(Limits::default());
        let a = up(&u, "d1", "s1", 10);
        let b = up(&u, "d2", "s1", 10);
        let c = up(&u, "d2", "s2", 10);
        u.drop_device("d1");
        assert!(!u.dir().join(&a).exists() && u.dir().join(&b).exists());
        u.drop_session("s1");
        assert!(!u.dir().join(&b).exists() && u.dir().join(&c).exists());
        assert_eq!(u.count().0, 1);
        u.drop_all();
        assert_eq!(u.count(), (0, 0));
        assert_eq!(std::fs::read_dir(u.dir()).unwrap().count(), 0);
    }

    // A file changed or replaced on disk after it was kept isn't sent.
    #[test]
    fn a_file_changed_on_disk_is_not_sent() {
        let (_t, u) = open(Limits::default());
        let id = up(&u, "d1", "s1", 10);
        std::fs::write(u.dir().join(&id), b"something else").unwrap();
        assert_eq!(
            u.claim("d1", "s1", std::slice::from_ref(&id)),
            Err(Refusal::NotFound)
        );
        let id = up(&u, "d1", "s1", 10);
        let p = u.dir().join(&id);
        std::fs::remove_file(&p).unwrap();
        std::os::unix::fs::symlink("/etc/hosts", &p).unwrap();
        assert_eq!(u.claim("d1", "s1", &[id]), Err(Refusal::NotFound));
    }

    #[test]
    fn a_device_can_not_fill_the_disk() {
        let (_t, u) = open(Limits {
            per_device: 3,
            per_device_bytes: 100,
            uploading: 2,
            total_bytes: 150,
            ..Default::default()
        });
        for _ in 0..3 {
            up(&u, "d1", "s1", 10);
        }
        assert!(matches!(u.begin("d1", 1), Err(Refusal::Full(_))), "count");
        let (_t, u) = open(Limits {
            per_device: 3,
            per_device_bytes: 100,
            uploading: 2,
            total_bytes: 150,
            ..Default::default()
        });
        up(&u, "d1", "s1", 60);
        assert!(matches!(u.begin("d1", 41), Err(Refusal::Full(_))), "bytes");
        assert!(u.begin("d1", 40).is_ok());
        // Arriving ones count, and are given back when they're dropped.
        let a = u.begin("d2", 10).unwrap();
        let b = u.begin("d2", 10).unwrap();
        assert!(
            matches!(u.begin("d2", 10), Err(Refusal::Full(_))),
            "at once"
        );
        drop(a);
        let c = u.begin("d2", 10).unwrap();
        drop((b, c));
        // The machine's limit, over every device.
        up(&u, "d3", "s1", 80);
        assert!(matches!(u.begin("d4", 20), Err(Refusal::Full(_))), "total");
    }

    // Concurrent uploads from one device: never more kept than its limit,
    // every one kept has its own id, and nothing's left arriving.
    #[test]
    fn concurrent_uploads_keep_to_the_limits() {
        for round in 0..20 {
            let (_t, u) = open(Limits {
                per_device: 5,
                uploading: 3,
                ..Default::default()
            });
            let handles: Vec<_> = (0..16)
                .map(|_| {
                    let u = u.clone();
                    std::thread::spawn(move || {
                        let t = u.begin("d1", 10).ok()?;
                        std::thread::yield_now();
                        Some(u.commit(t, "s1", clean_photo(10), "p").unwrap().0)
                    })
                })
                .collect();
            let ids: Vec<String> = handles
                .into_iter()
                .filter_map(|h| h.join().unwrap())
                .collect();
            let unique: std::collections::HashSet<_> = ids.iter().collect();
            assert_eq!(unique.len(), ids.len(), "round {round}");
            assert!(
                ids.len() <= 5 && !ids.is_empty(),
                "round {round}: {}",
                ids.len()
            );
            assert_eq!(u.count().0, ids.len());
            assert!(u.inner.lock().unwrap().arriving.is_empty());
        }
    }

    #[test]
    fn names_are_cleaned() {
        assert_eq!(clean_name(None, "image/jpeg"), "photo.jpg");
        assert_eq!(clean_name(Some(""), "image/png"), "photo.png");
        assert_eq!(
            clean_name(Some("../../etc/passwd"), "image/png"),
            "....etcpasswd"
        );
        assert_eq!(clean_name(Some(".."), "image/jpeg"), "photo.jpg");
        assert_eq!(
            clean_name(Some("a\u{202e}gpj.exe\n"), "image/jpeg"),
            "agpj.exe"
        );
        assert_eq!(
            clean_name(Some(&"é".repeat(300)), "image/jpeg")
                .chars()
                .count(),
            128
        );
        assert_eq!(
            clean_name(Some("IMG_0042.jpg"), "image/jpeg"),
            "IMG_0042.jpg"
        );
    }
}
