//! Resolve reviewed fields against the locked revision before publishing one global Save.
use super::{Result, Session, fail};
use filmcraft_project::{ItemId, Project};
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
        let folder = self.folder()?;
        let conflicts = &self.shared_ref()?.conflicts;
        let mut review = json!({"revision":folder.snapshot.revision()});
        let saved = &folder.project;
        for &id in &conflicts.names {
            if let Some((before, own)) = saved.item(id).zip(self.project.item(id))
                && before.name != own.name
            {
                review["names"][id.0.to_string()] = json!({"saved":before.name,"proposed":own.name});
            }
        }
        if conflicts.margin && saved.settings.title_safe != self.project.settings.title_safe {
            // Preserve the original margin-only automation contract.
            review["saved"] = json!(saved.settings.title_safe);
            review["proposed"] = json!(self.project.settings.title_safe);
        }
        Ok((review.get("names").is_some() || review.get("saved").is_some()).then_some(review))
    }

    fn reviewed_project(&mut self, params: &Value, selected: &BTreeSet<ItemId>) -> Result<Arc<Project>> {
        let mut candidate = self.project.clone();
        let review = self.save_review()?;
        let answered = ["revision", "margin", "names"].iter().any(|key| params.get(*key).is_some());
        if let Some(review) = review {
            if !answered || params["revision"] != review["revision"] || self.shared_ref()?.conflict.as_ref() != Some(&review) {
                self.shared_mut()?.conflict = Some(review);
                return Err(fail("review the saved and proposed names or margin before Save"));
            }
            let folder = self.folder()?;
            if review.get("saved").is_some() && use_saved(&params["margin"])? {
                Arc::make_mut(&mut candidate).settings.title_safe = folder.project.settings.title_safe;
            }
            for &id in &self.shared_ref()?.conflicts.names {
                let key = id.0.to_string();
                if review["names"].get(&key).is_none() {
                    continue;
                }
                if use_saved(&params["names"][&key])? {
                    let saved = folder.project.item(id).ok_or_else(|| fail("edited item was removed"))?;
                    let item = Arc::make_mut(&mut candidate).item_mut(id).ok_or_else(|| fail("edited item was removed"))?;
                    item.name.clone_from(&saved.name);
                } else if !selected.contains(&id) {
                    return Err(fail(format!("select item {} again before saving your name", id.0)));
                }
            }
        } else if answered {
            self.shared_mut()?.conflict = None;
            return Err(fail("the reviewed conflict has changed; use Save again"));
        }
        let saved = &self.folder()?.project;
        if self.shared_ref()?.reacquire.iter().any(|id| saved.item(*id) != candidate.item(*id)) {
            return Err(fail("select your edited items again before saving the recovered draft"));
        }
        Ok(candidate)
    }

    pub(crate) fn save_shared_choices(&mut self, params: &Value) -> Result<Value> {
        if params.get("path").is_some() {
            return Err(fail("shared Save must target the open project"));
        }
        let mut tx = self.shared_transaction()?;
        self.refresh_shared_head()?;
        let id = self.shared_ref()?.id;
        let candidate = self.reviewed_project(params, &tx.state.peers[&id].selected)?;
        let path = self.path.clone().ok_or_else(|| fail("missing shared project path"))?;
        let result = self.save_folder_project(&path, candidate)?;
        self.shared_mut()?.conflict = None;
        self.publish_preview(&mut tx)?;
        Ok(result)
    }
}
