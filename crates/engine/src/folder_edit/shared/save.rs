//! Resolve reviewed fields against the locked revision for global Save or a single bin close.
use super::{Result, Session, fail};
use filmcraft_project::{BinId, ItemId, Project};
use serde_json::{Value, json};
use std::{collections::BTreeSet, sync::Arc};

fn use_saved(choice: &Value) -> Result<bool> {
    match choice.as_str() {
        Some("saved") => Ok(true),
        Some("mine") => Ok(false),
        _ => Err(fail("choose the saved or proposed value for every conflict")),
    }
}

impl Session {
    pub(crate) fn dismiss_shared_save(&mut self, _: &Value) -> Result<Value> {
        self.shared_mut()?.conflict = None;
        Ok(Value::Null)
    }

    pub(super) fn save_review(&self) -> Result<Option<Value>> {
        self.scoped_save_review(None)
    }

    fn scoped_save_review(&self, bin: Option<BinId>) -> Result<Option<Value>> {
        let folder = self.folder()?;
        let shared = self.shared_ref()?;
        let conflicts = &shared.conflicts;
        let mut review = json!({"revision":folder.snapshot.revision()});
        if let Some(bin) = bin {
            review["bin"] = json!(bin);
        }
        let saved = &folder.project;
        let shown = shared.conflict.as_ref().filter(|r| bin.is_some_and(|id| r["bin"].as_u64() == Some(id.0)));
        let mut names = conflicts.names.clone();
        if let Some(previous) = shown.and_then(|r| r["names"].as_object()) {
            // A newer save can match the draft while the review is open.
            // Revalidate every displayed pair, even when it now agrees.
            for key in previous.keys() {
                names.insert(ItemId(key.parse().map_err(fail)?));
            }
        }
        for id in names {
            let key = id.0.to_string();
            if bin.is_none_or(|b| saved.root.parent_of(id) == Some(b))
                && let Some((before, own)) = saved.item(id).zip(self.project.item(id))
                && (before.name != own.name || shown.is_some_and(|r| r["names"].get(&key).is_some()))
            {
                review["names"][key] = json!({"saved":before.name,"proposed":own.name});
            }
        }
        if bin.is_none() && conflicts.margin && saved.settings.title_safe != self.project.settings.title_safe {
            // Preserve the original margin-only automation contract.
            review["saved"] = json!(saved.settings.title_safe);
            review["proposed"] = json!(self.project.settings.title_safe);
        }
        Ok((review.get("names").is_some() || review.get("saved").is_some()).then_some(review))
    }

    fn reviewed_project(&mut self, params: &Value, selected: &BTreeSet<ItemId>, bin: Option<BinId>) -> Result<Arc<Project>> {
        let mut candidate = self.project.clone();
        let review = self.scoped_save_review(bin)?;
        let answered = ["revision", "margin", "names"].iter().any(|key| params.get(*key).is_some());
        if let Some(review) = review {
            let matches_prompt = self.shared_ref()?.conflict.as_ref().is_some_and(|shown| {
                params["revision"] == shown["revision"]
                    && if bin.is_some() { shown["bin"] == review["bin"] && shown["names"] == review["names"] } else { shown == &review }
            });
            if !answered || !matches_prompt {
                self.shared_mut()?.conflict = Some(review);
                return Err(fail(if bin.is_some() {
                    "review the saved and proposed names before closing the bin"
                } else {
                    "review the saved and proposed names or margin before Save"
                }));
            }
            let folder = self.folder()?;
            if review.get("saved").is_some() && use_saved(&params["margin"])? {
                Arc::make_mut(&mut candidate).settings.title_safe = folder.project.settings.title_safe;
            }
            if let Some(pairs) = review["names"].as_object() {
                for (key, pair) in pairs {
                    let id = ItemId(key.parse().map_err(fail)?);
                    let saved = use_saved(&params["names"][key])?;
                    if pair["saved"] == pair["proposed"] {
                        continue;
                    }
                    if saved {
                        let saved_item = folder.project.item(id).ok_or_else(|| fail("edited item was removed"))?;
                        let item = Arc::make_mut(&mut candidate).item_mut(id).ok_or_else(|| fail("edited item was removed"))?;
                        item.name.clone_from(&saved_item.name);
                    } else if !selected.contains(&id) {
                        return Err(fail(format!("select item {} again before saving your name", id.0)));
                    }
                }
            }
        } else if answered {
            self.shared_mut()?.conflict = None;
            return Err(fail("the reviewed conflict has changed; use Save again"));
        }
        let saved = &self.folder()?.project;
        if self.shared_ref()?.reacquire.iter().any(|id| {
            bin.is_none_or(|b| saved.root.parent_of(*id) == Some(b) || candidate.root.parent_of(*id) == Some(b))
                && (saved.item(*id) != candidate.item(*id) || saved.root.parent_of(*id) != candidate.root.parent_of(*id))
        }) {
            return Err(fail("select your edited items again before saving the recovered draft"));
        }
        Ok(candidate)
    }

    pub(crate) fn close_shared_bin(&mut self, params: &Value) -> Result<Value> {
        if params.get("path").is_some() {
            return Err(fail("shared Save must target the open project"));
        }
        let mut tx = self.shared_transaction()?;
        let actor = self.shared_ref()?.id;
        let saved = self.editing_folder.as_ref().map_or(&self.project, |folder| &folder.project);
        let bin = super::super::bin_id(params, saved, &self.project)?;
        self.refresh_shared_for_discard((params["decision"] == "discard").then_some(bin))?;
        if params["decision"] == "save" && self.dirty_folder_bins().contains(&bin) {
            tx.check_save_access(actor, bin)?;
            self.check_moved_bins(&tx, actor, Some(bin))?;
        }
        match params["decision"].as_str() {
            Some("save") if self.shared_bin_list() => {
                if self.shared_ref()?.reacquire.iter().any(|id| self.project.root.parent_of(*id) == Some(bin)) {
                    return Err(fail("select your edited reel again before saving"));
                }
                self.save_warm(Some(bin))?;
            }
            Some("save") => {
                let candidate = self.reviewed_project(params, &tx.state.peers[&actor].selected, Some(bin))?;
                self.save_bin_candidate(params, candidate)?;
            }
            Some("discard") => {
                self.discard_bin(params)?;
                if let Some(folder) = self.warm_folder.as_mut().filter(|folder| folder.bin_list)
                    && let Some((owner, item)) = &folder.edited_item
                    && *owner == bin
                {
                    let id = item.id;
                    folder.edited_item = None;
                    self.shared_mut()?.reacquire.remove(&id);
                }
            }
            Some("clean") if !self.dirty_folder_bins().contains(&bin) && !self.bin_needs_cleanup(bin) => {}
            Some("clean") => return Err(fail("choose Save or Discard before closing this bin")),
            _ => return Err(fail("unknown bin close decision")),
        }
        self.shared_mut()?.conflict = None;
        self.update_shared_preview(&mut tx, Some(bin))
            .map_err(|e| fail(format!("the bin decision is complete; close again to release its selections: {e}")))?;
        self.state.project_selection.retain(|item| self.project.root.parent_of(*item) != Some(bin));
        Ok(json!({"closed":true,"bin":bin}))
    }

    pub(crate) fn save_shared_choices(&mut self, params: &Value) -> Result<Value> {
        if params.get("path").is_some() {
            return Err(fail("shared Save must target the open project"));
        }
        let mut tx = self.shared_transaction()?;
        self.refresh_shared_head()?;
        let id = self.shared_ref()?.id;
        self.check_moved_bins(&tx, id, None)?;
        for bin in self.dirty_folder_bins() {
            tx.check_save_access(id, bin)?;
        }
        if self.shared_bin_list() {
            if !self.shared_ref()?.reacquire.is_empty() {
                return Err(fail("select your edited reel again before saving"));
            }
            let saved = self.save_warm(None)?;
            self.publish_preview(&mut tx)?;
            return Ok(saved);
        }
        let candidate = self.reviewed_project(params, &tx.state.peers[&id].selected, None)?;
        let path = self.path.clone().ok_or_else(|| fail("missing shared project path"))?;
        let result = self.save_folder_project(&path, candidate)?;
        self.shared_mut()?.conflict = None;
        self.publish_preview(&mut tx)?;
        Ok(result)
    }
}
