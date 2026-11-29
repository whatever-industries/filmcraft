//! Apply only this participant's changed fields to the latest saved project.
use super::{Result, fail, registry::Preview};
use filmcraft_project::{ItemId, Project, ProjectItem};
use std::collections::{BTreeMap, BTreeSet};

fn field<T: Clone + PartialEq>(base: &T, own: &T, head: &mut T) -> Result<()> {
    if base != own {
        if head != base && head != own {
            return Err(fail("another editor saved a different value for this field"));
        }
        head.clone_from(own);
    }
    Ok(())
}

pub(super) fn preview(base: &Project, own: &Project) -> BTreeMap<ItemId, Preview> {
    let mut drafts = BTreeMap::new();
    for (id, item) in &own.items {
        let Some(old) = base.item(*id) else { continue };
        let mut patch = Preview {
            name: (old.name != item.name).then(|| item.name.clone()),
            label: (old.label != item.label || old.custom_label_color != item.custom_label_color).then_some((item.label, item.custom_label_color)),
            ..Default::default()
        };
        for key in old.metadata.keys().chain(item.metadata.keys()) {
            if old.metadata.get(key) != item.metadata.get(key) {
                patch.metadata.insert(key.clone(), item.metadata.get(key).cloned());
            }
        }
        if patch != Preview::default() {
            drafts.insert(*id, patch);
        }
    }
    drafts
}

pub(super) fn apply_preview(item: &mut ProjectItem, patch: &Preview) {
    if let Some(name) = &patch.name {
        item.name.clone_from(name);
    }
    if let Some((label, color)) = patch.label {
        item.label = label;
        item.custom_label_color = color;
    }
    for (key, value) in &patch.metadata {
        if let Some(value) = value {
            item.metadata.insert(key.clone(), value.clone());
        } else {
            item.metadata.remove(key);
        }
    }
}

#[derive(Clone, Default)]
pub(super) struct Conflicts {
    pub names: BTreeSet<ItemId>,
    pub margin: bool,
}

// Refresh keeps the editor's draft for fields that Save can resolve. Historical
// undo states have no resolution dialog, so they use the strict merge.
fn reviewable<T: Clone + PartialEq>(base: &T, own: &T, head: &mut T, conflicts: Option<&mut Conflicts>, record: impl FnOnce(&mut Conflicts)) -> Result<()> {
    if let Err(conflict) = field(base, own, head) {
        record(conflicts.ok_or(conflict)?);
        head.clone_from(own);
    }
    Ok(())
}

pub(super) fn project(base: &Project, own: &Project, latest: &Project, mut conflicts: Option<&mut Conflicts>) -> Result<Project> {
    let mut updated = latest.clone();
    // Only edits to existing bin items and project settings are qualified in the trial.
    let mut remainder = own.clone();
    field(&base.root, &own.root, &mut updated.root)?;
    if base.root != own.root {
        // Moving the last item out of a mixed legacy bin can materialize its directory.
        field(&base.modular_directory, &own.modular_directory, &mut updated.modular_directory)?;
        remainder.modular_directory.clone_from(&base.modular_directory);
    }
    remainder.root.clone_from(&base.root);
    remainder.items.clone_from(&base.items);
    remainder.settings.clone_from(&base.settings);
    if remainder != *base || base.items.keys().ne(own.items.keys()) {
        return Err(fail("shared Save supports edits to existing bin items and project settings"));
    }
    let mut old_settings = base.settings.clone();
    let mut new_settings = own.settings.clone();
    old_settings.title_safe = latest.settings.title_safe;
    new_settings.title_safe = latest.settings.title_safe;
    field(&old_settings, &new_settings, &mut updated.settings)?;
    reviewable(&base.settings.title_safe, &own.settings.title_safe, &mut updated.settings.title_safe, conflicts.as_deref_mut(), |c| c.margin = true)?;
    for (id, item) in &own.items {
        let old = &base.items[id];
        if old == item {
            continue;
        }
        if base.root.parent_of(*id) != latest.root.parent_of(*id) {
            return Err(fail("edited item moved to a different bin"));
        }
        let dest = updated.item_mut(*id).ok_or_else(|| fail("edited item was removed"))?;
        reviewable(&old.name, &item.name, &mut dest.name, conflicts.as_deref_mut(), |c| {
            c.names.insert(*id);
        })?;
        let mut label = (dest.label, dest.custom_label_color);
        field(&(old.label, old.custom_label_color), &(item.label, item.custom_label_color), &mut label)?;
        (dest.label, dest.custom_label_color) = label;
        field(&old.kind, &item.kind, &mut dest.kind)?;
        field(&old.split, &item.split, &mut dest.split)?;
        for key in old.metadata.keys().chain(item.metadata.keys()) {
            let mut value = dest.metadata.get(key).cloned();
            field(&old.metadata.get(key).cloned(), &item.metadata.get(key).cloned(), &mut value)?;
            if let Some(value) = value {
                dest.metadata.insert(key.clone(), value);
            } else {
                dest.metadata.remove(key);
            }
        }
    }
    Ok(updated)
}
