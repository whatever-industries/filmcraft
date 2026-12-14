//! Opt-in two-writer trial for existing modular bins. Draft previews never enter
//! the other user's working project, history, or recovery journal.
mod access;
#[cfg(target_os = "macos")]
mod mac_share;
use access::Access;
mod merge;
pub(crate) mod registry;
mod save;
use crate::{EngineError, Result, Session};
use filmcraft_format::project_folder::FolderDirectory;
use filmcraft_format::project_folder::FolderSnapshot;
use filmcraft_project::ProjectItem;
use filmcraft_project::{BinId, ItemId};
use registry::Transaction;
use serde_json::{Value, json};
use std::sync::Arc;
use std::{
    collections::{BTreeMap, BTreeSet},
    fs::File,
    path::PathBuf,
};

fn fail(e: impl std::fmt::Display) -> EngineError {
    EngineError::Other(e.to_string())
}

pub(crate) struct Shared {
    path: PathBuf,
    name: String,
    lineage: String,
    id: u64,
    lifetime: Option<File>,
    reacquire: BTreeSet<ItemId>,
    bin_access: BTreeMap<BinId, Access>,
    bin_writers: BTreeMap<BinId, Vec<(Access, String)>>,
    holders: BTreeMap<ItemId, String>,
    visible: BTreeMap<ItemId, ProjectItem>,
    conflicts: merge::Conflicts,
    conflict: Option<Value>,
}

pub(crate) fn joined(s: &Session) -> std::result::Result<(), String> {
    s.shared_session_active().then_some(()).ok_or_else(|| "join a shared bin session first".into())
}
pub(crate) fn joinable(s: &Session) -> std::result::Result<(), String> {
    super::available(s)?;
    if s.shared_session_active() {
        return Err("already in a shared bin session".into());
    }
    Ok(())
}
pub(crate) fn can_enable(s: &Session) -> std::result::Result<(), String> {
    super::available(s)?;
    if s.project_sharing_enabled() {
        return Err("shared editing is already enabled for this project".into());
    }
    Ok(())
}

pub(crate) fn can_leave(s: &Session) -> std::result::Result<(), String> {
    joined(s)?;
    if s.project_sharing_enabled() {
        return Err("close the project to leave shared editing".into());
    }
    Ok(())
}

pub(crate) fn disconnected(s: &Session) -> std::result::Result<(), String> {
    joined(s)?;
    if s.shared_session_connected() {
        return Err("already connected".into());
    }
    Ok(())
}

impl Session {
    pub(crate) fn leave_shared(&mut self, _: &Value) -> Result<Value> {
        if self.is_dirty() {
            return Err(fail("save or discard your shared edits before leaving"));
        }
        self.shared = None;
        self.state.project_selection.clear();
        Ok(Value::Null)
    }

    pub(crate) fn join_shared(&mut self, p: &Value) -> Result<Value> {
        if self.shared.is_some() {
            return Err(fail("already in a shared session"));
        }
        if !self.shared_bin_list() {
            self.promote_warm_folder()?;
        }
        if self.is_dirty() {
            return Err(fail("save or discard local edits before joining"));
        }
        let peer = self.new_shared_peer(p)?;
        let id = peer.id;
        self.shared = Some(peer);
        self.state.project_selection.clear();
        Ok(json!({"editor":id}))
    }

    pub fn project_sharing_enabled(&self) -> bool {
        self.warm_folder.as_ref().is_some_and(|w| w.shared_editing()) || self.editing_folder.as_ref().is_some_and(|f| f.snapshot.shared_editing)
    }

    fn new_shared_peer(&mut self, params: &Value) -> Result<Shared> {
        let name = params["name"].as_str().unwrap_or(&self.prefs.shared_editor_name).trim();
        let peer = self.open_shared_peer(self.path.as_deref().ok_or_else(|| fail("missing project path"))?, name)?;
        if !name.is_empty() && name != self.prefs.shared_editor_name {
            let mut prefs = self.prefs.clone();
            prefs.shared_editor_name = name.to_owned();
            self.set_prefs(prefs).map_err(fail)?;
        }
        Ok(peer)
    }

    pub(crate) fn enable_project_sharing(&mut self, params: &Value) -> Result<Value> {
        if self.is_dirty() {
            return Err(fail("save or discard your edits before enabling shared editing"));
        }
        if !self.shared_bin_list() {
            self.promote_warm_folder()?;
        }
        let peer = if self.shared_session_active() { None } else { Some(self.new_shared_peer(params)?) };
        // Validate an existing participant before changing the durable policy.
        let _transaction = if peer.is_none() { Some(self.shared_transaction()?) } else { None };
        if let Some(warm) = &mut self.warm_folder {
            warm.enable_shared_editing()?;
        } else {
            self.editing_folder.as_mut().ok_or_else(|| fail("missing project folder"))?.snapshot.enable_shared_editing().map_err(fail)?;
        }
        if let Some(peer) = peer {
            self.shared = Some(peer);
            self.state.project_selection.clear();
        }
        self.bump_view();
        self.toast("Shared editing enabled for this project");
        Ok(json!({"sharedEditingEnabled":true, "folderRevision":self.folder_revision()}))
    }

    pub(crate) fn auto_join_project(&self, path: &str, enabled: bool) -> Result<Option<Shared>> {
        enabled.then(|| self.open_shared_peer(path, &self.prefs.shared_editor_name)).transpose()
    }

    fn open_shared_peer(&self, path: &str, name: &str) -> Result<Shared> {
        let path = std::path::absolute(path).map_err(fail)?;
        if name.len() > 80 || name.chars().any(char::is_control) {
            return Err(fail("invalid editor name"));
        }
        let owner = self.shared.as_ref().filter(|p| p.path == path && p.lifetime.is_some()).map(|p| (p.lineage.as_str(), p.id));
        let directory = path.parent().ok_or_else(|| fail("missing project folder"))?;
        #[cfg(target_os = "macos")]
        mac_share::check_route(directory)?;
        let mut tx = Transaction::open(directory, owner)?;
        let (id, file) = tx.join(name)?;
        Ok(Shared {
            path,
            lineage: tx.state.lineage.clone(),
            name: tx.state.peers[&id].name.clone(),
            id,
            lifetime: Some(file),
            reacquire: Default::default(),
            bin_access: Default::default(),
            bin_writers: Default::default(),
            holders: Default::default(),
            visible: Default::default(),
            conflicts: Default::default(),
            conflict: None,
        })
    }

    pub(crate) fn check_shared_edit(&self) -> Result<()> {
        if self.shared.is_some() && (self.exec_depth == 0 || !self.shared_session_connected()) {
            return Err(fail("shared bin edits require an active selection and a connected editor command"));
        }
        Ok(())
    }

    fn shared_ref(&self) -> Result<&Shared> {
        self.shared.as_ref().ok_or_else(|| fail("join a shared project first"))
    }
    fn shared_mut(&mut self) -> Result<&mut Shared> {
        self.shared.as_mut().ok_or_else(|| fail("join a shared project first"))
    }
    pub fn shared_margin_conflict(&self) -> Option<&Value> {
        self.shared_save_conflict().filter(|review| review.get("saved").is_some())
    }

    pub fn shared_save_conflict(&self) -> Option<&Value> {
        self.shared.as_ref()?.conflict.as_ref()
    }
    pub fn shared_preview_item(&self, id: ItemId) -> Option<&ProjectItem> {
        self.shared.as_ref().and_then(|s| s.visible.get(&id)).or_else(|| self.project.item(id))
    }
    pub fn shared_item_holder(&self, id: ItemId) -> Option<&str> {
        self.shared.as_ref()?.holders.get(&id).map(String::as_str)
    }
    pub fn shared_session_active(&self) -> bool {
        self.shared.is_some()
    }
    pub fn shared_session_connected(&self) -> bool {
        self.shared.as_ref().is_some_and(|s| s.lifetime.is_some())
    }

    pub(crate) fn disconnect_shared(&mut self, _: &Value) -> Result<Value> {
        let changed = if let Some(w) = self.warm_folder.as_ref().filter(|w| w.bin_list) {
            w.edited_item.iter().filter(|(_, i)| self.project.item(i.id) != Some(i)).map(|(_, i)| i.id).collect()
        } else {
            let base = &self.folder()?.project;
            base.items
                .iter()
                .filter(|(id, i)| self.project.item(**id) != Some(*i) || base.root.parent_of(**id) != self.project.root.parent_of(**id))
                .map(|(id, _)| *id)
                .collect()
        };
        let peer = self.shared_mut()?;
        peer.lifetime = None;
        peer.bin_access.retain(|_, access| *access == Access::ReadOnly);
        peer.bin_writers.clear();
        peer.visible.clear();
        peer.holders.clear();
        peer.conflict = None;
        peer.reacquire = changed;
        self.state.project_selection.clear();
        Ok(json!({"connected":false}))
    }

    pub(crate) fn reconnect_shared(&mut self, _: &Value) -> Result<Value> {
        let peer = self.shared_ref()?;
        if peer.lifetime.is_some() {
            return Err(fail("already connected"));
        }
        let directory = peer.path.parent().ok_or_else(|| fail("missing project folder"))?;
        #[cfg(target_os = "macos")]
        mac_share::check_route(directory)?;
        let mut tx = Transaction::open(directory, None)?;
        if tx.state.lineage != peer.lineage {
            return Err(fail("the shared project at this location has changed; your draft is preserved"));
        }
        let conflict = self.observe_shared_head()?;
        let peer = self.shared_mut()?;
        let (id, file) = tx.join(&peer.name)?;
        tx.state.peers.get_mut(&id).ok_or_else(|| fail("shared session expired"))?.bins.clone_from(&peer.bin_access);
        tx.write()?;
        peer.lifetime = Some(file);
        peer.id = id;
        self.publish_preview(&mut tx)?;
        Ok(json!({"connected":true,"refreshError":conflict}))
    }

    fn shared_transaction(&mut self) -> Result<Transaction> {
        let peer = self.shared_ref()?;
        if peer.lifetime.is_none() {
            return Err(fail("disconnected; your draft is preserved"));
        }
        let result = Transaction::open(peer.path.parent().ok_or_else(|| fail("missing project folder"))?, Some((&peer.lineage, peer.id))).and_then(|tx| {
            if tx.state.lineage == peer.lineage && tx.state.peers.contains_key(&peer.id) { Ok(tx) } else { Err(fail("shared session expired")) }
        });
        // A failed transaction-lock acquisition cannot establish that our
        // lifetime lock expired. Refuse this operation and revalidate on retry.
        if let Err(error) = &result
            && !matches!(error, EngineError::SharedLockUnavailable)
        {
            self.disconnect_shared(&Value::Null)?;
        }
        result
    }

    fn observe_shared_head(&mut self) -> Result<Option<String>> {
        match self.refresh_shared_head() {
            Err(EngineError::SharedReelChanged) => Ok(Some(EngineError::SharedReelChanged.to_string())),
            result => result.map(|()| None),
        }
    }

    fn refresh_shared_head(&mut self) -> Result<()> {
        self.refresh_shared_for_discard(None)
    }

    fn refresh_shared_for_discard(&mut self, discard: Option<BinId>) -> Result<()> {
        if let Some(w) = self.warm_folder.as_mut().filter(|w| w.bin_list) {
            let previous = self.project.clone();
            if w.refresh_bin_list(&mut self.project, &mut self.history, discard)? {
                if !Arc::ptr_eq(&previous, &self.project) {
                    self.media.add_stored_items(self.project.items.values().filter(|item| !previous.items.contains_key(&item.id)), self.path.as_deref());
                    self.fix_state();
                    self.previews.live.publish_project(self.project.clone());
                }
                self.bump_view();
                self.sync_persistence();
            }
            return Ok(());
        }
        let folder = self.folder()?;
        let path = &self.shared_ref()?.path;
        if FolderDirectory::published_revision(path).map_err(fail)? == folder.snapshot.revision() {
            return Ok(());
        }
        let (snapshot, loaded) = FolderSnapshot::open(path).map_err(fail)?;
        let latest = loaded.project;
        let base = folder.project.clone();
        let mut conflicts = self.shared_ref()?.conflicts.clone();
        let next = merge::project(&base, &self.project, &latest, Some(&mut conflicts))?;
        self.shared_mut()?.conflicts = conflicts;
        let view = loaded.view.unwrap_or_default();
        let folder = self.editing_folder.as_mut().ok_or_else(|| fail("missing folder"))?;
        folder.snapshot = snapshot;
        folder.project = Arc::new(latest);
        folder.view = view;
        self.project = Arc::new(next);
        // Preserve compatible Undo/Redo steps without restoring other editors' old values.
        for history in [&mut self.history.undo, &mut self.history.redo] {
            history.retain_mut(|(_, state, _)| match merge::project(&base, state, &folder.project, None) {
                Ok(rebased) => {
                    *state = Arc::new(rebased);
                    true
                }
                Err(_) => false,
            });
        }
        self.history.merge_key = None;
        let clean = self.project == folder.project;
        self.fix_state();
        self.bump();
        if clean {
            self.saved_revision = self.revision;
        }
        self.sync_persistence();
        self.previews.live.publish_project(self.project.clone());
        Ok(())
    }

    fn publish_preview(&mut self, tx: &mut Transaction) -> Result<()> {
        self.update_shared_preview(tx, None)
    }

    fn update_shared_preview(&mut self, tx: &mut Transaction, closing: Option<filmcraft_project::BinId>) -> Result<()> {
        let id = self.shared_ref()?.id;
        let mut drafts = if self.shared_bin_list() { BTreeMap::new() } else { merge::preview(&self.folder()?.project, &self.project) };
        // The contested name is private until resolved. Other live fields still propagate.
        for item in &self.shared_ref()?.conflicts.names {
            if let Some(preview) = drafts.get_mut(item) {
                preview.name = None;
            }
        }
        drafts.retain(|_, preview| *preview != registry::Preview::default());
        let peer = tx.state.peers.get_mut(&id).ok_or_else(|| fail("shared session expired"))?;
        let count = peer.selected.len();
        let released = closing.is_some_and(|bin| peer.bins.remove(&bin).is_some());
        if let Some(bin) = closing {
            peer.selected.retain(|item| self.project.root.parent_of(*item) != Some(bin));
        }
        if released || peer.drafts != drafts || peer.selected.len() != count {
            peer.drafts = drafts;
            tx.write()?;
        }
        let mut visible = BTreeMap::new();
        for (_, peer) in tx.state.peers.iter().filter(|(other, _)| **other != id) {
            for (item, patch) in &peer.drafts {
                if let Some(base) = self.project.item(*item) {
                    merge::apply_preview(visible.entry(*item).or_insert_with(|| base.clone()), patch);
                }
            }
        }
        let base = self.editing_folder.as_ref().map(|f| &f.project);
        let peer = self.shared.as_mut().ok_or_else(|| fail("missing shared session"))?;
        if let Some(base) = base {
            peer.conflicts.names.retain(|id| base.item(*id).zip(self.project.item(*id)).is_some_and(|(saved, own)| saved.name != own.name));
            peer.conflicts.margin &= base.settings.title_safe != self.project.settings.title_safe;
            peer.reacquire.retain(|id| base.item(*id) != self.project.item(*id) || base.root.parent_of(*id) != self.project.root.parent_of(*id));
        }
        peer.visible = visible;
        self.cache_bin_access(&tx.state.peers)
    }

    pub fn poll_shared_preview(&mut self) -> Result<()> {
        let mut tx = self.shared_transaction()?;
        // Keep ownership visible even while a conflicting timeline needs review.
        self.cache_bin_access(&tx.state.peers)?;
        self.refresh_shared_head()?;
        self.publish_preview(&mut tx)
    }

    pub(crate) fn shared_status(&mut self, _: &Value) -> Result<Value> {
        let mut tx = self.shared_transaction()?;
        let conflict = self.observe_shared_head()?;
        self.publish_preview(&mut tx)?;
        Ok(
            json!({"connected":true,"sharedEditingEnabled":self.project_sharing_enabled(),"editor":self.shared_ref()?.id,"refreshError":conflict,"peers":tx.state.peers,"folderRevision":self.folder_revision(),"residentSequences":self.project.sequences().map(|r| r.id).collect::<Vec<_>>(),"conflict":self.shared_ref()?.conflict}),
        )
    }

    pub(crate) fn prepare_shared(&mut self, id: &str, p: &Value, journal: bool) -> Result<Option<Transaction>> {
        if self.shared.is_none()
            || self.exec_depth > 0
            || matches!(
                id,
                "file.save"
                    | "file.open"
                    | "file.openSharedBinList"
                    | "file.closeProject"
                    | "project.checkCompatibility"
                    | "project.enableSharedEditing"
                    | "project.setBinAccess"
                    | "project.closeSharedBin"
                    | "project.leaveShared"
                    | "project.sharedStatus"
                    | "project.disconnectShared"
                    | "project.reconnectShared"
                    | "file.autoSaveNow"
                    | "file.autoSaveStatus"
                    | "project.binStatus"
            )
        {
            return Ok(None);
        }
        let selection = matches!(id, "project.select" | "project.selectAll" | "project.deselectAll");
        if !journal && !selection {
            return Ok(None);
        }
        let mut tx = self.shared_transaction()?;
        let actor = self.shared_ref()?.id;
        if selection {
            self.observe_shared_head()?;
        } else {
            self.refresh_shared_head()?;
        }
        if id == "project.saveBin" {
            if p.get("path").is_some() {
                return Err(fail("shared Save must target the open project"));
            }
            let bin = super::bin_id(p, &self.project, &self.project)?;
            if self.dirty_folder_bins().contains(&bin) {
                tx.check_save_access(actor, bin)?;
                self.check_moved_bins(&tx, actor, Some(bin))?;
            }
            if self.save_review()?.is_some() {
                return Err(fail("use global Save to review conflicting shared edits"));
            }
            if !self.shared_ref()?.reacquire.is_empty() {
                return Err(fail("select your edited items again before saving the recovered draft"));
            }
            return Ok(Some(tx));
        }
        let mine = &tx.state.peers[&actor].selected;
        let targets: Vec<ItemId> = match id {
            "project.select" | "project.selectAll" | "project.deselectAll" => {
                let requested = match id {
                    "project.selectAll" => crate::project_panel::select_all_items(self, p)?,
                    "project.deselectAll" => Vec::new(),
                    _ => serde_json::from_value(p["items"].clone()).map_err(fail)?,
                };
                let mut claimed = BTreeSet::new();
                let mut writing = BTreeSet::new();
                for item in &requested {
                    if self.project.item(*item).is_none() && self.bin_listing_name(*item).is_none() {
                        return Err(fail("select a clip or sequence in the bin"));
                    }
                    if let Some(bin) = self.project.root.parent_of(*item) {
                        if tx.state.peers[&actor].bins.get(&bin) == Some(&Access::ReadOnly) {
                            continue;
                        }
                        tx.check_writer(actor, bin, Access::Shared)?;
                        writing.insert(bin);
                    }
                    claimed.insert(*item);
                    if let Some(peer) = tx.state.peers.iter().find_map(|(other, peer)| (*other != actor && peer.selected.contains(item)).then_some(peer)) {
                        let name = self.project.item(*item).map(|i| i.name.as_str()).or_else(|| self.bin_listing_name(*item)).unwrap_or("");
                        return Err(fail(format!("{name} (item {}) is held by {}", item.0, peer.name)));
                    }
                }
                let mine = tx.state.peers.get_mut(&actor).ok_or_else(|| fail("shared session expired"))?;
                for bin in writing {
                    mine.bins.entry(bin).or_insert(Access::Shared);
                }
                mine.selected.clone_from(&claimed);
                tx.write()?;
                for item in claimed {
                    self.shared_mut()?.reacquire.remove(&item);
                }
                return Ok(Some(tx));
            }
            "project.moveToBin" => self.check_move_access(&tx, actor, p)?,
            "metadata.set" => vec![crate::panels::metadata_target(self, p).ok_or_else(|| fail("select the bin item to edit"))?],
            "clip.rename" => vec![ItemId(p["item"].as_u64().ok_or_else(|| fail("select the bin item to edit"))?)],
            "edit.label" if p.get("clips").is_none() && p.get("saveColor").is_none() && (p.get("items").is_some() || self.state.selection.is_empty()) => {
                if let Some(items) = p.get("items") {
                    serde_json::from_value(items.clone()).map_err(fail)?
                } else {
                    self.state.project_selection.clone()
                }
            }
            "timeline.trim" => vec![self.state.active_sequence.ok_or(EngineError::NoSequence)?],
            "project.discardBin" | "file.projectSettings.general" | "sequence.open" | "timeline.select" | "playhead.set" => Vec::new(),
            _ => return Err(fail(format!("{id} is unavailable in the shared bin trial"))),
        };
        for item in targets {
            if let Some(bin) = self.project.root.parent_of(item) {
                let access = tx.state.peers[&actor].bins.get(&bin);
                if access == Some(&Access::ReadOnly) {
                    return Err(fail("this bin is open read-only"));
                }
                tx.check_writer(actor, bin, Access::Shared)?;
                if access == Some(&Access::Exclusive) {
                    continue;
                }
            }
            if !mine.contains(&item) {
                return Err(fail("select the bin item before editing it"));
            }
        }
        Ok(Some(tx))
    }

    pub(crate) fn finish_shared(&mut self, mut tx: Transaction) -> Result<()> {
        self.publish_preview(&mut tx)
    }
}
