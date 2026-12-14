//! A small rendezvous on the shared volume. The OS owns each participant's
//! lifetime lock. All selection replacements are serialized by a separate lock.
use super::{Result, access::Access, fail};
use filmcraft_project::{BinId, HexColor, ItemId, Label};
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs::{File, OpenOptions},
    io::{self, Read},
    path::{Path, PathBuf},
};

#[derive(Clone, Default, Serialize, Deserialize, PartialEq)]
pub(super) struct Preview {
    pub name: Option<String>,
    pub label: Option<(Label, Option<HexColor>)>,
    pub metadata: BTreeMap<String, Option<String>>,
}

#[derive(Default, Serialize, Deserialize)]
pub(super) struct Peer {
    pub name: String,
    pub selected: BTreeSet<ItemId>,
    #[serde(default)]
    pub bins: BTreeMap<BinId, Access>,
    pub drafts: BTreeMap<ItemId, Preview>,
}

#[derive(Default, Serialize, Deserialize)]
pub(super) struct State {
    pub lineage: String,
    serial: u64,
    pub peers: BTreeMap<u64, Peer>,
}

fn regular(path: &Path, create: bool) -> io::Result<File> {
    if let Ok(m) = path.symlink_metadata()
        && !m.is_file()
    {
        return Err(io::Error::other("expected regular shared-session file"));
    }
    OpenOptions::new().read(true).write(true).create(create).truncate(false).open(path)
}

// Only after a successful open. The macOS SMB client can report EACCES
// for a Windows byte-range lock, or EIO for other SMB servers. Neither
// proves the holder left. Keep the peer or retry the guard until timeout.
fn possible_smb_contention(error: &io::Error) -> bool {
    (cfg!(any(target_os = "linux", target_os = "macos")) && error.kind() == io::ErrorKind::PermissionDenied)
        || (cfg!(target_os = "macos") && error.raw_os_error() == Some(5))
}

pub(crate) struct Transaction {
    _guard: File,
    dir: PathBuf,
    pub(super) state: State,
}

const MAX_BYTES: usize = 8 * 1024 * 1024;
impl Transaction {
    pub fn open(dir: &Path, owner: Option<(&str, u64)>) -> Result<Self> {
        let guard = regular(&dir.join(".shared-editor.lock"), true).map_err(fail)?;
        let start = web_time::Instant::now();
        loop {
            // A blocking CIFS flock can remain asleep after the remote holder
            // releases it. Make every acquisition subject to the same deadline.
            match guard.try_lock() {
                Ok(()) => break,
                Err(std::fs::TryLockError::WouldBlock) => (),
                Err(std::fs::TryLockError::Error(e)) if possible_smb_contention(&e) => (),
                Err(std::fs::TryLockError::Error(e)) => return Err(fail(e)),
            }
            if start.elapsed() >= std::time::Duration::from_secs(2) {
                return Err(crate::EngineError::SharedLockUnavailable);
            }
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        let mut legacy = false;
        let state: State = match regular(&dir.join(".shared-editors.json"), false) {
            Ok(file) => {
                let mut bytes = Vec::new();
                file.take((MAX_BYTES + 1) as u64).read_to_end(&mut bytes).map_err(fail)?;
                if bytes.len() > MAX_BYTES {
                    return Err(fail("shared session is too large"));
                }
                let mut file: serde_json::Value = serde_json::from_slice(&bytes).map_err(fail)?;
                if let Some(state) = file.get_mut("binAccessV1") {
                    serde_json::from_value(state.take()).map_err(fail)?
                } else {
                    legacy = true;
                    serde_json::from_value(file).map_err(fail)?
                }
            }
            Err(e) if e.kind() == io::ErrorKind::NotFound => State::default(),
            Err(e) => return Err(fail(e)),
        };
        let mut dead = Vec::new();
        for &id in state.peers.keys() {
            // macOS SMB allows a process to take its own lock on a second
            // descriptor. Only other participants can probe our lifetime.
            if owner == Some((state.lineage.as_str(), id)) {
                continue;
            }
            let path = dir.join(format!(".shared-editor-{id}.lock"));
            match regular(&path, false).and_then(|f| match f.try_lock() {
                Ok(()) => Ok(true),
                Err(std::fs::TryLockError::WouldBlock) => Ok(false),
                // Only a successful probe proves the peer released its lock.
                Err(std::fs::TryLockError::Error(e)) if possible_smb_contention(&e) => Ok(false),
                Err(std::fs::TryLockError::Error(e)) => Err(e),
            }) {
                Ok(true) => {
                    dead.push(id);
                }
                Ok(false) => (),
                Err(e) if e.kind() == io::ErrorKind::NotFound => dead.push(id),
                Err(e) => return Err(fail(e)),
            }
        }
        if legacy && dead.len() != state.peers.len() {
            return Err(fail("close older shared editor sessions before using bin access"));
        }
        let mut tx = Self { _guard: guard, dir: dir.into(), state };
        if !dead.is_empty() {
            for id in &dead {
                tx.state.peers.remove(id);
            }
            tx.write()?;
            for id in dead {
                let _ = std::fs::remove_file(dir.join(format!(".shared-editor-{id}.lock")));
            }
        }
        Ok(tx)
    }

    pub fn join(&mut self, name: &str) -> Result<(u64, File)> {
        if self.state.peers.len() >= 32 {
            return Err(fail("shared session is full"));
        }
        if self.state.lineage.is_empty() {
            self.state.lineage =
                format!("{}-{}", std::process::id(), std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_err(fail)?.as_nanos());
        }
        let id = self.state.serial.checked_add(1).ok_or_else(|| fail("shared session exhausted"))?;
        let file = regular(&self.dir.join(format!(".shared-editor-{id}.lock")), true).map_err(fail)?;
        file.try_lock().map_err(fail)?;
        let name = if name.is_empty() { format!("Editor {id}") } else { name.into() };
        self.state.serial = id;
        self.state.peers.insert(id, Peer { name, ..Peer::default() });
        self.write()?;
        Ok((id, file))
    }
    pub fn write(&self) -> Result<()> {
        let bytes = serde_json::to_vec(&serde_json::json!({"binAccessV1": &self.state})).map_err(fail)?;
        if bytes.len() > MAX_BYTES {
            return Err(fail("shared drafts exceed the trial size limit"));
        }
        filmcraft_format::atomic_write(&self.dir.join(".shared-editors.json"), &bytes).map_err(fail)
    }
}

#[cfg(all(test, target_os = "macos"))]
#[test]
fn mac_smb_lock_probe_keeps_windows_owner_on_eacces() {
    assert!(possible_smb_contention(&io::Error::from_raw_os_error(13)));
    assert!(possible_smb_contention(&io::Error::from_raw_os_error(5)));
    for kind in [io::ErrorKind::NotFound, io::ErrorKind::InvalidInput, io::ErrorKind::Unsupported] {
        assert!(!possible_smb_contention(&io::Error::from(kind)));
    }
}
