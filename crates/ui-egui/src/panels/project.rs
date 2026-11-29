//! Project panel (M12.7): bins and items in List, Icon or Freeform view, with the breadcrumb, search
//! and selection count, the Preview Area, the footer (views, thumbnail size, Sort Icons, Automate to
//! Sequence, Find, New Bin, New Item, Clear) and the panel menu.
//!
//! View settings, columns, sorting and view presets are engine preferences
//! (`filmcraft_engine::project_panel`, `project.view.*`, `project.columns.*`, `project.viewPreset.*`);
//! Freeform positions are item metadata (`project.freeform.*`). This module keeps only what is on
//! screen: the bin shown in place, bins opened as tabs or floating panels, the inline rename, the
//! open dialog and the hover-scrubbed card ([`ProjectPanelUi`], `ui.set {"projectPanel": …}`).
//!
//! The views are drawn by `project_views`, the dialogs (Metadata Display…, view presets, Freeform
//! View Options…, Save Arrangement…) by `project_dialogs`.

pub(crate) mod bin_views;
pub(crate) mod organization;

use egui::{Align2, Color32, Rect, Sense, Stroke, pos2, vec2};
use filmcraft_engine::project_panel::{FontSize, ViewMode};
use filmcraft_project::{BinId, ItemId, ItemKind};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::FilmcraftApp;
use crate::icons::{self, Icon};
use crate::theme::Tokens;

pub use crate::panels::project_views::{item_icon, media_badge};

/// A bin opened in its own tab of the Project panel, or in a floating panel.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct BinTab {
    pub bin: u64,
    /// A floating panel (Open in New Window) rather than a tab.
    pub floating: bool,
    pub view: ViewMode,
    pub icon_size: f32,
    /// A sub-bin opened in place inside this tab.
    pub nav: Option<u64>,
}

impl Default for BinTab {
    fn default() -> Self {
        BinTab { bin: 0, floating: false, view: ViewMode::List, icon_size: 110.0, nav: None }
    }
}

/// Inline rename in progress: an item or a bin and the text typed so far.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Rename {
    pub item: Option<u64>,
    pub bin: Option<u64>,
    pub text: String,
    /// The panel instance editing (automation prefix: `project`, `projectBin.<k>`).
    pub panel: String,
}

/// The card under the pointer while Hover Scrub is on (I / O set its In / Out).
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Hover {
    pub item: u64,
    /// Media time under the pointer (ticks).
    pub time: i64,
    pub frame: u64,
}

/// Open Project panel dialog.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ProjectDialog {
    DirectoryName {
        command: String,
        parent: BinId,
        name: String,
    },
    ChooseBin {
        command: String,
        params: Value,
        parent: BinId,
        name: String,
    },
    /// Metadata Display…: the columns shown, in order, and the field filter.
    MetadataDisplay {
        columns: Vec<String>,
        filter: String,
    },
    /// Save As New View Preset.
    SavePresetAs {
        name: String,
    },
    /// Manage Saved View Presets: the selected slot (0-based) and its name being edited.
    ManagePresets {
        selected: usize,
        name: String,
    },
    /// Freeform View Options….
    FreeformOptions {
        options: filmcraft_engine::project_panel::FreeformOptions,
    },
    /// Freeform ▸ Save Arrangement…, with the canvas width (unscaled) its unplaced cards wrap at.
    SaveArrangement {
        name: String,
        bin: Option<u64>,
        width: Option<f64>,
    },
}

/// Frontend state of the Project panel (`UiState::project_panel`).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct ProjectPanelUi {
    /// The bin the Project panel shows in place (None = the project's root).
    pub bin: Option<u64>,
    pub folder: Option<BinId>,
    pub collapsed_folders: std::collections::BTreeSet<BinId>,
    /// Bins opened in new tabs (inside the Project panel) or new windows (floating).
    pub tabs: Vec<BinTab>,
    /// The tab shown in the Project panel: None = the project, else an index into `tabs`.
    pub active_tab: Option<usize>,
    /// The bin selected in the panel (rename, open).
    pub selected_bin: Option<u64>,
    /// The item a Shift-click selects a range from: the last one clicked without Shift.
    pub anchor: Option<u64>,
    pub rename: Option<Rename>,
    pub dialog: Option<ProjectDialog>,
    pub hover: Option<Hover>,
    /// List view column being resized and its width so far; the preference is written on release.
    #[serde(skip)]
    pub column_drag: Option<(String, f32)>,
    /// The Project panel's thumbnail size while its slider is dragged; written on release.
    #[serde(skip)]
    pub icon_size_drag: Option<f32>,
    /// Reveal in Project: the item whose row or card the panel scrolls into view the next time it
    /// draws its view (once; cleared after that draw).
    #[serde(skip)]
    pub reveal: Option<u64>,
}

/// Which panel instance a view belongs to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Inst {
    /// The Project panel itself.
    Main,
    /// A bin tab or floating bin panel (index into `ProjectPanelUi::tabs`).
    Tab(usize),
}

/// What one panel instance shows.
#[derive(Clone, Debug)]
pub struct View {
    pub inst: Inst,
    /// Automation id prefix (`project`, `projectBin.<k>`).
    pub prefix: String,
    pub bin: BinId,
    pub mode: ViewMode,
    pub icon_size: f32,
}

pub type Actions = Vec<(String, Value)>;

const HEADER_H: f32 = 26.0;
const FOOTER_H: f32 = 32.0;
const PREVIEW_H: f32 = 92.0;

fn valid_bin(app: &FilmcraftApp, b: Option<u64>) -> Option<BinId> {
    b.map(BinId).filter(|b| app.session.project.root.find_bin(*b).is_some())
}

/// The view of a panel instance.
pub fn view_of(app: &FilmcraftApp, inst: Inst) -> View {
    let root = app.session.project.root.id;
    match inst {
        Inst::Tab(k) if k < app.ui.project_panel.tabs.len() => {
            let tab = &app.ui.project_panel.tabs[k];
            View {
                inst,
                prefix: format!("projectBin.{k}"),
                bin: valid_bin(app, tab.nav).or(valid_bin(app, Some(tab.bin))).unwrap_or(root),
                mode: tab.view,
                icon_size: tab.icon_size,
            }
        }
        _ => {
            let v = &app.session.prefs.project_panel.view;
            View {
                inst: Inst::Main,
                prefix: "project".into(),
                bin: valid_bin(app, app.ui.project_panel.bin).unwrap_or(root),
                mode: v.mode,
                icon_size: app.ui.project_panel.icon_size_drag.unwrap_or(v.icon_size),
            }
        }
    }
}

/// The instance the Project panel shows now (its active tab).
pub fn shown_inst(app: &FilmcraftApp) -> Inst {
    match app.ui.project_panel.active_tab {
        Some(k) if app.ui.project_panel.tabs.get(k).is_some_and(|t| !t.floating) => Inst::Tab(k),
        _ => Inst::Main,
    }
}

/// Destination for a command invoked from a docked or floating modular bin.
pub(crate) fn destination_inst(app: &FilmcraftApp) -> Inst {
    bin_views::focused_index(app).map_or_else(|| shown_inst(app), Inst::Tab)
}

/// Text size of the panel (Font Size).
pub fn font(app: &FilmcraftApp) -> f32 {
    app.session.prefs.project_panel.view.font_size.points()
}

pub fn set_mode(app: &mut FilmcraftApp, inst: Inst, mode: ViewMode, actions: &mut Actions) {
    match inst {
        Inst::Main => actions.push(("project.view.set".into(), json!({"view": mode}))),
        Inst::Tab(k) => {
            if let Some(t) = app.ui.project_panel.tabs.get_mut(k) {
                t.view = mode;
            }
        }
    }
}

/// Show a bin in place in a panel instance (None = its top: the root or the tab's bin).
pub fn navigate(app: &mut FilmcraftApp, inst: Inst, bin: Option<u64>) {
    let root = app.session.project.root.id.0;
    if bin_views::modular(app) {
        if let Some(id) = bin {
            if let Err(error) = open_bin(app, inst, id, Some("openInPlace"), egui::Modifiers::NONE) {
                app.ui.status = error;
            }
        } else {
            app.ui.project_panel.active_tab = None;
            bin_views::focus(app, None);
        }
        app.ui.project_panel.selected_bin = None;
        return;
    }
    match inst {
        Inst::Main => app.ui.project_panel.bin = bin.filter(|b| *b != root),
        Inst::Tab(k) => {
            if let Some(t) = app.ui.project_panel.tabs.get_mut(k) {
                t.nav = bin.filter(|b| *b != t.bin);
            }
        }
    }
    app.ui.project_panel.selected_bin = None;
}

/// Open a bin as Settings ▸ General ▸ Bins says (`how`: `openInPlace` | `openNewTab` |
/// `openNewWindow`, or None for the double-click setting with these modifiers).
pub fn open_bin(app: &mut FilmcraftApp, inst: Inst, bin: u64, how: Option<&str>, mods: egui::Modifiers) -> Result<Value, String> {
    open_bin_with_access(app, inst, bin, how, mods, None)
}

fn open_bin_with_access(app: &mut FilmcraftApp, inst: Inst, bin: u64, how: Option<&str>, mods: egui::Modifiers, access: Option<&str>) -> Result<Value, String> {
    if bin_views::modular(app) && app.session.project.directory().parent(filmcraft_project::DirectoryEntry::Bin(BinId(bin))).is_none() {
        return Err(tl!("Choose an editorial bin").into());
    }
    #[cfg(not(target_arch = "wasm32"))]
    app.session.prepare_bin_view(BinId(bin)).map_err(|e| e.to_string())?;
    if app.session.project.root.find_bin(BinId(bin)).is_none() {
        return Err(format!("no bin {bin}"));
    }
    let g = &app.session.prefs.general;
    let explicit = how.is_some() || mods.command || mods.alt;
    let how = how.map(str::to_string).unwrap_or_else(|| {
        if mods.command {
            g.bins_cmd_double_click.clone()
        } else if mods.alt {
            g.bins_opt_double_click.clone()
        } else {
            g.bins_double_click.clone()
        }
    });
    if bin_views::modular(app) {
        if !matches!(how.as_str(), "openInPlace" | "openNewTab" | "openNewWindow") {
            return Err(format!("unknown bin open mode {how}"));
        }
        #[cfg(not(target_arch = "wasm32"))]
        if app.session.shared_session_active() {
            let mut params = json!({"bin":bin});
            if let Some(access) = access {
                params["access"] = access.into();
            }
            app.session.execute("project.setBinAccess", params).map_err(|e| e.to_string())?;
        } else if access.is_some() {
            return Err(tl!("Join the shared session to choose bin access.").into());
        }
        #[cfg(target_arch = "wasm32")]
        let _ = access;
        return bin_views::open(app, inst, bin, &how, explicit);
    }
    let pp = &mut app.ui.project_panel;
    let (view, icon_size) = (app.session.prefs.project_panel.view.mode, app.session.prefs.project_panel.view.icon_size);
    match how.as_str() {
        "openInPlace" => {
            navigate(app, inst, Some(bin));
            Ok(json!({"opened": "inPlace", "bin": bin}))
        }
        "openNewTab" | "openNewWindow" => {
            let floating = how == "openNewWindow";
            // an already open tab is brought forward
            if let Some(k) = pp.tabs.iter().position(|t| t.bin == bin && t.floating == floating) {
                if !floating {
                    pp.active_tab = Some(k);
                }
                return Ok(json!({"opened": if floating { "window" } else { "tab" }, "bin": bin, "tab": k}));
            }
            pp.tabs.push(BinTab { bin, floating, view, icon_size, nav: None });
            let k = pp.tabs.len() - 1;
            if !floating {
                pp.active_tab = Some(k);
            }
            Ok(json!({"opened": if floating { "window" } else { "tab" }, "bin": bin, "tab": k}))
        }
        other => Err(format!("unknown bin open mode `{other}`")),
    }
}

/// Close a bin tab or floating bin panel.
fn remove_tab(app: &mut FilmcraftApp, k: usize) {
    let pp = &mut app.ui.project_panel;
    if k >= pp.tabs.len() {
        return;
    }
    pp.tabs.remove(k);
    pp.active_tab = match pp.active_tab {
        Some(a) if a == k => None,
        Some(a) if a > k => Some(a - 1),
        a => a,
    };
}

/// Items of a panel instance in display order (keyboard navigation, Select All).
pub fn visible_items(app: &FilmcraftApp, inst: Inst) -> Vec<ItemId> {
    let filter = app.ui.project_search.to_ascii_lowercase();
    if bin_views::modular(app) && inst == Inst::Main {
        return organization::visible_items(app, &filter);
    }
    let v = view_of(app, inst);
    crate::panels::project_views::items_in_view(app, &v, &filter)
}

/// The command Select All (Cmd+A) runs with the Project panel focused: the items of the shown
/// bin, plus those of sub-bins twirled open in List view (`project.selectAll {bin, expanded}`).
/// Items in closed bins and in bins of other tabs stay unselected, as in Premiere (#456). While a
/// search filters the panel, exactly the rows it shows (`project.select {items}`).
pub fn select_all_command(app: &FilmcraftApp) -> (String, Value) {
    let inst = shown_inst(app);
    if !app.ui.project_search.is_empty() {
        let items: Vec<u64> = visible_items(app, inst).into_iter().map(|i| i.0).collect();
        return ("project.select".into(), json!({"items": items}));
    }
    let v = view_of(app, inst);
    let expanded: &[u64] = if v.mode == ViewMode::List { &app.ui.expanded_bins } else { &[] };
    ("project.selectAll".into(), json!({"bin": v.bin.0, "expanded": expanded}))
}

// ------------------------------------------------------------------------------------ panel

pub fn show(app: &mut FilmcraftApp, ui: &mut egui::Ui, rect: Rect) {
    let mut actions: Actions = Vec::new();
    let panel_rect = rect;
    let mut rect = rect;
    // bin tabs docked in the Project panel
    let docked: Vec<usize> = app.ui.project_panel.tabs.iter().enumerate().filter(|(_, t)| !t.floating).map(|(k, _)| k).collect();
    if !docked.is_empty() {
        let strip = Rect::from_min_size(rect.min, vec2(rect.width(), 24.0));
        if bin_views::modular(app) {
            let mut row = ui.new_child(egui::UiBuilder::new().max_rect(strip));
            egui::ScrollArea::horizontal().id_salt("modular-bin-tabs").auto_shrink([false, false]).show(&mut row, |ui| {
                let content = Rect::from_min_size(ui.cursor().min, strip.size());
                let width = tab_strip(app, ui, content, &docked);
                ui.set_min_size(vec2(width, strip.height()));
            });
        } else {
            tab_strip(app, ui, strip, &docked);
        }

        rect.min.y = strip.max.y;
    }
    let inst = shown_inst(app);
    let v = view_of(app, inst);
    body(app, ui, rect, &v, &mut actions);
    reject_unhandled_bin_drop(app, ui, panel_rect);
    run(app, ui.ctx(), actions);
}

fn tab_strip(app: &mut FilmcraftApp, ui: &mut egui::Ui, strip: Rect, docked: &[usize]) -> f32 {
    let t = app.tokens;
    ui.painter().line_segment([strip.left_bottom(), strip.right_bottom()], Stroke::new(1.0, t.separator));
    let mut x = strip.min.x + 6.0;
    let active = shown_inst(app);
    let mut entries: Vec<(Option<usize>, String)> = vec![(None, tlf!("Project: {name}", name = app.session.project.name))];
    for k in docked {
        let name = app.session.project.root.find_bin(BinId(app.ui.project_panel.tabs[*k].bin)).map(|b| b.name.clone()).unwrap_or_default();
        let name = bin_views::label(app, app.ui.project_panel.tabs[*k].bin, &name);
        entries.push((Some(*k), tlf!("Bin: {name}", name)));
    }
    let mut close = None;
    for (k, label) in entries {
        let g = ui.painter().layout_no_wrap(label.clone(), Tokens::ui(11.5), t.text);
        let bin = k.map(|k| app.ui.project_panel.tabs[k].bin);
        let lock = bin.and_then(|bin| app.session.remote_exclusive_writer(BinId(bin))).map(|owner| tlf!("Read-only · Exclusive access held by {owner}", owner));
        let w = g.size().x + if k.is_some() { 30.0 } else { 16.0 } + if lock.is_some() { 18.0 } else { 0.0 };
        let r = Rect::from_min_size(pos2(x, strip.min.y + 2.0), vec2(w, strip.height() - 4.0));
        let is_active = match (k, active) {
            (None, Inst::Main) => true,
            (Some(a), Inst::Tab(b)) => a == b,
            _ => false,
        };
        let id = k.map_or("project.tab.project".to_string(), |k| format!("project.tab.{k}"));
        let resp = ui.interact(r, egui::Id::unique(&id), Sense::click());
        resp.widget_info(|| egui::WidgetInfo::selected(egui::Role::Tab, true, is_active, &label));
        ui.ctx().accesskit_node_builder(resp.id, |node| {
            node.set_role(egui::accesskit::Role::Tab);
            node.set_selected(is_active);
            if let Some(description) = &lock {
                node.set_description(description);
            }
        });
        if app.bin_views.bring_forward == Some(bin.unwrap_or(app.session.project.root.id.0)) {
            ui.scroll_to_rect(r, None);
            resp.request_focus();
            app.bin_views.bring_forward = None;
        }
        app.auto.add(&id, r, &label);
        if is_active || resp.hovered() {
            ui.painter().rect_filled(r, 3.0, if is_active { t.pressed } else { t.hover });
        }
        ui.painter().galley(pos2(r.min.x + 8.0, r.center().y - g.size().y / 2.0), g, if is_active { t.tab_text_active } else { t.tab_text });
        if let Some(description) = lock {
            let icon = Rect::from_center_size(pos2(r.max.x - 31.0, r.center().y), vec2(14.0, 14.0));
            icons::paint(ui.painter(), icon, Icon::Lock, t.danger);
            app.auto.add(&format!("{id}.lock"), icon, &description);
            resp.clone().on_hover_text(description);
        }
        crate::dock::paint_widget_focus(ui.painter(), &resp, &t);
        if resp.clicked() {
            bin_views::focus(app, bin);
            app.ui.project_panel.active_tab = k;
        }
        if let Some(k) = k {
            let cr = Rect::from_center_size(pos2(r.max.x - 11.0, r.center().y), vec2(12.0, 12.0));
            let cresp = ui.interact(cr, egui::Id::unique(("ptab-close", k)), Sense::click()).on_hover_text(tl!("Close"));
            let close_name = tlf!("Close {label}", label);
            cresp.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, &close_name));
            crate::dock::paint_widget_focus(ui.painter(), &cresp, &t);
            app.auto.add(&format!("project.tab.{k}.close"), cr, &close_name);
            icons::paint(ui.painter(), cr.shrink(2.0), Icon::Close, if cresp.hovered() { t.text } else { t.text_dim });
            if cresp.clicked() || resp.middle_clicked() {
                close = Some(k);
            }
        }
        x = r.max.x + 4.0;
    }
    if let Some(k) = close {
        let _ = bin_views::request_close(app, k);
    }
    x - strip.min.x
}

/// Floating bin panels (Open in New Window); drawn every frame by the panel layer.
pub fn floating(app: &mut FilmcraftApp, ctx: &egui::Context) {
    let n = app.ui.project_panel.tabs.len();
    let mut close = None;
    let mut actions: Actions = Vec::new();
    for k in 0..n {
        if !app.ui.project_panel.tabs[k].floating {
            continue;
        }
        let name = app.session.project.root.find_bin(BinId(app.ui.project_panel.tabs[k].bin)).map(|b| b.name.clone());
        let Some(name) = name else {
            close = Some(k);
            continue;
        };
        let mut open = true;
        let root = app.ui.project_panel.tabs[k].bin == app.session.project.root.id.0;
        let bin = app.ui.project_panel.tabs[k].bin;
        let name = bin_views::label(app, bin, &name);
        let window_id = if bin_views::modular(app) { egui::Id::unique(("folder-bin-window", bin)) } else { egui::Id::unique(("bin-window", k)) };
        let mut title = egui::Atoms::new(if root { tlf!("Project: {name}", name = app.session.project.name) } else { tlf!("Bin: {name}", name) });
        let lock = app.session.remote_exclusive_writer(BinId(bin)).map(|owner| tlf!("Read-only · Exclusive access held by {owner}", owner));
        if lock.is_some() {
            let color = app.tokens.danger;
            title.push_right(egui::Atom::paint(vec2(14.0, 14.0), move |ui, args| icons::paint(ui.painter(), args.rect, Icon::Lock, color)));
        }
        let response =
            egui::Window::new(title).id(window_id).open(&mut open).default_size(vec2(520.0, 360.0)).min_size(vec2(320.0, 220.0)).collapsible(false).show(
                ctx,
                |ui| {
                    let r = ui.available_rect_before_wrap();
                    let r = Rect::from_min_size(r.min, vec2(r.width().max(320.0), r.height().max(220.0)));
                    ui.allocate_rect(r, Sense::hover());
                    let v = view_of(app, Inst::Tab(k));
                    app.auto.add(&format!("projectBin.{k}.window"), r, &name);
                    let mut child = ui.new_child(egui::UiBuilder::new().max_rect(r).id_salt(("bin-window-body", k)));
                    child.set_clip_rect(r);
                    body(app, &mut child, r, &v, &mut actions);
                    reject_unhandled_bin_drop(app, &child, r);
                },
            );
        if let Some(window) = response {
            if let Some(description) = &lock {
                ctx.accesskit_node_builder(window.response.id, |node| node.set_description(description));
            }
            if app.bin_views.bring_forward == Some(bin) {
                ctx.move_to_top(window.response.layer_id);
                ctx.memory_mut(|m| m.request_focus(egui::Id::unique((&format!("projectBin.{k}"), "up"))));
                app.bin_views.bring_forward = None;
            }
            if window.response.contains_pointer() && ctx.input(|i| i.pointer.any_pressed()) {
                bin_views::focus(app, Some(bin));
            }
        }
        if !open {
            close = Some(k);
        }
    }
    if let Some(k) = close {
        let _ = bin_views::request_close(app, k);
    }
    run(app, ctx, actions);
}

fn run(app: &mut FilmcraftApp, ctx: &egui::Context, actions: Actions) {
    for (cmd, p) in actions {
        if let Err(e) = crate::menus::invoke(app, ctx, &cmd, p) {
            app.ui.status = e;
        }
    }
}

fn reject_unhandled_bin_drop(app: &mut FilmcraftApp, ui: &egui::Ui, rect: Rect) {
    if bin_views::modular(app) && ui.rect_contains_pointer(rect) && ui.input(|i| i.pointer.any_released()) && crate::panels::dragged_project_item(ui).is_some()
    {
        crate::panels::project_views::reject_item_drop(app, ui);
    }
}

/// One panel instance: breadcrumb, search, Preview Area, the view, footer.
fn body(app: &mut FilmcraftApp, ui: &mut egui::Ui, rect: Rect, v: &View, actions: &mut Actions) {
    let directory = bin_views::modular(app) && v.inst == Inst::Main;
    #[cfg(not(target_arch = "wasm32"))]
    let rect = if directory { rect } else { bin_views::access_bar(app, ui, rect, v, actions) };
    let t = app.tokens;
    let pre = v.prefix.clone();
    if bin_views::modular(app) && ui.rect_contains_pointer(rect) && ui.input(|i| i.pointer.any_pressed()) {
        bin_views::focus(app, (!directory).then_some(v.bin.0));
    }
    // breadcrumb: up one level, project file and bin path
    let head = Rect::from_min_size(rect.min + vec2(8.0, 2.0), vec2(rect.width() - 16.0, HEADER_H - 2.0));
    let root_id = app.session.project.root.id;
    let top = match v.inst {
        Inst::Main => root_id,
        Inst::Tab(k) => BinId(app.ui.project_panel.tabs[k].bin),
    };
    let up = Rect::from_min_size(pos2(head.min.x, head.center().y - 11.0), vec2(24.0, 22.0));
    let up_resp = ui.interact(up, egui::Id::unique((&pre, "up")), Sense::click()).on_hover_text(tl!("Up one level"));
    app.auto.add(&format!("{pre}.up"), up, "Up one level");
    if app.bin_views.bring_forward == Some(root_id.0) && v.bin == root_id {
        up_resp.request_focus();
        app.bin_views.bring_forward = None;
    }
    up_resp.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, tl!("Up one level")));
    crate::dock::paint_widget_focus(ui.painter(), &up_resp, &t);
    let can_up = if directory { organization::selected_folder(app) != root_id } else { v.bin != top || bin_views::modular(app) };
    // a bordered button while there is a level to go up to, so it reads as clickable
    if can_up {
        ui.painter().rect_filled(up, 3.0, if up_resp.hovered() { t.hover } else { t.field_bg });
        ui.painter().rect_stroke(up, 3.0, Stroke::new(1.0, t.field_border), egui::StrokeKind::Inside);
    }
    icons::paint(ui.painter(), Rect::from_center_size(up.center(), vec2(14.0, 14.0)), Icon::ArrowUp, if can_up { t.text } else { t.text_faint });
    if up_resp.clicked() && can_up {
        go_up(app, v);
    }
    let extension = if bin_views::modular(app) { "fcmod" } else { "fcproj" };
    let mut crumb = format!("{}.{extension}", app.session.project.name);
    let path = if bin_views::modular(app) {
        let dir = app.session.project.directory();
        let mut path = Vec::new();
        let mut entry = if directory {
            let folder = organization::selected_folder(app);
            if folder != dir.root {
                path.push(dir.folders[&folder].name.clone());
            }
            filmcraft_project::DirectoryEntry::Folder(folder)
        } else {
            if let Some(b) = app.session.project.root.find_bin(v.bin) {
                path.push(b.name.clone());
            }
            filmcraft_project::DirectoryEntry::Bin(v.bin)
        };
        while let Some(parent) = dir.parent(entry) {
            if parent == dir.root {
                break;
            }
            path.push(dir.folders[&parent].name.clone());
            entry = filmcraft_project::DirectoryEntry::Folder(parent);
        }
        path.reverse();
        path
    } else {
        bin_path(&app.session.project.root, v.bin)
    };
    for b in path {
        crumb.push_str(" / ");
        crumb.push_str(&b);
    }
    let fs = font(app);
    let cr = ui.painter().with_clip_rect(head);
    cr.text(pos2(up.max.x + 8.0, head.center().y), Align2::LEFT_CENTER, &crumb, Tokens::ui(fs - 0.5), t.text_dim);
    app.auto.add(&format!("{pre}.breadcrumb"), head, &crumb);

    // search row: field, Find, item count
    let row = Rect::from_min_size(pos2(rect.min.x + 8.0, head.max.y + 2.0), vec2(rect.width() - 16.0, 24.0));
    let sw = (row.width() * 0.45).clamp(80.0, 240.0);
    let search_rect = Rect::from_min_size(row.min, vec2(sw, 22.0));
    let mut child = ui.new_child(egui::UiBuilder::new().max_rect(search_rect).id_salt((&pre, "search")));
    let mut q = app.ui.project_search.clone();
    crate::widgets::search_field(&mut child, &mut q, tl!("Search"), search_rect.width(), &t);
    app.ui.project_search = q;
    app.auto.add(&format!("{pre}.search"), search_rect, "Search");
    let find = Rect::from_min_size(pos2(search_rect.max.x + 8.0, row.min.y), vec2(24.0, 22.0));
    let fr = ui.interact(find, egui::Id::unique((&pre, "find")), Sense::click()).on_hover_text(tl!("Find…"));
    app.auto.add(&format!("{pre}.find"), find, "Find…");
    if fr.hovered() {
        ui.painter().rect_filled(find, 3.0, t.hover);
    }
    icons::paint(ui.painter(), find.shrink(4.0), Icon::Search, t.icon);
    if fr.clicked() {
        actions.push(("edit.find".into(), json!({})));
    }
    let filter = app.ui.project_search.to_ascii_lowercase();
    let total = count_items(app, v.bin);
    let sel = app.session.state.project_selection.len();
    let count = if sel > 0 { tlf!("{sel} of {total} items selected", sel, total) } else { tlf!("{total} items", total) };
    ui.painter().text(pos2(row.max.x, row.center().y - 1.0), Align2::RIGHT_CENTER, &count, Tokens::ui(fs - 1.0), t.text_dim);
    app.auto.add(&format!("{pre}.count"), Rect::from_min_max(pos2(row.max.x - 160.0, row.min.y), row.max), &count);

    let mut y = row.max.y + 6.0;
    if app.session.prefs.project_panel.preview_area {
        let pr = Rect::from_min_size(pos2(rect.min.x + 8.0, y), vec2(rect.width() - 16.0, PREVIEW_H));
        preview_area(app, ui, pr, &pre);
        y = pr.max.y + 6.0;
    }
    let content = Rect::from_min_max(pos2(rect.min.x + 4.0, y), pos2(rect.max.x - 4.0, rect.max.y - FOOTER_H));
    ui.painter().rect_filled(content, 4.0, t.panel_bg.gamma_multiply(0.92));
    let mut cui = ui.new_child(egui::UiBuilder::new().max_rect(content).id_salt((&pre, "content")));
    cui.set_clip_rect(content.intersect(ui.clip_rect()));
    if directory {
        organization::show(app, &mut cui, actions, &filter);
        let bar = Rect::from_min_max(pos2(rect.min.x, rect.max.y - FOOTER_H), rect.max);
        let mut toolbar = ui.new_child(egui::UiBuilder::new().max_rect(bar).id_salt("directory-actions"));
        organization::footer(app, &mut toolbar);
        return;
    }
    #[cfg(not(target_arch = "wasm32"))]
    if app.session.shared_bin_list() {
        crate::panels::project_views::bin_contents_drop(app, &cui, content, v, actions);
        egui::ScrollArea::vertical().show(&mut cui, |ui| {
            if let Some(bin) = app.session.project.root.find_bin(v.bin) {
                for entry in &bin.children {
                    let filmcraft_project::BinEntry::Item(id) = entry else { continue };
                    let Some(name) = app.session.bin_listing_name(*id) else { continue };
                    if !crate::panels::project_views::name_matches(name, &filter) {
                        continue;
                    }
                    let selected = app.session.state.project_selection.contains(id);
                    let text = egui::RichText::new(name).font(crate::panels::project_views::item_font(app, *id, fs));
                    let response = ui.selectable_label(selected, text);
                    crate::panels::project_views::describe_item_claim(app, ui, &response, *id);
                    app.auto.add_response(&format!("{pre}.item.{}", id.0), &response, name);
                    if response.clicked() || response.double_clicked() {
                        response.request_focus();
                        actions.push(("project.select".into(), json!({"items":[id]})));
                        if app.session.bin_listing_is_sequence(*id) && (response.double_clicked() || ui.input(|i| i.key_pressed(egui::Key::Enter))) {
                            actions.push(("sequence.open".into(), json!({"item":id})));
                        }
                    }
                }
            }
        });
        return;
    }
    match v.mode {
        ViewMode::List => crate::panels::project_views::list_view(app, &mut cui, content, v, &filter, actions),
        ViewMode::Icon => crate::panels::project_views::icon_view(app, &mut cui, content, v, &filter, actions),
        ViewMode::Freeform => crate::panels::project_views::freeform_view(app, &mut cui, content, v, &filter, actions),
    }
    // a revealed item the view did not draw (hidden from the panel) is not scrolled to later
    if v.inst == Inst::Main {
        app.ui.project_panel.reveal = None;
    }
    footer(app, ui, Rect::from_min_max(pos2(rect.min.x, rect.max.y - FOOTER_H), rect.max), v, actions);
}

fn go_up(app: &mut FilmcraftApp, view: &View) {
    if bin_views::modular(app) {
        let dir = app.session.project.directory();
        let entry = if view.inst == Inst::Main {
            filmcraft_project::DirectoryEntry::Folder(app.ui.project_panel.folder.unwrap_or(dir.root))
        } else {
            filmcraft_project::DirectoryEntry::Bin(view.bin)
        };
        app.ui.project_panel.folder = dir.parent(entry);
        navigate(app, view.inst, None);
    } else {
        let parent = parent_bin(&app.session.project.root, view.bin);
        navigate(app, view.inst, parent.map(|b| b.0));
    }
}

fn bin_path(root: &filmcraft_project::Bin, target: BinId) -> Vec<String> {
    fn walk(b: &filmcraft_project::Bin, target: BinId, path: &mut Vec<String>) -> bool {
        for c in &b.children {
            if let filmcraft_project::BinEntry::Bin(sub) = c {
                path.push(sub.name.clone());
                if sub.id == target || walk(sub, target, path) {
                    return true;
                }
                path.pop();
            }
        }
        false
    }
    let mut p = Vec::new();
    if root.id != target {
        walk(root, target, &mut p);
    }
    p
}

/// The bin containing bin `id` (None at the root).
pub fn parent_bin(root: &filmcraft_project::Bin, id: BinId) -> Option<BinId> {
    for c in &root.children {
        if let filmcraft_project::BinEntry::Bin(b) = c {
            if b.id == id {
                return Some(root.id);
            }
            if let Some(p) = parent_bin(b, id) {
                return Some(p);
            }
        }
    }
    None
}

fn count_items(app: &FilmcraftApp, bin: BinId) -> usize {
    let mut ids = Vec::new();
    if let Some(b) = app.session.project.root.find_bin(bin) {
        b.all_items(&mut ids);
    }
    #[cfg(not(target_arch = "wasm32"))]
    if app.session.shared_bin_list() {
        return ids.iter().filter(|id| app.session.bin_listing_name(**id).is_some()).count();
    }
    ids.iter().filter(|i| app.session.project.item(**i).is_some_and(|it| filmcraft_engine::project_panel::listed(&app.session.project, it))).count()
}

/// Preview Area: the selected item's poster frame and its properties.
fn preview_area(app: &mut FilmcraftApp, ui: &mut egui::Ui, r: Rect, pre: &str) {
    let t = app.tokens;
    ui.painter().rect_filled(r, 4.0, t.tl_header_bg);
    app.auto.add(&format!("{pre}.previewArea"), r, "Preview Area");
    let Some(id) = app.session.state.project_selection.first().copied() else {
        ui.painter().text(r.center(), Align2::CENTER_CENTER, tl!("Select an item to preview it"), Tokens::ui(11.0), t.text_faint);
        return;
    };
    let Some(it) = app.session.project.item(id).cloned() else { return };
    let th = Rect::from_min_size(r.min + vec2(6.0, 6.0), vec2((r.height() - 12.0) * 16.0 / 9.0, r.height() - 12.0));
    ui.painter().rect_filled(th, 2.0, Color32::from_gray(10));
    let ctx = ui.ctx().clone();
    let poster = filmcraft_engine::keyboard::poster_frame(&it).unwrap_or(filmcraft_time::Tick(it.duration().0 / 3));
    if let Some((tex, sz)) = app.thumbnail(&ctx, id, quantize(poster), 160) {
        ui.painter().image(tex, crate::panels::monitor::fit(th, sz.x, sz.y), Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)), Color32::WHITE);
    } else {
        icons::paint(ui.painter(), Rect::from_center_size(th.center(), vec2(24.0, 24.0)), item_icon(&it.kind), t.text_faint);
    }
    let p = &app.session.project;
    let col = |c: &str| filmcraft_engine::project_panel::cell(p, &it, c).0;
    let (vu, au) = filmcraft_engine::project_panel::usage(p, id);
    let lines = [
        it.name.clone(),
        format!("{}{}", crate::i18n::t(it.type_label()), if it.has_video() { format!(", {}", col("Video Info")) } else { String::new() }),
        [col("Media Duration"), col("Frame Rate")].into_iter().filter(|s| !s.is_empty()).collect::<Vec<_>>().join(", "),
        col("Audio Info"),
        tlf!("Video Usage: {vu}  Audio Usage: {au}", vu, au),
    ];
    let mut y = r.min.y + 12.0;
    for (i, l) in lines.iter().enumerate() {
        if l.is_empty() {
            continue;
        }
        let f = if i == 0 { Tokens::semibold(12.0) } else { Tokens::ui(11.0) };
        ui.painter().with_clip_rect(r).text(pos2(th.max.x + 10.0, y), Align2::LEFT_CENTER, l, f, if i == 0 { t.text } else { t.text_dim });
        y += 15.0;
    }
}

/// Thumbnail times are cached on a quarter-second grid.
pub fn quantize(t: filmcraft_time::Tick) -> filmcraft_time::Tick {
    let q = filmcraft_time::TICKS_PER_SECOND / 4;
    filmcraft_time::Tick((t.0 / q) * q)
}

fn footer(app: &mut FilmcraftApp, ui: &mut egui::Ui, bar: Rect, v: &View, actions: &mut Actions) {
    let t = app.tokens;
    let pre = &v.prefix;
    let mut x = bar.min.x + 6.0;
    for (icon, mode, tip) in [
        (Icon::ListView, ViewMode::List, tl!("List View")),
        (Icon::IconView, ViewMode::Icon, tl!("Icon View")),
        (Icon::Freeform, ViewMode::Freeform, tl!("Freeform View")),
    ] {
        let r = Rect::from_min_size(pos2(x, bar.min.y + 5.0), vec2(26.0, 22.0));
        let resp = ui.interact(r, egui::Id::unique((pre, "pv", tip)), Sense::click()).on_hover_text(tip);
        app.auto.add(&format!("{pre}.view.{mode:?}"), r, tip);
        if v.mode == mode {
            ui.painter().rect_filled(r, 4.0, t.pressed);
        } else if resp.hovered() {
            ui.painter().rect_filled(r, 4.0, t.hover);
        }
        icons::paint(ui.painter(), r.shrink(5.0), icon, if v.mode == mode { t.icon_active } else { t.icon });
        if resp.clicked() {
            set_mode(app, v.inst, mode, actions);
        }
        x += 28.0;
    }
    // thumbnail size: in UI state while dragging, saved on release (had the drag changed the
    // preferences already, the command would see nothing new and not write preferences.json)
    let sw = (bar.width() - 300.0).clamp(40.0, 120.0);
    let sr = Rect::from_min_size(pos2(x + 8.0, bar.min.y + 8.0), vec2(sw, 16.0));
    let mut sz = v.icon_size;
    // it sizes Icon view's cards, the Freeform canvas and List view's thumbnails (#3774): a List
    // without thumbnails has nothing for it to size
    let mut sui = ui.new_child(egui::UiBuilder::new().max_rect(sr).id_salt((pre, "zoom")));
    if v.mode == ViewMode::List && !app.session.prefs.project_panel.thumbnails {
        sui.disable();
    }
    let resp = crate::widgets::accessible_name(sui.put(sr, egui::Slider::new(&mut sz, 48.0..=400.0).show_value(false)), tl!("Zoom"));
    app.auto.add(&format!("{pre}.iconSize"), sr, "Zoom");
    // a drag ended by Escape goes back to the size it started from (#580)
    let orig_id = egui::Id::unique((pre, "icon-size-before-drag"));
    let escaped = crate::framework::escape_cancels_drag(ui.ctx(), &resp, orig_id, v.icon_size, &mut sz);
    if sz != v.icon_size {
        match v.inst {
            Inst::Main => app.ui.project_panel.icon_size_drag = Some(sz),
            Inst::Tab(k) => app.ui.project_panel.tabs[k].icon_size = sz,
        }
    }
    if v.inst == Inst::Main && (resp.drag_stopped() || (resp.changed() && !resp.dragged())) {
        app.ui.project_panel.icon_size_drag = None;
        if !escaped {
            actions.push(("project.view.set".into(), json!({"iconSize": sz})));
        }
    }
    x = sr.max.x + 6.0;
    // Sort Icons (Icon view)
    if v.mode == ViewMode::Icon {
        let r = Rect::from_min_size(pos2(x, bar.min.y + 5.0), vec2(24.0, 22.0));
        let resp = ui.interact(r, egui::Id::unique((pre, "sortIcons")), Sense::click()).on_hover_text(tl!("Sort Icons"));
        app.auto.add(&format!("{pre}.sortIcons"), r, "Sort Icons");
        if resp.hovered() {
            ui.painter().rect_filled(r, 3.0, t.hover);
        }
        icons::paint(ui.painter(), r.shrink(5.0), Icon::SortIcons, t.icon);
        egui::Popup::menu(&resp).show(|ui| sort_icons_menu(app, ui, pre, actions));
    }
    let mut rx = bar.max.x - 6.0;
    // Clear needs a selection, and Automate to Sequence asks its command (an open sequence and a
    // selected clip), as the ≡ menu does (#2106)
    let clear = crate::panels::project_views::clear_params(&app.session.state.project_selection, app.ui.project_panel.selected_bin);
    let automate = app.session.is_enabled("clip.automateToSequence");
    for (icon, id, tip) in [
        (Icon::Trash, "project.delete", tl!("Clear (Delete)")),
        (Icon::NewItem, "new-item", tl!("New Item")),
        (Icon::Folder, "file.newBin", tl!("New Bin")),
        (Icon::Search, "find", tl!("Find")),
        (Icon::Automate, "clip.automateToSequence", tl!("Automate to Sequence")),
    ] {
        let r = Rect::from_min_size(pos2(rx - 24.0, bar.min.y + 5.0), vec2(24.0, 22.0));
        let enabled = match id {
            "project.delete" => clear.is_some(),
            "clip.automateToSequence" => automate,
            _ => true,
        };
        let resp = ui.interact(r, egui::Id::unique((pre, "pb", id)), Sense::click()).on_hover_text(tip);
        app.auto.add(&format!("{pre}.button.{id}"), r, tip);
        if resp.hovered() && enabled {
            ui.painter().rect_filled(r, 3.0, t.hover);
        }
        icons::paint(ui.painter(), r.shrink(5.0), icon, if enabled { t.icon } else { t.text_faint });
        if id == "new-item" {
            // a clip dropped here makes a sequence that matches it, as in Premiere (#2855)
            if let Some(item) = crate::panels::dragged_panel_item(ui)
                && ui.rect_contains_pointer(r)
            {
                ui.painter().rect_stroke(r, 3.0, Stroke::new(1.5, app.tokens.accent), egui::StrokeKind::Inside);
                if ui.input(|i| i.pointer.any_released()) {
                    let items: Vec<u64> = crate::panels::dragged_selection(app, item).iter().map(|i| i.0).collect();
                    actions.push(("file.newSequenceFromClip".into(), json!({"items": items})));
                    crate::panels::clear_drag(ui);
                }
            }
            let bin = (v.bin != app.session.project.root.id).then_some(v.bin.0);
            egui::Popup::menu(&resp).show(|ui| new_item_menu(app, ui, pre, bin, actions));
        } else if resp.clicked() && enabled {
            match id {
                "find" => actions.push(("edit.find".into(), json!({}))),
                "file.newBin" => {
                    let parent = (v.bin != app.session.project.root.id).then_some(v.bin.0);
                    actions.push(("file.newBin".into(), json!({"parent": parent, "panel": pre})));
                }
                "project.delete" => {
                    if let Some(p) = clear.clone() {
                        app.ui.project_panel.rename = None;
                        actions.push((id.into(), p));
                    }
                }
                _ => actions.push((id.into(), json!({}))),
            }
        }
        rx -= 28.0;
    }
}

pub const NEW_ITEMS: [(&str, &str); 8] = [
    ("Sequence…", "file.newSequence"),
    ("Adjustment Layer…", "file.newAdjustmentLayer"),
    ("Bars and Tone…", "file.newBarsAndTone"),
    ("Black Video…", "file.newBlackVideo"),
    ("Color Matte…", "file.newColorMatte"),
    ("Universal Counting Leader…", "file.newCountingLeader"),
    ("Transparent Video…", "file.newTransparentVideo"),
    ("Demo Footage", "file.importDemoFootage"),
];

/// The bin of a New Item menu action (`{"bin": .., "newItem": true}`, nothing else): `Some(None)` is
/// the root, as in the engine (`bin` null). The dialogs of Sequence and Color Matte open with it
/// instead of the shown bin; the same params without the marker still run the command directly.
pub fn bin_only(params: &Value) -> Option<Option<u64>> {
    let m = params.as_object().filter(|m| m.len() == 2 && m.get("newItem") == Some(&Value::Bool(true)))?;
    let bin = m.get("bin")?;
    if bin.is_null() { Some(None) } else { bin.as_u64().map(Some) }
}

/// New Item menu of the panel instance `pre`, which shows `bin` (`None` = the root): every action
/// names that bin, so a floating bin panel does not make its items in the main panel's bin.
pub fn new_item_menu(app: &mut FilmcraftApp, ui: &mut egui::Ui, pre: &str, bin: Option<u64>, actions: &mut Actions) {
    for (label, c) in NEW_ITEMS {
        let b = ui.button(crate::i18n::t(label));
        app.auto.add(&format!("{pre}.newItem.{c}"), b.rect, label);
        if b.clicked() {
            // Demo Footage has no bin
            let params = if c == "file.importDemoFootage" { json!({}) } else { json!({"bin": bin, "newItem": true}) };
            actions.push((c.into(), params));
            ui.close();
        }
    }
}

fn sort_icons_menu(app: &mut FilmcraftApp, ui: &mut egui::Ui, pre: &str, actions: &mut Actions) {
    let cur = app.session.prefs.project_panel.view.icon_sort.clone();
    let mut entries: Vec<(String, String)> = vec![("".into(), tl!("User Order").into())];
    for c in ["Name", "Label", "Media Type", "Frame Rate", "Media Start", "Media End", "Media Duration", "Video Info", "Audio Info", "Date Created"] {
        entries.push((c.into(), crate::i18n::t(c).into()));
    }
    for (col, label) in entries {
        let on = cur.column == col;
        let r = ui.selectable_label(on, &label);
        app.auto.add(&format!("{pre}.sortIcons.{}", if col.is_empty() { "userOrder" } else { col.as_str() }), r.rect, &label);
        if r.clicked() {
            actions.push(("project.view.set".into(), json!({"iconSort": {"column": col, "descending": false}})));
            ui.close();
        }
    }
    ui.separator();
    let r = ui.selectable_label(cur.descending, tl!("Descending"));
    app.auto.add(&format!("{pre}.sortIcons.descending"), r.rect, "Descending");
    if r.clicked() {
        actions.push(("project.view.set".into(), json!({"iconSort": {"descending": !cur.descending}})));
        ui.close();
    }
}

// ------------------------------------------------------------------------------------ panel menu

/// The Project panel's ≡ menu (after the generic panel items). Returns true to close it.
pub fn panel_menu(app: &mut FilmcraftApp, ui: &mut egui::Ui) -> bool {
    let mut actions: Actions = Vec::new();
    let mut close = false;
    let pp = app.session.prefs.project_panel.clone();
    let inst = shown_inst(app);
    let v = view_of(app, inst);
    let has_sel = !app.session.state.project_selection.is_empty() || app.ui.project_panel.selected_bin.is_some();
    let clear = crate::panels::project_views::clear_params(&app.session.state.project_selection, app.ui.project_panel.selected_bin);
    let has_project_path = app.session.path.is_some();
    let sc = |id: &str| app.session.shortcuts.primary(id);
    let (s_close, s_save, s_bin, s_find) = (sc("file.closeProject"), sc("file.save"), sc("file.newBin"), sc("edit.find"));
    {
        let mut item = |ui: &mut egui::Ui, id: &str, label: &str, enabled: bool, shortcut: Option<&str>| -> bool {
            let mut b = egui::Button::new(label);
            if let Some(s) = shortcut {
                b = b.shortcut_text(s);
            }
            let r = ui.add_enabled(enabled, b);
            app.auto.add(&format!("project.menu.{id}"), r.rect, label);
            r.clicked()
        };
        if item(ui, "closeProject", tl!("Close Project"), true, s_close.as_deref()) {
            actions.push(("file.closeProject".into(), json!({})));
        }
        item(ui, "closeAllOtherProjects", tl!("Close All Other Projects"), false, None);
        if item(ui, "saveProject", tl!("Save Project"), true, s_save.as_deref()) {
            actions.push(("file.save".into(), json!({})));
        }
        item(ui, "refreshProject", tl!("Refresh Project"), false, None);
        if item(ui, "revealProject", tl!("Reveal Project in Finder…"), has_project_path, None) {
            actions.push(("projectPanel.revealProject".into(), json!({})));
        }
        ui.separator();
        if item(ui, "newBin", tl!("New Bin"), true, s_bin.as_deref()) {
            let parent = (v.bin != app.session.project.root.id).then_some(v.bin.0);
            actions.push(("file.newBin".into(), json!({"parent": parent})));
        }
        if item(ui, "newBinFromSelection", tl!("New Bin From Selection"), !app.session.state.project_selection.is_empty(), Some("Shift+B")) {
            actions.push(("file.newBinFromSelection".into(), json!({})));
        }
        if item(ui, "newSearchBin", tl!("New Search Bin"), true, None) {
            actions.push(("file.newSearchBin".into(), json!({})));
        }
        item(ui, "newProjectShortcut", tl!("New Project Shortcut"), false, None);
        if item(ui, "rename", tl!("Rename"), has_sel, None) {
            actions.push(("projectPanel.rename".into(), json!({})));
        }
        if item(ui, "delete", tl!("Delete"), clear.is_some(), Some("Backspace")) {
            app.ui.project_panel.rename = None;
            actions.push(("project.delete".into(), clear.unwrap_or_default()));
        }
        ui.separator();
        if item(ui, "automateToSequence", tl!("Automate to Sequence…"), app.session.is_enabled("clip.automateToSequence"), None) {
            actions.push(("clip.automateToSequence".into(), json!({})));
        }
        if item(ui, "find", tl!("Find…"), true, s_find.as_deref()) {
            actions.push(("edit.find".into(), json!({})));
        }
        ui.separator();
    }
    for (mode, label, key) in
        [(ViewMode::List, tl!("List"), "Cmd+PageUp"), (ViewMode::Icon, tl!("Icon"), "Cmd+PageDown"), (ViewMode::Freeform, tl!("Freeform"), "")]
    {
        let r = ui.add(egui::Button::selectable(v.mode == mode, label).shortcut_text(key));
        app.auto.add(&format!("project.menu.view.{mode:?}"), r.rect, label);
        if r.clicked() {
            set_mode(app, inst, mode, &mut actions);
            close = true;
        }
    }
    ui.separator();
    for (key, label, on, shortcut) in [
        ("previewArea", tl!("Preview Area"), pp.preview_area, ""),
        ("thumbnails", tl!("Thumbnails"), pp.thumbnails, ""),
        ("thumbnailsShowEffects", tl!("Thumbnails show effects applied"), pp.thumbnails_show_effects, ""),
        ("hoverScrub", tl!("Hover Scrub"), pp.hover_scrub, "Shift+H"),
        ("thumbnailControlsAllDevices", tl!("Thumbnail controls for all pointing devices"), pp.thumbnail_controls_all_devices, ""),
    ] {
        let r = ui.add(egui::Button::selectable(on, label).shortcut_text(shortcut));
        app.auto.add(&format!("project.menu.{key}"), r.rect, label);
        if r.clicked() {
            actions.push(("project.view.set".into(), json!({key: !on})));
            close = true;
        }
    }
    ui.separator();
    let fr = ui.menu_button(tl!("Font Size"), |ui| {
        for f in FontSize::ALL {
            let r = ui.selectable_label(pp.view.font_size == f, crate::i18n::t(f.label()));
            app.auto.add(&format!("project.menu.fontSize.{f:?}"), r.rect, f.label());
            if r.clicked() {
                actions.push(("project.view.set".into(), json!({"fontSize": f})));
                ui.close();
            }
        }
    });
    app.auto.add("project.menu.fontSize", fr.response.rect, "Font Size");
    ui.separator();
    let r = ui.button(tl!("Refresh Sort Order"));
    app.auto.add("project.menu.refreshSortOrder", r.rect, "Refresh Sort Order");
    if r.clicked() {
        actions.push(("project.sort".into(), json!({"column": pp.view.sort.column, "descending": pp.view.sort.descending})));
        close = true;
    }
    ui.separator();
    let r = ui.button(tl!("Metadata Display…"));
    app.auto.add("project.menu.metadataDisplay", r.rect, "Metadata Display…");
    if r.clicked() {
        actions.push(("projectPanel.metadataDisplay".into(), json!({})));
        close = true;
    }
    let current = pp.current_preset.filter(|i| pp.presets.get(*i).is_some_and(Option::is_some));
    let r = ui.add_enabled(current.is_some(), egui::Button::new(tl!("Save Current View Preset")));
    app.auto.add("project.menu.saveViewPreset", r.rect, "Save Current View Preset");
    if r.clicked() {
        actions.push(("project.viewPreset.save".into(), json!({})));
        close = true;
    }
    let r = ui.button(tl!("Save As New View Preset"));
    app.auto.add("project.menu.saveViewPresetAs", r.rect, "Save As New View Preset");
    if r.clicked() {
        actions.push(("projectPanel.saveViewPresetAs".into(), json!({})));
        close = true;
    }
    let any = pp.presets.iter().any(Option::is_some);
    let rr = ui.add_enabled_ui(any, |ui| {
        ui.menu_button(tl!("Restore View Preset"), |ui| {
            for (i, p) in pp.presets.iter().enumerate() {
                let label = p.as_ref().map(|p| p.name.clone()).unwrap_or_else(|| tlf!("Project View Preset {n}", n = i + 1));
                let r = ui.add_enabled(p.is_some(), egui::Button::selectable(pp.current_preset == Some(i), label.clone()));
                app.auto.add(&format!("project.menu.restoreViewPreset.{}", i + 1), r.rect, &label);
                if r.clicked() {
                    actions.push(("project.viewPreset.restore".into(), json!({"slot": i + 1})));
                    ui.close();
                }
            }
        })
    });
    app.auto.add("project.menu.restoreViewPreset", rr.response.rect, "Restore View Preset");
    let r = ui.add_enabled(any, egui::Button::new(tl!("Manage Saved View Presets")));
    app.auto.add("project.menu.manageViewPresets", r.rect, "Manage Saved View Presets");
    if r.clicked() {
        actions.push(("projectPanel.manageViewPresets".into(), json!({})));
        close = true;
    }
    ui.separator();
    let r = ui.add_enabled(v.mode == ViewMode::Freeform, egui::Button::new(tl!("Freeform View Options…")));
    app.auto.add("project.menu.freeformOptions", r.rect, "Freeform View Options…");
    if r.clicked() {
        actions.push(("projectPanel.freeformOptions".into(), json!({})));
        close = true;
    }
    if !actions.is_empty() {
        close = true;
    }
    run(app, ui.ctx(), actions);
    close
}

// ------------------------------------------------------------------------------------ commands

/// Project panel UI commands routed from `projectPanel.*` (see `panels::keyboard`).
pub fn route(app: &mut FilmcraftApp, ctx: &egui::Context, op: &str, params: &Value) -> Option<Result<Value, String>> {
    bin_views::sync(app);
    let inst = shown_inst(app);
    Some(match op {
        "markIn" | "markOut" => hover_mark(app, ctx, op == "markIn"),
        "rename" => start_rename(app, params),
        "openBin" => {
            let Some(bin) = params.get("bin").and_then(Value::as_u64).or(app.ui.project_panel.selected_bin) else {
                return Some(Err("need `bin` (or select a bin)".into()));
            };
            let how = params.get("how").and_then(Value::as_str).map(|h| match h {
                "inPlace" => "openInPlace",
                "newTab" | "tab" => "openNewTab",
                "newWindow" | "window" => "openNewWindow",
                other => other,
            });
            // no `how`: as a double-click with these modifiers (Settings ▸ General ▸ Bins)
            let flag = |k: &str| params.get(k).and_then(Value::as_bool).unwrap_or(false);
            let mods =
                egui::Modifiers { command: flag("command"), mac_cmd: flag("command") && cfg!(target_os = "macos"), alt: flag("alt"), ..Default::default() };
            open_bin_with_access(app, inst, bin, how, mods, params.get("access").and_then(Value::as_str))
        }
        "up" => {
            let v = view_of(app, inst);
            go_up(app, &v);
            if bin_views::modular(app) { Ok(json!({"folder":organization::selected_folder(app)})) } else { Ok(json!({"bin":view_of(app,inst).bin.0})) }
        }
        "closeBinTab" => {
            let k = if let Some(bin) = params.get("bin").and_then(Value::as_u64) {
                app.ui.project_panel.tabs.iter().position(|t| t.bin == bin)
            } else {
                params.get("tab").and_then(Value::as_u64).and_then(|k| usize::try_from(k).ok()).or_else(|| bin_views::focused_index(app))
            };
            k.ok_or_else(|| "no such bin tab".to_owned()).and_then(|k| bin_views::request_close(app, k))
        }
        "metadataDisplay" => {
            let columns = app.session.prefs.project_panel.view.columns.iter().map(|c| c.name.clone()).collect();
            app.ui.project_panel.dialog = Some(ProjectDialog::MetadataDisplay { columns, filter: String::new() });
            Ok(Value::Null)
        }
        "saveViewPresetAs" => {
            let n = app.session.prefs.project_panel.presets.iter().position(Option::is_none).map_or(1, |i| i + 1);
            app.ui.project_panel.dialog = Some(ProjectDialog::SavePresetAs { name: tlf!("Project View Preset {n}", n) });
            Ok(Value::Null)
        }
        "manageViewPresets" => {
            let pp = &app.session.prefs.project_panel;
            let selected = pp.presets.iter().position(Option::is_some).unwrap_or(0);
            let name = pp.presets.get(selected).cloned().flatten().map(|p| p.name).unwrap_or_default();
            app.ui.project_panel.dialog = Some(ProjectDialog::ManagePresets { selected, name });
            Ok(Value::Null)
        }
        "freeformOptions" => {
            app.ui.project_panel.dialog = Some(ProjectDialog::FreeformOptions { options: app.session.prefs.project_panel.freeform.clone() });
            Ok(Value::Null)
        }
        "saveArrangement" => {
            // the canvas the menu was opened on, which may be a floating bin window; a `bin` that is
            // not a bin id, or names no bin, is refused, as the engine would save to the root bin
            // instead (an omitted or null `bin` is the shown view's)
            let given = params.get("bin").filter(|v| !v.is_null());
            let id = given.map(|v| v.as_u64().ok_or_else(|| format!("`bin` is a bin id, not {v}")));
            if let Some(Err(e)) = id {
                Err(e)
            } else if let Some(Ok(b)) = id
                && app.session.project.root.find_bin(BinId(b)).is_none()
            {
                Err(format!("no bin {b}"))
            } else {
                let given = id.and_then(Result::ok);
                let bin = given.or_else(|| Some(view_of(app, inst).bin.0));
                let width = params.get("width").and_then(Value::as_f64);
                app.ui.project_panel.dialog = Some(ProjectDialog::SaveArrangement { name: String::new(), bin, width });
                Ok(Value::Null)
            }
        }
        "revealProject" => {
            let Some(p) = app.session.path.clone() else { return Some(Err("the project has not been saved".into())) };
            crate::panels::menu_dialogs::open_path(app, ctx, &p, true).map(|_| json!({"path": p}))
        }
        "newPanel" if bin_views::modular(app) => bin_views::open(app, inst, app.session.project.root.id.0, "openInPlace", false),
        "newPanel" => {
            // a second Project panel: the project's root in a floating panel
            let root = app.session.project.root.id.0;
            let pp = &mut app.ui.project_panel;
            pp.tabs.push(BinTab { bin: root, floating: true, view: app.session.prefs.project_panel.view.mode, icon_size: 110.0, nav: None });
            Ok(json!({"tab": pp.tabs.len() - 1}))
        }
        _ => return None,
    })
}

/// I / O over a hover-scrubbed card set that item's In / Out at the hovered time; otherwise the
/// keys keep their usual meaning (Mark In / Out).
fn hover_mark(app: &mut FilmcraftApp, ctx: &egui::Context, is_in: bool) -> Result<Value, String> {
    let fresh = app.ui.project_panel.hover.filter(|h| ctx.cumulative_frame_nr().saturating_sub(h.frame) <= 2);
    let Some(h) = fresh else {
        let id = if is_in { "markers.markIn" } else { "markers.markOut" };
        return app.session.execute(id, json!({})).map_err(|e| e.to_string());
    };
    let key = if is_in { "in" } else { "out" };
    app.session.execute("project.setMarks", json!({"item": h.item, key: h.time})).map_err(|e| e.to_string())?;
    Ok(json!({"item": h.item, key: h.time}))
}

fn start_rename(app: &mut FilmcraftApp, params: &Value) -> Result<Value, String> {
    let item = params.get("item").and_then(Value::as_u64);
    let bin = params.get("bin").and_then(Value::as_u64);
    let (item, bin) = match (item, bin) {
        (None, None) => match (app.session.state.project_selection.first(), app.ui.project_panel.selected_bin) {
            // an item selection wins over a bin clicked earlier
            (Some(i), _) => (Some(i.0), None),
            (None, Some(b)) => (None, Some(b)),
            _ => return Err("select an item or bin to rename".into()),
        },
        x => x,
    };
    let text = match (item, bin) {
        (Some(i), _) => app.session.project.item(ItemId(i)).map(|x| x.name.clone()).ok_or("no such item")?,
        (_, Some(b)) => app.session.project.root.find_bin(BinId(b)).map(|x| x.name.clone()).ok_or("no such bin")?,
        _ => return Err("rename needs an item or a bin".to_string()),
    };
    let panel = view_of(app, shown_inst(app)).prefix;
    app.ui.project_panel.rename = Some(Rename { item, bin, text, panel });
    Ok(json!({"item": item, "bin": bin}))
}

/// New Bin from a menu, a shortcut or the panel's buttons (no `name`): make a "New Bin" in `parent`
/// (left out: the bin the Project panel shows; null: the project's root) and start renaming it, so
/// its name can be typed right away (#456). `panel` names the panel instance that edits the name.
/// Agents pass `name` to `file.newBin` to name the bin directly.
pub fn new_bin(app: &mut FilmcraftApp, params: &Value) -> Result<Value, String> {
    let shown = view_of(app, shown_inst(app));
    let parent = match params.get("parent") {
        None if bin_views::modular(app) => Some(
            if shown.inst == Inst::Main {
                organization::selected_folder(app)
            } else {
                app.session.project.directory().parent(filmcraft_project::DirectoryEntry::Bin(shown.bin)).unwrap_or(app.session.project.root.id)
            }
            .0,
        ),
        None => (shown.bin != app.session.project.root.id).then_some(shown.bin.0),
        Some(Value::Null) => None,
        Some(p) => Some(p.as_u64().ok_or("`parent` must be a bin id")?),
    };
    if bin_views::modular(app) {
        app.ui.project_panel.dialog = Some(ProjectDialog::DirectoryName {
            command: "file.newBin".into(),
            parent: parent.map(BinId).unwrap_or(app.session.project.root.id),
            name: String::new(),
        });
        return Ok(json!({"dialog":"newBin"}));
    }
    let r = app.session.execute("file.newBin", json!({"name": tl!("New Bin"), "parent": parent})).map_err(|e| e.to_string())?;
    let bin = r.get("bin").and_then(Value::as_u64).ok_or("the new bin has no id")?;
    let text = app.session.project.root.find_bin(BinId(bin)).map(|b| b.name.clone()).ok_or("no such bin")?;
    // a bin made inside a collapsed bin of the list opens it, so the name field is visible
    if let Some(p) = parent
        && !app.ui.expanded_bins.contains(&p)
    {
        app.ui.expanded_bins.push(p);
    }
    let panel = params.get("panel").and_then(Value::as_str).map_or(shown.prefix, str::to_string);
    // Clicking a bin already clears the item selection so Clear targets the bin (#587). New Bin
    // must do the same: leftover clips would otherwise steal the trash button and Delete.
    let _ = app.session.execute("project.select", json!({"items": []}));
    app.ui.project_panel.selected_bin = Some(bin);
    app.ui.project_panel.rename = Some(Rename { item: None, bin: Some(bin), text, panel });
    Ok(r)
}

/// The front bin, including a focused floating modular bin.
pub(crate) fn focused_bin(app: &FilmcraftApp) -> BinId {
    view_of(app, bin_views::focused_index(app).map_or(Inst::Main, Inst::Tab)).bin
}

/// The bin the Project panel is showing, `None` at the project's root: where a New Item or File ▸ New
/// puts what it makes.
pub fn shown_bin(app: &FilmcraftApp) -> Option<u64> {
    let v = view_of(app, shown_inst(app));
    (v.bin != app.session.project.root.id).then_some(v.bin.0)
}

/// Commit the inline rename (Enter / focus lost).
pub fn commit_rename(app: &mut FilmcraftApp) {
    let Some(r) = app.ui.project_panel.rename.take() else { return };
    let name = r.text.trim().to_string();
    if name.is_empty() {
        return;
    }
    let res = match (r.item, r.bin) {
        (Some(i), _) if app.session.project.item(ItemId(i)).is_some_and(|x| x.name != name) => {
            app.session.execute("clip.rename", json!({"item": i, "name": name}))
        }
        (_, Some(b)) if app.session.project.root.find_bin(BinId(b)).is_some_and(|x| x.name != name) => {
            app.session.execute("project.renameBin", json!({"bin": b, "name": name}))
        }
        _ => return,
    };
    if let Err(e) = res {
        app.ui.status = e.to_string();
    }
}

/// Is `kind` a sequence (double-click opens it in the Timeline)?
pub fn is_sequence(kind: &ItemKind) -> bool {
    matches!(kind, ItemKind::Sequence(_))
}
