//! Bin access is owned by the same lifetime lock as the editor's item claims.
use super::{Result, Session, Transaction, fail, registry::Peer};
use filmcraft_project::{BinId, ItemId};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::BTreeMap;

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) enum Access {
    ReadOnly,
    Shared,
    Exclusive,
}

impl Transaction {
    pub(super) fn check_writer(&self, actor: u64, bin: BinId, requested: Access) -> Result<()> {
        for (other, peer) in &self.state.peers {
            if *other == actor {
                continue;
            }
            match peer.bins.get(&bin) {
                Some(Access::Exclusive) => return Err(fail(format!("{} has exclusive access to this bin", peer.name))),
                Some(Access::Shared) if requested == Access::Exclusive => return Err(fail(format!("{} has shared access to this bin", peer.name))),
                _ => {}
            }
        }
        Ok(())
    }

    fn require_writer(&self, actor: u64, bin: BinId) -> Result<()> {
        self.check_save_access(actor, bin)?;
        if !matches!(self.state.peers[&actor].bins.get(&bin), Some(Access::Shared | Access::Exclusive)) {
            return Err(fail("request write access to both bins before moving items"));
        }
        Ok(())
    }

    pub(super) fn check_save_access(&self, actor: u64, bin: BinId) -> Result<()> {
        self.check_writer(actor, bin, Access::Shared)?;
        if self.state.peers[&actor].bins.get(&bin) == Some(&Access::ReadOnly) {
            return Err(fail("request write access before saving this bin"));
        }
        Ok(())
    }
}

impl Session {
    pub(crate) fn set_bin_access(&mut self, p: &Value) -> Result<Value> {
        let bin = super::super::bin_id(p, &self.project, &self.project)?;
        let mut tx = self.shared_transaction()?;
        let actor = self.shared_ref()?.id;
        let access = match p.get("access") {
            Some(value) => serde_json::from_value(value.clone()).map_err(fail)?,
            None => tx.state.peers[&actor].bins.get(&bin).copied().unwrap_or_else(|| {
                if tx.state.peers.values().any(|peer| peer.bins.get(&bin) == Some(&Access::Exclusive)) { Access::ReadOnly } else { Access::Shared }
            }),
        };
        if access == Access::ReadOnly {
            if self.dirty_folder_bins().contains(&bin) {
                return Err(fail("save or discard your changes before switching this bin to read-only"));
            }
        } else {
            tx.check_writer(actor, bin, access)?;
        }
        let peer = tx.state.peers.get_mut(&actor).ok_or_else(|| fail("shared session expired"))?;
        if access == Access::ReadOnly {
            peer.selected.retain(|id| self.project.root.parent_of(*id) != Some(bin));
        }
        peer.bins.insert(bin, access);
        tx.write()?;
        self.publish_preview(&mut tx)?;
        Ok(json!({"bin":bin,"access":access}))
    }

    pub(super) fn check_move_access(&self, tx: &Transaction, actor: u64, p: &Value) -> Result<Vec<ItemId>> {
        let dest = super::super::bin_id(p, &self.project, &self.project)?;
        let targets: Vec<ItemId> =
            if let Some(items) = p.get("items") { serde_json::from_value(items.clone()).map_err(fail)? } else { self.state.project_selection.clone() };
        tx.require_writer(actor, dest)?;
        for id in &targets {
            let bin = self.project.root.parent_of(*id).filter(|_| self.project.item(*id).is_some()).ok_or_else(|| fail("select an editorial item to move"))?;
            tx.require_writer(actor, bin)?;
        }
        Ok(targets)
    }

    pub(super) fn check_moved_bins(&self, tx: &Transaction, actor: u64, scope: Option<BinId>) -> Result<()> {
        let Some(folder) = &self.editing_folder else { return Ok(()) };
        if folder.project.root == self.project.root {
            return Ok(());
        }
        for item in self.project.items.keys() {
            let before = folder.project.root.parent_of(*item);
            let after = self.project.root.parent_of(*item);
            if before != after && (scope.is_none() || scope == before || scope == after) {
                for bin in before.into_iter().chain(after) {
                    tx.require_writer(actor, bin)?;
                }
            }
        }
        Ok(())
    }

    pub(super) fn cache_bin_access(&mut self, peers: &BTreeMap<u64, Peer>) -> Result<()> {
        let shared = self.shared_mut()?;
        shared.bin_access.clone_from(&peers[&shared.id].bins);
        shared.holders.clear();
        shared.bin_writers.clear();
        for peer in peers.values() {
            shared.holders.extend(peer.selected.iter().map(|item| (*item, peer.name.clone())));
            for (&bin, &access) in &peer.bins {
                if access != Access::ReadOnly {
                    shared.bin_writers.entry(bin).or_default().push((access, peer.name.clone()));
                }
            }
        }
        Ok(())
    }

    /// The other editor holding the whole bin. A shared writer or reader does not lock its tab.
    pub fn remote_exclusive_writer(&self, bin: BinId) -> Option<&str> {
        let peer = self.shared.as_ref()?;
        if peer.bin_access.get(&bin) == Some(&Access::Exclusive) {
            return None;
        }
        peer.bin_writers.get(&bin)?.iter().find(|(access, _)| *access == Access::Exclusive).map(|(_, name)| name.as_str())
    }

    /// Latest polled registry state for rendering. Commands always revalidate under the lock.
    pub fn shared_bin_access(&self, bin: BinId) -> Option<(&'static str, &'static str, Vec<&str>)> {
        let peer = self.shared.as_ref()?;
        let writers = peer.bin_writers.get(&bin).map(Vec::as_slice).unwrap_or_default();
        let held = writers.iter().any(|(a, _)| *a == Access::Exclusive);
        let state = if held {
            "exclusive"
        } else if writers.is_empty() {
            "unlocked"
        } else {
            "shared"
        };
        let mine = match peer.bin_access.get(&bin) {
            Some(Access::ReadOnly) => "readOnly",
            Some(Access::Shared) => "shared",
            Some(Access::Exclusive) => "exclusive",
            None => "none",
        };
        Some((state, mine, writers.iter().map(|(_, name)| name.as_str()).collect()))
    }
}
