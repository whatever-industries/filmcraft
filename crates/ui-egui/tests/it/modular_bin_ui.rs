//! An explicit bin close in the modular editor commits one decision before closing timelines.
use crate::support::{self, Drive, Launch};
use egui_kittest::kittest::{NodeT, Queryable};
use filmcraft_engine::Session;
use filmcraft_project::{BinId, ItemId, TrackKind};
use filmcraft_time::{Tick, TimeRange};
use serde_json::{Value, json};
use std::{
    fs,
    path::{Path, PathBuf},
};

support::driver!(Driver);

struct Folder {
    path: PathBuf,
    cuts: BinId,
    selects: BinId,
    master: ItemId,
    sequence: ItemId,
}

fn open(path: &Path) -> Session {
    let mut s = Session::local_folder_editor();
    s.execute("file.open", json!({"path":path})).unwrap();
    s
}

impl Folder {
    fn create(dir: &Path) -> Self {
        let mut session = Session::default();
        let matte = session.execute("file.newColorMatte", json!({"color":"#3377bb","width":160,"height":90,"seconds":2.0})).unwrap();
        let matte = ItemId(matte["item"].as_u64().unwrap());
        let mut p = (*session.project).clone();
        let cuts = p.add_bin("Cuts", None);
        let selects = p.add_bin("Selects", None);
        let settings = filmcraft_project::SequenceSettings { width: 160, height: 90, ..Default::default() };
        let sequence = p.new_sequence("Interview", settings.clone(), 1, 0, Some(selects));
        let master = p.new_sequence("Master", settings, 1, 0, Some(cuts));
        let rate = p.sequence(master).unwrap().settings.frame_rate;
        let source = p.make_track_item(matte, TrackKind::Video, Tick::ZERO, TimeRange::new(Tick::ZERO, rate.tick_of(5)), rate).unwrap();
        p.sequence_mut(sequence).unwrap().video_tracks[0].items.push(source);
        let clip = p.make_track_item(sequence, TrackKind::Video, Tick::ZERO, TimeRange::new(Tick::ZERO, rate.tick_of(5)), rate).unwrap();
        p.sequence_mut(master).unwrap().video_tracks[0].items.push(clip);
        let path = dir.join("Feature");
        let standard = dir.join("Feature.fcproj");
        fs::write(&standard, filmcraft_format::encode(&p, false)).unwrap();
        filmcraft_format::project_folder::pack(&standard, &path, filmcraft_format::atomic_write_new).unwrap();
        Self { path: path.join("project.fcmod"), cuts, selects, master, sequence }
    }

    fn driver(&self) -> Driver {
        Driver::open(open(&self.path), support::with_shots(support::builder()))
    }

    fn edit(&self, d: &mut Driver) {
        for (bin, id) in [(self.cuts, self.master), (self.selects, self.sequence)] {
            invoke(d, "openBin", json!({"bin":bin,"how":"inPlace"}));
            d.exec("sequence.open", json!({"item":id}));
            d.app()
                .session
                .edit("Change start timecode", |p, _| {
                    p.sequence_mut(id).unwrap().start_timecode = 24;
                    Ok(())
                })
                .unwrap();
        }
        d.exec("file.projectSettings.general", json!({"titleSafe":[12,14]}));
        d.frames(3);
    }
}

fn invoke(d: &mut Driver, op: &str, params: Value) -> Value {
    let answer = d.ok("ui.menu.invoke", json!({"id":format!("projectPanel.{op}"),"params":params}));
    d.frames(3);
    answer
}

#[test]
fn save_from_the_keyboard_closes_only_the_selected_bin_and_its_timelines() {
    let dir = tempfile::tempdir().unwrap();
    let f = Folder::create(dir.path());
    let mut d = f.driver();
    f.edit(&mut d);
    let mut original = open(&f.path);
    original.execute("sequence.open", json!({"item":f.master})).unwrap();
    original.set_playhead(Tick::ZERO);
    let reference = original.render_program(1.0).unwrap().over_black_rgba8();
    let tab = d.harness.get_by_role_and_label(egui::accesskit::Role::Tab, "Bin: Selects (Unsaved)");
    assert_eq!(tab.accesskit_node().is_selected(), Some(true));
    d.exec("shortcuts.set", json!({"command":"projectPanel.closeBinTab","keys":"Shift+F8","panel":"Project"}));
    d.ok("ui.set", json!({"focused":"Project"}));
    d.ok("ui.key", json!({"key":"Shift+F8"}));
    d.frames(4);
    assert!(d.harness.get_by_role_and_label(egui::accesskit::Role::Button, "Save").is_focused());
    let _ = d.harness.get_by_role_and_label(egui::accesskit::Role::Button, "Discard");
    let _ = d.harness.get_by_role_and_label(egui::accesskit::Role::Dialog, "Save changes to Selects?");
    support::save_shot(&mut d, 0, "modular-close-selects.png");
    d.ok("ui.key", json!({"key":"Enter"}));
    d.frames(4);
    let s = &mut d.app().session;
    assert!(s.state.open_sequences.contains(&f.master));
    assert!(!s.state.open_sequences.contains(&f.sequence));
    assert_eq!(s.project.sequence(f.master).unwrap().video_tracks[0].items[0].item, f.sequence);
    assert_eq!(s.state.active_sequence, Some(f.master));
    s.set_playhead(Tick::ZERO);
    let picture = s.render_program(1.0).unwrap().over_black_rgba8();
    assert!(reference.as_chunks::<4>().0.iter().any(|pixel| pixel[2] > pixel[0]));
    assert_eq!(picture, reference);
    let reopened = open(&f.path);
    assert_eq!(reopened.project.sequence(f.sequence).unwrap().start_timecode, 24);
    assert_eq!(reopened.project.sequence(f.master), original.project.sequence(f.master));
    assert_eq!(reopened.project.settings, original.project.settings);
    assert_eq!(d.exec("project.binStatus", json!({}))["dirtyBins"], json!([f.cuts]));
    assert_eq!(d.app().ui.project_panel.tabs.len(), 1);
}

#[test]
fn navigating_relocating_and_restoring_never_duplicates_a_bin_or_redirects_a_prompt() {
    let dir = tempfile::tempdir().unwrap();
    let f = Folder::create(dir.path());
    let mut d = f.driver();
    f.edit(&mut d);
    let before = fs::read(&f.path).unwrap();
    invoke(&mut d, "openBin", json!({"bin":f.cuts,"how":"window"}));
    invoke(&mut d, "openBin", json!({"bin":f.cuts}));
    let pp = &d.app().ui.project_panel;
    assert_eq!(pp.tabs.len(), 2);
    assert!(pp.tabs.iter().any(|t| t.bin == f.cuts.0 && t.floating));
    invoke(&mut d, "openBin", json!({"bin":f.selects,"how":"tab"}));
    d.frames(3);
    d.click("project.tab.1.close");
    // Restore a layout in a different order, with a legacy duplicate.
    d.ok("ui.set", json!({"projectPanel":{"tabs":[{"bin":f.selects},{"bin":f.cuts,"floating":true},{"bin":f.selects,"floating":true}],"activeTab":0}}));
    assert_eq!(d.app().ui.project_panel.tabs.len(), 2);
    d.click("project.closeBin.discard");
    assert_eq!(fs::read(&f.path).unwrap(), before);
    let pp = &d.app().ui.project_panel;
    assert_eq!(pp.tabs.len(), 1);
    assert_eq!(pp.tabs[0].bin, f.cuts.0);
    assert!(d.app().session.state.open_sequences.contains(&f.master));
    assert!(!d.app().session.state.open_sequences.contains(&f.sequence));
    d.exec("edit.undo", json!({}));
    d.exec("edit.redo", json!({}));
    assert_eq!(d.app().session.project.sequence(f.sequence), open(&f.path).project.sequence(f.sequence));
}

#[test]
fn failed_save_keeps_bin_open_and_a_published_save_retries_cleanup_only() {
    let dir = tempfile::tempdir().unwrap();
    let f = Folder::create(dir.path());
    let mut d = f.driver();
    let mut cfg = filmcraft_engine::autosave::AutosaveConfig::new(dir.path());
    cfg.journal_debounce = std::time::Duration::from_secs(60);
    d.app().session.start_autosave(cfg).unwrap();
    invoke(&mut d, "openBin", json!({"bin":f.selects,"how":"window"}));
    d.exec("sequence.open", json!({"item":f.sequence}));
    d.exec("project.renameBin", json!({"bin":f.selects,"name":"Selects renamed"}));
    let published = fs::read(&f.path).unwrap();
    let archive = f.path.with_file_name(d.app().session.folder_revision().unwrap());
    fs::create_dir(&archive).unwrap();
    d.frames(3);
    d.harness.get_by_role_and_label(egui::accesskit::Role::Button, "Close window").click();
    d.frames(4);
    d.click("project.closeBin.save");
    assert_eq!(fs::read(&f.path).unwrap(), published);
    assert!(d.app().session.is_dirty());
    assert_eq!(d.app().ui.project_panel.tabs.len(), 1);
    fs::remove_dir(archive).unwrap();
    let snapshot = d.app().session.persistence.as_ref().unwrap().session_dir.join("session.json");
    d.app().session.persistence.as_ref().unwrap().flush().unwrap();
    fs::rename(&snapshot, snapshot.with_extension("previous")).unwrap();
    fs::create_dir(&snapshot).unwrap();
    invoke(&mut d, "closeBinTab", json!({"bin":f.selects}));
    d.click("project.closeBin.save");
    let saved = fs::read(&f.path).unwrap();
    assert_ne!(saved, published);
    assert!(d.app().session.bin_needs_cleanup(f.selects));
    assert!(d.app().session.state.open_sequences.contains(&f.sequence));
    assert_eq!(d.app().ui.project_panel.tabs.len(), 1);
    fs::remove_dir(snapshot).unwrap();
    invoke(&mut d, "closeBinTab", json!({"bin":f.selects}));
    assert_eq!(fs::read(&f.path).unwrap(), saved);
    assert!(d.app().ui.project_panel.tabs.is_empty());
    assert!(!d.app().session.state.open_sequences.contains(&f.sequence));
}

#[test]
fn stale_revision_and_project_switch_do_not_close_an_unrelated_view() {
    let dir = tempfile::tempdir().unwrap();
    let f = Folder::create(dir.path());
    let mut d = f.driver();
    f.edit(&mut d);
    let mut other = open(&f.path);
    other.execute("project.renameBin", json!({"bin":f.cuts,"name":"Other writer"})).unwrap();
    other.execute("file.save", json!({})).unwrap();
    let published = fs::read(&f.path).unwrap();
    invoke(&mut d, "closeBinTab", json!({"bin":f.selects}));
    d.click("project.closeBin.discard");
    assert_eq!(d.app().session.project.sequence(f.sequence).unwrap().start_timecode, 24);
    assert!(d.app().session.state.open_sequences.contains(&f.sequence));
    assert_eq!(d.app().ui.project_panel.tabs.len(), 2);
    invoke(&mut d, "closeBinTab", json!({"bin":f.selects}));
    d.exec("file.open", json!({"path":f.path}));
    d.frames(3);
    assert!(d.element("project.closeBin.save").is_none());
    assert_eq!(fs::read(&f.path).unwrap(), published);
}

#[test]
fn bins_drop_into_folders_and_cannot_nest_in_an_open_or_closed_bin() {
    for mode in ["list", "icon"] {
        let dir = tempfile::tempdir().unwrap();
        let f = Folder::create(dir.path());
        let mut d = f.driver();
        d.ok("ui.panel.show", json!({"panel":"Project"}));
        d.ok("ui.menu.invoke", json!({"id":"window.maximizeFrame","params":{}}));
        d.exec("project.view.set", json!({"view":mode}));
        let dest = d.exec("file.newFolder", json!({"name":"Finishing"}))["folder"].as_u64().unwrap();
        d.exec("file.save", json!({}));
        let initial = fs::read(&f.path).unwrap();
        let history = d.app().session.history.undo.len();
        d.app().ui.expanded_bins = vec![f.selects.0];
        for open_dest in [false, true] {
            if open_dest {
                invoke(&mut d, "openBin", json!({"bin":f.selects,"how":"tab"}));
                d.click("project.tab.project");
            }
            d.frames(3);
            let point = |d: &mut Driver, bin: BinId| {
                let [x, y, w, h] = d.element(&format!("project.bin.{}", bin.0)).unwrap();
                json!({"x":x+80.0_f32.min(w/2.0),"y":y+h/2.0})
            };
            let from = point(&mut d, f.cuts);
            let to = point(&mut d, f.selects);
            d.ok("ui.drag", json!({"from":from,"to":to,"steps":14}));
            d.frames(3);
            let s = &d.app().session;
            assert!(s.project.root.find_bin(f.selects).unwrap().find_bin(f.cuts).is_none(), "{mode}");
            assert_eq!(s.history.undo.len(), history);
            assert!(!s.is_dirty());
            assert_eq!(fs::read(&f.path).unwrap(), initial);
        }
        let point = |d: &mut Driver, key: &str| {
            let [x, y, w, h] = d.element(key).unwrap();
            json!({"x":x+w/2.0,"y":y+h/2.0})
        };
        let from = point(&mut d, &format!("project.bin.{}", f.cuts.0));
        let to = point(&mut d, &format!("project.folder.{dest}"));
        d.ok("ui.drag", json!({"from":from,"to":to,"steps":14}));
        d.frames(3);
        assert_eq!(d.app().session.project.directory().parent(filmcraft_project::DirectoryEntry::Bin(f.cuts)), Some(BinId(dest)));
        assert!(d.app().session.is_dirty());
        assert_eq!(fs::read(&f.path).unwrap(), initial);
    }
}

#[test]
fn killing_the_editor_after_close_recovers_cuts_and_its_setting() {
    use std::{
        io::{BufRead, BufReader},
        process::{Command, Stdio},
    };
    const CHILD: &str = "FILMCRAFT_BIN_CLOSE_TEST_DIR";
    if let Some(dir) = std::env::var_os(CHILD) {
        let root = PathBuf::from(dir);
        let f = Folder::create(&root);
        let mut d = f.driver();
        d.app().session.start_autosave(filmcraft_engine::autosave::AutosaveConfig::new(&root)).unwrap();
        f.edit(&mut d);
        d.app().session.persistence.as_ref().unwrap().flush().unwrap();
        invoke(&mut d, "closeBinTab", json!({"bin":f.selects}));
        d.click("project.closeBin.discard");
        assert!(!d.app().session.state.open_sequences.contains(&f.sequence));
        println!("bin close acknowledged");
        std::thread::park();
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let mut child = Command::new(std::env::current_exe().unwrap())
        .args(["--exact", "modular_bin_ui::killing_the_editor_after_close_recovers_cuts_and_its_setting", "--nocapture"])
        .env(CHILD, dir.path())
        .env_remove("FILMCRAFT_UI_SHOTS")
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let acknowledged = BufReader::new(child.stdout.take().unwrap()).lines().map_while(Result::ok).any(|l| l.contains("bin close acknowledged"));
    if acknowledged {
        child.kill().unwrap();
    }
    child.wait().unwrap();
    assert!(acknowledged);
    let live = open(&dir.path().join("Feature/project.fcmod")).project;
    let mut s = Session::local_folder_editor();
    s.start_autosave(filmcraft_engine::autosave::AutosaveConfig::new(dir.path())).unwrap();
    s.execute("file.recover", json!({})).unwrap();
    let master = live.sequences().find(|i| i.name == "Master").unwrap().id;
    let nested = live.sequence(master).unwrap().video_tracks[0].items[0].item;
    assert_eq!(s.project.sequence(master).unwrap().start_timecode, 24);
    assert_eq!(s.project.sequence(nested), live.sequence(nested));
    assert_eq!(s.project.settings.title_safe, (12.0, 14.0));
    assert_ne!(s.project.settings.title_safe, live.settings.title_safe);
    s.shutdown();
}

#[test]
fn global_save_from_bin_focus_writes_every_edit_and_closing_a_bin_keeps_its_sibling() {
    let dir = tempfile::tempdir().unwrap();
    let f = Folder::create(dir.path());
    let mut d = f.driver();
    let folder = d.exec("file.newFolder", json!({"name":"Editorial"}))["folder"].clone();
    for id in [f.cuts, f.selects] {
        d.exec("project.moveToFolder", json!({"entry":{"Bin":id},"folder":folder}));
    }
    d.exec("file.save", json!({}));
    f.edit(&mut d);
    d.ok("ui.key", json!({"key":"Cmd+S"}));
    d.frames(3);
    let published = open(&f.path);
    assert_eq!(published.project.sequence(f.master).unwrap().start_timecode, 24);
    assert_eq!(published.project.sequence(f.sequence).unwrap().start_timecode, 24);
    assert_eq!(published.project.settings.title_safe, (12.0, 14.0));
    for id in [f.cuts, f.selects] {
        assert_eq!(published.project.directory().parent(filmcraft_project::DirectoryEntry::Bin(id)), Some(BinId(folder.as_u64().unwrap())));
    }
    invoke(&mut d, "closeBinTab", json!({"bin":f.cuts}));
    assert!(d.element("project.closeBin.save").is_none());
    assert_eq!(d.app().ui.project_panel.tabs.len(), 1);
    assert_eq!(d.app().ui.project_panel.tabs[0].bin, f.selects.0);
    assert_eq!(d.app().session.state.open_sequences, vec![f.sequence]);
}

#[test]
fn destination_only_save_survives_a_killed_editor() {
    use std::{
        io::{BufRead, BufReader},
        process::{Command, Stdio},
    };
    const CHILD: &str = "FILMCRAFT_BIN_MOVE_CHILD";
    if let Some(dir) = std::env::var_os(CHILD) {
        let f = Folder::create(Path::new(&dir));
        let mut d = f.driver();
        invoke(&mut d, "openBin", json!({"bin":f.cuts}));
        d.exec("project.moveToBin", json!({"items":[f.sequence],"bin":f.cuts}));
        d.app()
            .session
            .edit("Edit moved sequence", |p, _| {
                p.sequence_mut(f.sequence).unwrap().start_timecode = 42;
                Ok(())
            })
            .unwrap();
        invoke(&mut d, "closeBinTab", json!({"bin":f.cuts}));
        d.click("project.closeBin.save");
        assert!(d.app().ui.project_panel.tabs.iter().all(|t| t.bin != f.cuts.0));
        println!("destination published");
        std::thread::park();
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let mut child = Command::new(std::env::current_exe().unwrap())
        .args(["--exact", "modular_bin_ui::destination_only_save_survives_a_killed_editor", "--nocapture"])
        .env(CHILD, dir.path())
        .env_remove("FILMCRAFT_UI_SHOTS")
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let saved = BufReader::new(child.stdout.take().unwrap()).lines().map_while(Result::ok).any(|l| l.contains("destination published"));
    if saved {
        child.kill().unwrap();
    }
    child.wait().unwrap();
    assert!(saved);
    let p = open(&dir.path().join("Feature/project.fcmod")).project;
    let master = p.sequences().find(|i| i.name == "Master").unwrap().as_sequence().unwrap();
    let original = master.video_tracks[0].items[0].item;
    assert_eq!(p.sequence(original).unwrap().start_timecode, 42);
    let older = p.sequences().find(|i| i.id != original && i.name != "Master").unwrap();
    assert_eq!(older.as_sequence().unwrap().start_timecode, 0);
    assert_ne!(p.root.parent_of(original), p.root.parent_of(older.id));
}

mod transfer_playback;

#[test]
fn modular_recovery_limits_can_be_disabled_in_project_settings() {
    let dir = tempfile::tempdir().unwrap();
    let f = Folder::create(dir.path());
    let mut d = Driver::open(open(&f.path), support::builder());
    d.ok("ui.menu.invoke", json!({"id":"file.projectSettings.general"}));
    d.click("projectSettings.tab.recovery");
    let _ = d.harness.get_by_role_and_label(egui::accesskit::Role::SpinButton, "Bin backups per project");
    let _ = d.harness.get_by_role_and_label(egui::accesskit::Role::SpinButton, "Versions per bin");
    d.click("projectSettings.recovery.preview");
    let _ = d.harness.get_by_label_contains("Versions eligible for cleanup");
    d.click("projectSettings.recovery.enabled");
    d.click("projectSettings.ok");
    assert_eq!(open(&f.path).execute("project.recoveryRetention", json!({})).unwrap()["enabled"], false);
}

#[test]
fn restoring_a_saved_sequence_is_undoable_and_export_preserves_a_changed_nested_source() {
    let dir = tempfile::tempdir().unwrap();
    let f = Folder::create(dir.path());
    let mut d = f.driver();
    let initial = d.app().session.folder_revision().unwrap().to_owned();
    let sequence = f.sequence;
    let change = |d: &mut Driver, n| {
        d.app()
            .session
            .edit("Change cut", |p, _| {
                p.sequence_mut(sequence).unwrap().start_timecode = n;
                Ok(())
            })
            .unwrap();
    };
    change(&mut d, 11);
    d.exec("file.save", json!({}));
    change(&mut d, 23);
    d.exec("file.projectSettings.general", json!({"titleSafe":[12,14]}));
    let today = d.app().session.project.clone();
    let browse = |d: &mut Driver| {
        d.ok("ui.menu.invoke", json!({"id":"project.restoreSequenceCopy"}));
        d.frames(3);
        let _ = d.harness.get_by_role_and_label(egui::accesskit::Role::Dialog, "Restore Sequence from Backup");
        assert!(d.harness.get_by_label_contains("Save 1").is_focused());
        d.click("sequenceRecovery.version.0.save");
    };
    browse(&mut d);
    d.click(&format!("sequenceRecovery.sequence.{}", sequence.0));
    let _ = d.harness.get_by_role_and_label(egui::accesskit::Role::Button, "Restore as Copy");
    support::save_shot(&mut d, 0, "restore-sequence-backup.png");
    d.harness.get_by_role_and_label(egui::accesskit::Role::Button, "Restore as Copy").focus();
    d.frames(2);
    d.ok("ui.key", json!({"key":"Enter"}));
    d.frames(3);
    let copy = d.app().session.project.sequences().find(|it| it.name == "Interview (Recovered)").unwrap().id;
    assert_eq!(d.app().session.project.sequence(copy).unwrap().start_timecode, 0);
    assert_eq!(d.app().session.project.sequence(sequence).unwrap().start_timecode, 23);
    assert_eq!(d.app().session.project.root.parent_of(copy), Some(f.selects));
    assert!(open(&f.path).project.item(copy).is_none());
    d.exec("edit.undo", json!({}));
    assert_eq!(d.app().session.project, today);
    d.exec("edit.redo", json!({}));
    browse(&mut d);
    d.click("sequenceRecovery.version.1.save");
    d.click(&format!("sequenceRecovery.sequence.{}", f.master.0));
    d.click("sequenceRecovery.restore");
    let _ = d.harness.get_by_label_contains("Use Export Separate Project");
    assert!(d.app().session.project.sequences().all(|it| it.name != "Master (Recovered)"));
    let path = dir.path().join("rescue.fcproj");
    let out = path.display().to_string();
    d.app().hooks.pick_save_as = Some(Box::new(move |_, _, _| Some(out.clone())));
    d.click("sequenceRecovery.export");
    d.frames(4);
    let bytes = fs::read(&path).unwrap();
    let exported = filmcraft_format::decode(&bytes).unwrap().project;
    assert_eq!(exported.sequence(sequence).unwrap().start_timecode, 11);
    assert_eq!(exported.sequence(f.master).unwrap().video_tracks[0].items[0].item, sequence);
    assert!(d.app().session.execute("project.exportRecoverySequence", json!({"revision":initial,"sequence":f.master,"path":path})).is_err());
    assert_eq!(fs::read(path).unwrap(), bytes);
    d.ok("ui.key", json!({"key":"Escape"}));
    d.frames(3);
    assert!(d.harness.query_by_label("Restore as Copy").is_none());
    d.exec("file.save", json!({}));
    let reopened = open(&f.path);
    assert_eq!(reopened.project.sequence(copy).unwrap().start_timecode, 0);
    assert_eq!(reopened.project.sequence(sequence).unwrap().start_timecode, 23);
    assert_eq!(reopened.project.settings.title_safe, (12.0, 14.0));
}
mod verified_relink;

mod multi_bin;
mod one_reel;

#[test]
fn folder_destination_picker_can_be_dismissed_and_an_open_bin_receives_the_sequence() {
    let dir = tempfile::tempdir().unwrap();
    let f = Folder::create(dir.path());
    let mut d = f.driver();
    d.ok("ui.panel.show", json!({"panel":"Project"}));
    d.ok("ui.menu.invoke", json!({"id":"window.maximizeFrame","params":{}}));
    d.frames(3);
    let before = d.app().session.project.clone();
    let disk = fs::read(&f.path).unwrap();
    let toggle = format!("project.folder.{}.toggle", d.app().session.project.root.id.0);
    d.click(&toggle);
    d.frames(2);
    assert!(d.element(&format!("project.bin.{}", f.cuts.0)).is_none());
    d.click(&toggle);
    d.frames(2);
    assert!(d.element(&format!("project.bin.{}", f.cuts.0)).is_some());

    for command in ["file.import", "file.newSequence"] {
        let response = d.ok("ui.menu.invoke", json!({"id":command,"params":{}}));
        assert_eq!(response["dialog"], "chooseBin");
        d.frames(3);
        let cancel = d.harness.get_by_role_and_label(egui::accesskit::Role::Button, "Cancel");
        cancel.click();
        d.frames(3);
        assert_eq!(d.app().session.project, before);
        assert_eq!(fs::read(&f.path).unwrap(), disk);
    }
    d.harness.get_by_role_and_label(egui::accesskit::Role::TreeItem, "Selects").focus();
    d.frames(2);
    d.ok("ui.key", json!({"key":"Enter"}));
    d.frames(3);
    let made = d.ok("ui.menu.invoke", json!({"id":"file.newSequence","params":{"name":"Assembly"}}));
    let id = ItemId(made["sequence"].as_u64().unwrap());
    assert_eq!(d.app().session.project.root.parent_of(id), Some(f.selects));
    assert_eq!(fs::read(&f.path).unwrap(), disk);
}

#[test]
fn first_close_of_a_new_bin_publishes_its_folder_without_a_sibling_edit() {
    let dir = tempfile::tempdir().unwrap();
    let f = Folder::create(dir.path());
    let mut d = f.driver();
    let folder = d.exec("file.newFolder", json!({"name":"Finishing"}))["folder"].clone();
    let bin = d.exec("file.newBin", json!({"parent":folder,"name":"Delivery"}))["bin"].clone();
    let unused = d.exec("file.newFolder", json!({"parent":folder,"name":"Alternates"}))["folder"].clone();
    let result = d.exec("file.newSequence", json!({"bin":bin,"name":"Delivery Cut"}));
    invoke(&mut d, "openBin", json!({"bin":bin,"how":"tab"}));
    invoke(&mut d, "closeBinTab", json!({"bin":bin}));
    d.click("project.closeBin.save");
    let disk = open(&f.path);
    let owner = BinId(bin.as_u64().unwrap());
    assert_eq!(disk.project.root.parent_of(ItemId(result["sequence"].as_u64().unwrap())), Some(owner));
    assert_eq!(disk.project.directory().parent(filmcraft_project::DirectoryEntry::Bin(owner)), Some(BinId(folder.as_u64().unwrap())));
    assert!(!disk.project.directory().folders.contains_key(&BinId(unused.as_u64().unwrap())));
    assert!(d.app().session.is_dirty());
}

#[test]
fn project_search_finds_a_cut_in_a_closed_bin_without_opening_other_reels() {
    for shared_listing in [false, true] {
        let dir = tempfile::tempdir().unwrap();
        let f = Folder::create(dir.path());
        let mut d = f.driver();
        if shared_listing {
            let standard = dir.path().join("With view.fcproj");
            d.exec("file.saveAs", json!({"path":standard}));
            let folder = dir.path().join("Indexed");
            filmcraft_format::project_folder::pack(&standard, &folder, filmcraft_format::atomic_write_new).unwrap();
            d.exec("file.openSharedBinList", json!({"path":folder.join("project.fcmod")}));
        }
        d.ok("ui.panel.show", json!({"panel":"Project"}));
        d.frames(3);
        let root = d.app().session.project.root.id;
        d.click(&format!("project.folder.{}.toggle", root.0));
        d.click("project.search");
        d.ok("ui.type", json!({"text":"VIEW inter"}));
        d.frames(3);
        let hit = format!("project.item.{}", f.sequence.0);
        assert!(d.element(&hit).is_some());
        assert!(d.element(&format!("project.bin.{}", f.cuts.0)).is_none());
        assert!(d.app().ui.project_panel.tabs.is_empty());
        if shared_listing {
            assert!(d.app().session.project.item(f.sequence).is_none());
            assert!(d.app().session.project.item(f.master).is_none());
        }
        d.click(&hit);
        d.frames(3);
        assert_eq!(d.app().ui.project_panel.tabs[0].bin, f.selects.0);
        assert!(d.element(&format!("projectBin.0.item.{}", f.sequence.0)).is_some());
        assert_eq!(d.app().session.state.project_selection, vec![f.sequence]);
        if shared_listing {
            assert!(d.app().session.project.item(f.master).is_none());
        }
        d.click("project.tab.project");
        d.click("project.search");
        d.ok("ui.menu.invoke", json!({"id":"edit.selectAll"}));
        d.ok("ui.key", json!({"key":"Backspace"}));
        d.frames(3);
        assert!(d.app().ui.project_search.is_empty());
        assert!(d.element(&format!("project.bin.{}", f.cuts.0)).is_none());
    }
}

#[test]
fn clip_drops_require_the_visible_contents_of_an_open_bin() {
    let dir = tempfile::tempdir().unwrap();
    let f = Folder::create(dir.path());
    let mut d = f.driver();
    let still = dir.path().join("Drop target.png");
    image::RgbaImage::new(16, 16).save(&still).unwrap();
    d.ok("ui.panel.show", json!({"panel":"Project"}));
    d.frames(3);
    let root = d.app().session.project.root.id;
    let center = |[x, y, w, h]: [f32; 4]| egui::pos2(x + w / 2.0, y + h / 2.0);
    let folder = center(d.element(&format!("project.folder.{}", root.0)).unwrap());
    let bin = center(d.element(&format!("project.bin.{}", f.cuts.0)).unwrap());
    let [x, y, w, h] = d.element("panel.Project").unwrap();
    let empty = egui::pos2(x + w / 2.0, y + h - 45.0);
    let dismiss = |d: &mut Driver| {
        d.frames(3);
        let alert = d.harness.get_by_role_and_label(egui::accesskit::Role::AlertDialog, "Drop clips inside an open bin");
        assert_eq!(alert.accesskit_node().description().as_deref(), Some("Open the destination bin, then drop the clips inside it."));
        assert!(d.harness.get_by_role_and_label(egui::accesskit::Role::Button, "OK").is_focused());
        d.ok("ui.key", json!({"key":"Enter"}));
        d.frames(3);
        assert!(d.element("project.binDrop.ok").is_none());
    };
    let before = d.app().session.project.clone();
    for target in [folder, empty, bin] {
        super::timeline_drop_ui::drop_at(&mut d.harness, target, &still);
        dismiss(&mut d);
        assert_eq!(d.app().session.project, before);
        assert_eq!(d.app().session.log.entries.back().unwrap().message, "Open the destination bin, then drop the clips inside it.");
    }
    invoke(&mut d, "openBin", json!({"bin":f.cuts,"how":"tab"}));
    let search = center(d.element("projectBin.0.search").unwrap());
    super::timeline_drop_ui::drop_at(&mut d.harness, search, &still);
    dismiss(&mut d);
    assert_eq!(d.app().session.project, before);
    let inside = center(d.element(&format!("project.binContents.{}", f.cuts.0)).unwrap());
    super::timeline_drop_ui::drop_at(&mut d.harness, inside, &still);
    assert!(d.element("project.binDrop.ok").is_none());
    let project = &d.app().session.project;
    let item = project.items.values().find(|item| item.name == "Drop target.png").unwrap();
    let item = item.id;
    assert_eq!(project.root.parent_of(item), Some(f.cuts));

    d.exec("source.open", json!({"item":item}));
    d.ok("ui.panel.show", json!({"panel":"Source"}));
    d.frames(3);
    let drag = |d: &mut Driver, target: Value| {
        d.ok("ui.drag", json!({"from":{"id":"source.drag.video"},"to":target,"steps":16}));
        d.frames(3);
    };
    d.click("project.tab.project");
    let dest = json!({"id":format!("project.bin.{}", f.selects.0)});
    for target in [json!({"x":folder.x,"y":folder.y}), json!({"x":empty.x,"y":empty.y}), dest.clone()] {
        drag(&mut d, target);
        dismiss(&mut d);
        assert_eq!(d.app().session.project.root.parent_of(item), Some(f.cuts));
        assert!(d.app().session.log.entries.iter().rev().any(|e| e.message == "Open the destination bin, then drop the clips inside it."));
    }
    invoke(&mut d, "openBin", json!({"bin":f.selects,"how":"tab"}));
    d.click("project.tab.project");
    let before = d.app().session.project.clone();
    let row = center(d.element(&format!("project.bin.{}", f.selects.0)).unwrap());
    let second = dir.path().join("Another take.png");
    fs::copy(&still, &second).unwrap();
    super::timeline_drop_ui::drop_at(&mut d.harness, row, &second);
    dismiss(&mut d);
    let tab = center(d.element("project.tab.1").unwrap());
    super::timeline_drop_ui::drop_at(&mut d.harness, tab, &second);
    dismiss(&mut d);
    drag(&mut d, dest);
    dismiss(&mut d);
    assert_eq!(d.app().session.project, before);
    d.click("project.tab.1");
    drag(&mut d, json!({"id":format!("project.binContents.{}",f.selects.0)}));
    assert_eq!(d.app().session.project.root.parent_of(item), Some(f.selects));

    invoke(&mut d, "openBin", json!({"bin":f.cuts,"how":"window"}));
    let contents = center(d.element(&format!("project.binContents.{}", f.cuts.0)).unwrap());
    super::timeline_drop_ui::drop_at(&mut d.harness, contents, &second);
    assert!(d.element("project.binDrop.ok").is_none());
    let project = &d.app().session.project;
    let imported = project.items.values().find(|item| item.name == "Another take.png").unwrap();
    assert_eq!(project.root.parent_of(imported.id), Some(f.cuts));
}

#[test]
fn project_search_reports_a_peer_claim_without_opening_the_bin() {
    let dir = tempfile::tempdir().unwrap();
    let f = Folder::create(dir.path());
    let mut d = f.driver();
    let mut bob = open(&f.path);
    d.exec("project.joinShared", json!({"name":"Alice"}));
    bob.execute("project.joinShared", json!({"name":"Bob"})).unwrap();
    bob.execute("project.setBinAccess", json!({"bin":f.selects,"access":"shared"})).unwrap();
    bob.execute("project.select", json!({"items":[f.sequence]})).unwrap();
    d.app().session.poll_shared_preview().unwrap();
    d.ok("ui.panel.show", json!({"panel":"Project"}));
    d.frames(3);
    d.click("project.search");
    d.ok("ui.type", json!({"text":"Interview"}));
    d.frames(3);
    let description = |d: &Driver| d.harness.get_by_role_and_label(egui::accesskit::Role::Button, "Interview").accesskit_node().description();
    assert_eq!(description(&d).as_deref(), Some("Selected by Bob"));
    assert!(d.app().ui.project_panel.tabs.is_empty());
    bob.execute("project.setBinAccess", json!({"bin":f.selects,"access":"readOnly"})).unwrap();
    d.app().session.poll_shared_preview().unwrap();
    d.frames(3);
    assert!(description(&d).is_none());
    assert!(d.app().ui.project_panel.tabs.is_empty());
}

#[test]
fn compatibility_requires_confirmation_to_enable_sharing() {
    let dir = tempfile::tempdir().unwrap();
    let f = Folder::create(dir.path());
    let mut d = f.driver();
    for cmd in ["project.checkCompatibility", "project.enableSharedEditing"] {
        d.ok("ui.menu.invoke", json!({"id":cmd}));
        d.frames(4);
        assert!(!d.app().session.project_sharing_enabled());
        d.click("compatibility.close");
        d.frames(3);
        assert!(!d.app().session.project_sharing_enabled());
    }
    d.ok("ui.menu.invoke", json!({"id":"project.enableSharedEditing"}));
    for _ in 0..100 {
        d.frames(2);
        if d.harness.query_by_role_and_label(egui::accesskit::Role::Button, "Enable Shared Editing").is_some() {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    d.click("compatibility.enable");
    d.frames(3);
    assert!(d.app().session.project_sharing_enabled());
    assert!(open(&f.path).project_sharing_enabled());
}

#[test]
fn portable_copy_needs_a_destination_and_confirmation() {
    let dir = tempfile::tempdir().unwrap();
    let f = Folder::create(dir.path());
    let mut d = f.driver();
    d.ok("ui.menu.invoke", json!({"id":"file.projectManager"}));
    d.frames(3);
    d.click("pm.mode.portable");
    d.frames(3);
    let draft = d.app().ui.project_manager.as_mut().unwrap();
    assert_eq!(draft.mode, "portable");
    draft.destination = dir.path().to_string_lossy().into_owned();
    d.click("pm.calculate");
    d.frames(3);
    assert!(d.app().ui.project_manager.as_ref().unwrap().estimate.is_some());
    d.click("pm.cancel");
    d.frames(3);
    assert!(d.app().ui.project_manager.is_none());
    assert!(!dir.path().join("FilmCraft Copy").exists());
}
