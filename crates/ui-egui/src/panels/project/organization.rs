//! The project tab displays the folder directory. Opening an editorial bin uses
//! the same single-view lifecycle as opening it from project search.
use super::{Actions, FilmcraftApp, Inst, ProjectDialog, open_bin};
use crate::icons::{self, Icon};
use crate::panels::project_views::name_matches;
use crate::theme::Tokens;
use egui::{Align2, Rect, Sense, Stroke, pos2, vec2};
use filmcraft_project::{BinEntry, BinId, DirectoryEntry, ItemId};
use serde_json::json;

fn matching_items(app: &FilmcraftApp, bin: BinId, filter: &str) -> Vec<(ItemId, String)> {
    if filter.is_empty() {
        return Vec::new();
    }
    let Some(bin) = app.session.project.root.find_bin(bin) else { return Vec::new() };
    bin.children
        .iter()
        .filter_map(|entry| {
            let BinEntry::Item(id) = entry else { return None };
            let name = match app.session.shared_preview_item(*id) {
                Some(item) if filmcraft_engine::project_panel::listed(&app.session.project, item) => &item.name,
                #[cfg(not(target_arch = "wasm32"))]
                None => app.session.indexed_item_name(*id)?,
                _ => return None,
            };
            name_matches(name, filter).then(|| (*id, name.to_owned()))
        })
        .collect()
}

pub(super) fn visible_items(app: &FilmcraftApp, filter: &str) -> Vec<ItemId> {
    let directory = app.session.project.directory();
    let mut pending = vec![DirectoryEntry::Folder(directory.root)];
    let mut found = Vec::new();
    while let Some(entry) = pending.pop() {
        match entry {
            DirectoryEntry::Folder(id) => pending.extend(directory.folders[&id].children.iter().rev().copied()),
            DirectoryEntry::Bin(id) => found.extend(matching_items(app, id, filter).into_iter().map(|(id, _)| id)),
        }
    }
    found
}

pub(super) fn show(app: &mut FilmcraftApp, ui: &mut egui::Ui, actions: &mut Actions, filter: &str) {
    let directory = app.session.project.directory().into_owned();
    let selected = app.ui.project_panel.folder.filter(|id| directory.folders.contains_key(id)).unwrap_or(directory.root);
    let t = app.tokens;
    let font = super::font(app);
    let row_height = (font * 2.0).max(24.0);
    let rect = ui.available_rect_before_wrap();
    let type_x = rect.left() + rect.width() * 0.64;
    let (header, _) = ui.allocate_exact_size(vec2(rect.width(), (font * 1.8).max(20.0)), Sense::hover());
    for (x, label) in [(header.left() + 6.0, tl!("Name")), (type_x, tl!("Type"))] {
        ui.painter().text(pos2(x, header.center().y), Align2::LEFT_CENTER, label, Tokens::ui(font - 0.5), t.text_dim);
    }
    ui.painter().line_segment([header.left_bottom(), header.right_bottom()], Stroke::new(1.0, t.separator));
    egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
        ui.spacing_mut().item_spacing.y = 0.0;
        let mut alternate = false;
        let mut pending = vec![(DirectoryEntry::Folder(directory.root), 0)];
        while let Some((entry, depth)) = pending.pop() {
            let (id, name, is_folder) = match entry {
                DirectoryEntry::Folder(id) => {
                    let Some(f) = directory.folders.get(&id) else { continue };
                    if !filter.is_empty() || !app.ui.project_panel.collapsed_folders.contains(&id) {
                        pending.extend(f.children.iter().rev().map(|e| (*e, depth + 1)));
                    }
                    (id, f.name.clone(), true)
                }
                DirectoryEntry::Bin(id) => {
                    let Some(b) = app.session.project.root.find_bin(id) else { continue };
                    (id, b.name.clone(), false)
                }
            };
            let hits = if is_folder { Vec::new() } else { matching_items(app, id, filter) };
            if !filter.is_empty() && hits.is_empty() && !name_matches(&name, filter) {
                continue;
            }
            let kind_label = if is_folder { tl!("Folder") } else { tl!("Bin") };
            let kind = if is_folder { "folder" } else { "bin" };
            ui.push_id((kind, id.0), |ui| {
                let (row, r) = ui.allocate_exact_size(vec2(ui.available_width(), row_height), Sense::click_and_drag());
                let is_selected = is_folder && id == selected;
                r.widget_info(|| egui::WidgetInfo::selected(egui::Role::Button, true, is_selected, &name));
                if is_selected || r.hovered() || alternate {
                    let fill = if is_selected {
                        t.row_selected
                    } else if r.hovered() {
                        t.hover
                    } else {
                        t.row_alt
                    };
                    ui.painter().rect_filled(row, 0.0, fill);
                }
                alternate = !alternate;
                let mid = row.center().y;
                let left = row.left() + 6.0 + depth as f32 * 14.0;
                let names = Rect::from_min_max(row.min, pos2(type_x - 4.0, row.bottom())).intersect(ui.clip_rect());
                let painter = ui.painter().with_clip_rect(names);
                if is_folder && filter.is_empty() {
                    let closed = app.ui.project_panel.collapsed_folders.contains(&id);
                    let label = if closed { tlf!("Expand {name}", name) } else { tlf!("Collapse {name}", name) };
                    let hit = Rect::from_center_size(pos2(left + 8.0, mid), vec2(20.0, row_height)).intersect(names);
                    let toggle = ui.interact(hit, r.id.with("toggle"), Sense::click());
                    toggle.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, &label));
                    ui.ctx().accesskit_node_builder(toggle.id, |node| node.set_expanded(!closed));
                    app.auto.add_response(&format!("project.folder.{}.toggle", id.0), &toggle, &label);
                    icons::paint(
                        &painter,
                        Rect::from_center_size(hit.center(), vec2(12.0, 12.0)),
                        if closed { Icon::ChevronRight } else { Icon::ChevronDown },
                        t.text_dim,
                    );
                    crate::dock::paint_widget_focus(&painter, &toggle, &t);
                    if toggle.clicked() && !app.ui.project_panel.collapsed_folders.remove(&id) {
                        app.ui.project_panel.collapsed_folders.insert(id);
                    }
                }
                let local = !is_folder && app.ui.project_panel.tabs.iter().any(|tab| tab.bin == id.0);
                let open = local || (!is_folder && app.session.remote_exclusive_writer(id).is_some());
                let icon = if is_folder {
                    Icon::Folder
                } else if open {
                    Icon::BinOpen
                } else {
                    Icon::Bin
                };
                icons::paint(&painter, Rect::from_center_size(pos2(left + 27.0, mid), vec2(14.0, 14.0)), icon, crate::panels::project_views::BIN_COLOR);
                let face = if open { Tokens::semibold(font) } else { Tokens::ui(font) };
                painter.text(pos2(left + 40.0, mid), Align2::LEFT_CENTER, &name, face, t.text);
                let type_cell = Rect::from_min_max(pos2(type_x, row.top()), row.max);
                let details = kind_label.to_string();
                #[cfg(not(target_arch = "wasm32"))]
                let details = if !is_folder && let Some((state, _, writers)) = app.session.shared_bin_access(id) {
                    let status =
                        if app.session.shared_session_connected() { super::bin_views::access_label(state, &writers) } else { tl!("Disconnected").into() };
                    app.auto.add(&format!("project.bin.{}.access", id.0), type_cell.intersect(ui.clip_rect()), &status);
                    format!("{kind_label} · {status}")
                } else {
                    details
                };
                ui.painter().with_clip_rect(type_cell.intersect(ui.clip_rect())).text(
                    pos2(type_x, mid),
                    Align2::LEFT_CENTER,
                    &details,
                    Tokens::ui(font),
                    t.text_dim,
                );
                ui.ctx().accesskit_node_builder(r.id, |node| {
                    node.set_role(egui::accesskit::Role::TreeItem);
                    node.set_selected(is_selected);
                    if local {
                        node.set_description(tlf!("Open in this editor · {details}", details));
                    } else {
                        node.set_description(&details);
                    }
                    if is_folder {
                        node.set_expanded(!app.ui.project_panel.collapsed_folders.contains(&id));
                    }
                });
                crate::dock::paint_widget_focus(ui.painter(), &r, &t);
                if r.interact_rect.is_positive() {
                    app.auto.add_response(&format!("project.{kind}.{}", id.0), &r.clone().with_new_rect(r.interact_rect), &name);
                }
                r.dnd_set_drag_payload(entry);
                if is_folder && let Some(moving) = r.dnd_release_payload::<DirectoryEntry>() {
                    actions.push(("project.moveToFolder".into(), json!({"folder":id,"entry":*moving})));
                }
                if r.clicked() {
                    r.request_focus();
                    if is_folder {
                        super::bin_views::focus(app, None);
                        app.ui.project_panel.folder = Some(id);
                        if !filter.is_empty() {
                            let mut ancestor = entry;
                            app.ui.project_panel.collapsed_folders.remove(&id);
                            while let Some(parent) = directory.parent(ancestor) {
                                app.ui.project_panel.collapsed_folders.remove(&parent);
                                ancestor = DirectoryEntry::Folder(parent);
                            }
                            app.ui.project_search.clear();
                        }
                    } else {
                        match open_bin(app, Inst::Main, id.0, Some("openNewTab"), ui.input(|i| i.modifiers)) {
                            Ok(_) => app.ui.project_search.clear(),
                            Err(error) => app.ui.status = error,
                        }
                    }
                }
                if entry != DirectoryEntry::Folder(directory.root) {
                    r.context_menu(|ui| {
                        #[cfg(not(target_arch = "wasm32"))]
                        if !is_folder && app.session.shared_session_active() {
                            for (mode, label) in [("readOnly", tl!("Open Read-Only")), ("shared", tl!("Open Shared")), ("exclusive", tl!("Open Exclusive"))] {
                                if ui.button(label).clicked() {
                                    actions.push(("projectPanel.openBin".into(), json!({"bin":id,"how":"tab","access":mode})));
                                    ui.close();
                                }
                            }
                        }
                        ui.menu_button(tl!("Move to Folder"), |ui| {
                            for (&dest, folder) in &directory.folders {
                                if ui.button(&folder.name).clicked() {
                                    actions.push(("project.moveToFolder".into(), json!({"folder":dest,"entry":entry})));
                                    ui.close();
                                }
                            }
                        });
                    });
                }
            });
            for (item, name) in hits {
                ui.horizontal(|ui| {
                    ui.add_space(46.0 + (depth + 1) as f32 * 14.0);
                    let selected = app.session.state.project_selection.contains(&item);
                    let text = egui::RichText::new(&name).font(crate::panels::project_views::item_font(app, item, font));
                    let result = ui.selectable_label(selected, text);
                    crate::panels::project_views::describe_item_claim(app, ui, &result, item);
                    app.auto.add_response(&format!("project.item.{}", item.0), &result, &name);
                    if result.clicked() {
                        match open_bin(app, Inst::Main, id.0, Some("openNewTab"), ui.input(|i| i.modifiers)) {
                            Ok(_) => {
                                actions.push(("project.select".into(), json!({"items":[item]})));
                            }
                            Err(error) => app.ui.status = error,
                        }
                    }
                });
            }
        }
    });
}

pub(super) fn footer(app: &mut FilmcraftApp, ui: &mut egui::Ui) {
    let selected = selected_folder(app);
    ui.separator();
    ui.horizontal(|ui| {
        ui.add_space(6.0);
        for (label, command) in [(tl!("New Folder"), "file.newFolder"), (tl!("New Bin"), "file.newBin")] {
            let r = ui.add(egui::Button::new(label).frame(false));
            app.auto.add_response(command, &r, label);
            if r.clicked() {
                app.ui.project_panel.dialog = Some(ProjectDialog::DirectoryName { command: command.into(), parent: selected, name: String::new() });
            }
        }
        if ui.add(egui::Button::new(tl!("Rename Folder")).frame(false)).clicked()
            && let Some(folder) = app.session.project.directory().folders.get(&selected)
        {
            app.ui.project_panel.dialog =
                Some(ProjectDialog::DirectoryName { command: "project.renameFolder".into(), parent: selected, name: folder.name.clone() });
        }
    });
}

pub(crate) fn selected_folder(app: &FilmcraftApp) -> BinId {
    let dir = app.session.project.directory();
    app.ui.project_panel.folder.filter(|id| dir.folders.contains_key(id)).unwrap_or(dir.root)
}

pub(crate) fn choose_destination(app: &mut FilmcraftApp, command: &str, params: &mut serde_json::Value) -> bool {
    if app.engine_call || app.session.folder_revision().is_none() || !matches!(command, "file.import" | "file.newSequence") || !params["bin"].is_null() {
        return false;
    }
    let inst = super::destination_inst(app);
    if inst != Inst::Main {
        params["bin"] = json!(super::view_of(app, inst).bin);
        return false;
    }
    let parent = selected_folder(app);
    app.ui.project_panel.dialog = Some(ProjectDialog::ChooseBin { command: command.into(), params: params.take(), parent, name: String::new() });
    true
}
