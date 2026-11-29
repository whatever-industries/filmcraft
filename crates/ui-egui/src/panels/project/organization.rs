//! The project tab displays the folder directory. Opening an editorial bin uses
//! the same single-view lifecycle as opening it from project search.
use super::{Actions, FilmcraftApp, Inst, ProjectDialog, open_bin};
use crate::icons::{self, Icon};
use crate::theme::Tokens;
use egui::{Align2, Rect, Sense, Stroke, pos2, vec2};
use filmcraft_project::{BinId, DirectoryEntry};
use serde_json::json;

pub(super) fn show(app: &mut FilmcraftApp, ui: &mut egui::Ui, actions: &mut Actions) {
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
    let footer_height = super::FOOTER_H + ui.spacing().item_spacing.y * 2.0;
    let list_height = (ui.available_height() - footer_height).max(0.0);
    egui::ScrollArea::vertical().max_height(list_height).auto_shrink([false, false]).show(ui, |ui| {
        ui.spacing_mut().item_spacing.y = 0.0;
        let mut alternate = false;
        let mut pending = vec![(DirectoryEntry::Folder(directory.root), 0)];
        while let Some((entry, depth)) = pending.pop() {
            let (id, name, is_folder) = match entry {
                DirectoryEntry::Folder(id) => {
                    let Some(f) = directory.folders.get(&id) else { continue };
                    if !app.ui.project_panel.collapsed_folders.contains(&id) {
                        pending.extend(f.children.iter().rev().map(|e| (*e, depth + 1)));
                    }
                    (id, f.name.clone(), true)
                }
                DirectoryEntry::Bin(id) => {
                    let Some(b) = app.session.project.root.find_bin(id) else { continue };
                    (id, b.name.clone(), false)
                }
            };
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
                if is_folder {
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
                let icon = if is_folder { Icon::Folder } else { Icon::Bin };
                icons::paint(&painter, Rect::from_center_size(pos2(left + 27.0, mid), vec2(14.0, 14.0)), icon, crate::panels::project_views::BIN_COLOR);
                painter.text(pos2(left + 40.0, mid), Align2::LEFT_CENTER, &name, Tokens::ui(font), t.text);
                let type_cell = Rect::from_min_max(pos2(type_x, row.top()), row.max);
                if !is_folder {
                    crate::panels::project_views::accept_bin_drop(app, ui, row, id.0, actions);
                }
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
                    node.set_description(&details);
                    if is_folder {
                        node.set_expanded(!app.ui.project_panel.collapsed_folders.contains(&id));
                    }
                });
                crate::dock::paint_widget_focus(ui.painter(), &r, &t);
                app.auto.add_response(&format!("project.{kind}.{}", id.0), &r, &name);
                if is_folder
                    && ui.rect_contains_pointer(r.rect)
                    && ui.input(|i| i.pointer.any_released())
                    && let Some(item) = crate::panels::dragged_project_item(ui)
                {
                    let selection = &app.session.state.project_selection;
                    let items = if selection.contains(&item) { selection.clone() } else { vec![item] };
                    crate::panels::clear_drag(ui);
                    app.ui.project_panel.dialog =
                        Some(ProjectDialog::ChooseBin { command: "project.moveToBin".into(), params: json!({"items":items}), parent: id, name: String::new() });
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
                    } else if let Err(e) = open_bin(app, Inst::Main, id.0, Some("openNewTab"), ui.input(|i| i.modifiers)) {
                        app.ui.status = e;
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
        }
    });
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
            && let Some(folder) = directory.folders.get(&selected)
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
