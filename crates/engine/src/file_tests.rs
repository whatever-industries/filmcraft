//! `.fcproj` save/open through the command interface: schema envelope, legacy upgrade, Save a Copy,
//! Revert.

use super::*;
use serde_json::json;

fn demo() -> Session {
    let mut s = Session::default();
    s.execute("file.openDemoProject", json!({})).unwrap();
    s
}

fn temp_dir(tag: &str) -> std::path::PathBuf {
    let d = std::env::temp_dir().join(format!("fc-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

#[test]
fn saved_file_is_versioned_and_save_copy_keeps_state() {
    let d = temp_dir("schema");
    let path = d.join("p.fcproj").to_string_lossy().to_string();
    let mut s = demo();
    s.execute("file.saveAs", json!({"path": path})).unwrap();
    let v: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    assert_eq!(v["schema_version"], filmcraft_format::SCHEMA_VERSION);
    assert_eq!(v["format"], "filmcraft.project");
    s.execute("sequence.addEdit", json!({"seconds": 1.0})).unwrap();
    assert!(s.is_dirty());
    let copy = d.join("copy.fcproj").to_string_lossy().to_string();
    s.execute("file.saveCopy", json!({"path": copy})).unwrap();
    assert!(s.is_dirty(), "Save a Copy leaves the project unsaved");
    assert_eq!(s.path.as_deref(), Some(path.as_str()));
    let mut t = Session::default();
    t.execute("file.open", json!({"path": copy})).unwrap();
    assert_eq!(*t.project, *s.project);
    // Revert discards the edit.
    s.execute("file.revert", json!({})).unwrap();
    assert!(!s.is_dirty());
    assert_ne!(*t.project, *s.project);
    assert!(!Session::default().is_enabled("file.revert"), "nothing to revert to before a save");
    // No temp files left next to the project.
    let stray: Vec<_> = std::fs::read_dir(&d).unwrap().filter_map(|e| e.ok()).filter(|e| e.file_name().to_string_lossy().ends_with(".tmp")).collect();
    assert!(stray.is_empty());
    let _ = std::fs::remove_dir_all(&d);
}

#[test]
fn legacy_project_opens_and_first_save_keeps_a_backup() {
    let d = temp_dir("legacy");
    let fixture = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../format/tests/fixtures/v1-edit.fcproj");
    let path = d.join("old.fcproj");
    std::fs::copy(&fixture, &path).unwrap();
    let p = path.to_string_lossy().to_string();
    let mut s = Session::default();
    let r = s.execute("file.open", json!({"path": p})).unwrap();
    assert_eq!(r["schemaVersion"], 1);
    assert_eq!(r["migrated"], true);
    assert_eq!(s.project.name, "Legacy Edit");
    assert!(s.drain_events().iter().any(|e| matches!(e, Event::Toast { message, .. } if message.contains("Upgraded"))));
    let r = s.execute("file.save", json!({})).unwrap();
    let backup = r["backup"].as_str().unwrap().to_string();
    assert!(backup.ends_with("old (schema v1 backup).fcproj"), "{backup}");
    assert_eq!(std::fs::read(&backup).unwrap(), std::fs::read(&fixture).unwrap());
    let v: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    assert_eq!(v["schema_version"], filmcraft_format::SCHEMA_VERSION);
    // Second save: no new backup.
    assert!(s.execute("file.save", json!({})).unwrap()["backup"].is_null());
    // A file from the future is refused clearly.
    let mut v = v;
    v["schema_version"] = json!(filmcraft_format::SCHEMA_VERSION + 1);
    std::fs::write(&path, serde_json::to_vec(&v).unwrap()).unwrap();
    let e = Session::default().execute("file.open", json!({"path": p})).unwrap_err().to_string();
    assert!(e.contains("newer version of FilmCraft"), "{e}");
    let _ = std::fs::remove_dir_all(&d);
}

#[test]
fn project_is_named_after_its_file() {
    let d = temp_dir("name");
    let mut s = demo();
    let a = d.join("Apollo 11 - Tranquility.fcproj").to_string_lossy().to_string();
    s.execute("file.saveAs", json!({"path": a})).unwrap();
    assert_eq!(s.project.name, "Apollo 11 - Tranquility");
    assert_eq!(s.project.root.name, "Apollo 11 - Tranquility");
    assert!(!s.is_dirty(), "renaming on Save As is not an edit");
    // Save a Copy keeps the current name.
    let c = d.join("Backup copy.fcproj").to_string_lossy().to_string();
    s.execute("file.saveCopy", json!({"path": c})).unwrap();
    assert_eq!(s.project.name, "Apollo 11 - Tranquility");
    s.execute("file.open", json!({"path": c})).unwrap();
    assert_eq!(s.project.name, "Apollo 11 - Tranquility");
    let _ = std::fs::remove_dir_all(&d);
}

/// A bounded read refuses an oversize file before its bytes are read (audit: FilmCraft F1).
#[test]
fn bounded_read_refuses_a_file_over_the_limit() {
    let d = temp_dir("bounded-read");
    let path = d.join("p.fcproj");
    std::fs::write(&path, b"12345").unwrap();
    let path = path.to_string_lossy().to_string();
    assert_eq!(FsServices.read_file_bounded(&path, 5).unwrap(), b"12345");
    let e = FsServices.read_file_bounded(&path, 4).unwrap_err();
    assert_eq!(e.kind(), std::io::ErrorKind::InvalidData);
    assert!(e.to_string().contains("over the 4 byte limit"), "{e}");
    let _ = std::fs::remove_dir_all(&d);
}

/// #1545: `file.newProject` answers with the project it made (name and revision, as
/// `project_inspect` reports them) instead of `null`.
#[test]
fn new_project_answers_with_its_name_and_revision() {
    let mut s = Session::default();
    let r = s.execute("file.newProject", json!({"name": "Trailer"})).unwrap();
    assert_eq!(r["name"], "Trailer");
    assert_eq!(r["revision"].as_u64(), Some(s.revision));
    assert_eq!(s.project.name, "Trailer");
    let r = s.execute("file.newProject", json!({})).unwrap();
    assert_eq!(r["name"], "Untitled", "the default name");
}

/// Opening the demo after a saved project must not keep that path: Save would overwrite it.
#[test]
fn open_demo_project_clears_saved_path_so_save_does_not_overwrite() {
    let d = temp_dir("demo-path");
    let original = d.join("original.fcproj").to_string_lossy().to_string();
    let mut s = Session::default();
    s.execute("file.newProject", json!({"name": "Original"})).unwrap();
    s.execute("file.newBin", json!({"name": "ORIGINAL"})).unwrap();
    s.execute("file.saveAs", json!({"path": original})).unwrap();
    s.execute("file.openDemoProject", json!({})).unwrap();
    assert!(s.path.is_none(), "demo is unsaved, like New Project");
    let err = s.execute("file.save", json!({})).unwrap_err().to_string();
    assert!(err.contains("no path") || err.contains("Save As"), "{err}");
    let mut reopen = Session::default();
    reopen.execute("file.open", json!({"path": original})).unwrap();
    assert!(
        reopen.project.root.children.iter().any(|e| matches!(e, filmcraft_project::BinEntry::Bin(b) if b.name == "ORIGINAL")),
        "original.fcproj still has the ORIGINAL bin"
    );
    let _ = std::fs::remove_dir_all(&d);
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn editor_save_publishes_only_changed_records_and_rejects_stale_or_damaged_projects() {
    use filmcraft_format::project_folder::{ROOT, pack, unpack};
    use filmcraft_project::BinEntry;
    use std::fs;

    let temp = tempfile::tempdir().unwrap();
    let source = temp.path().join("edit.fcproj");
    let fixture = include_bytes!("../../format/tests/fixtures/v1-edit.fcproj");
    let project = filmcraft_format::decode(fixture).unwrap().project;
    fs::write(&source, filmcraft_format::encode(&project, false)).unwrap();
    let folder = temp.path().join("folder");
    pack(&source, &folder, filmcraft_format::atomic_write_new).unwrap();
    let path = folder.join(ROOT);
    let manifest = || serde_json::from_slice::<Value>(&fs::read(&path).unwrap()).unwrap();

    let mut first = Session::local_folder_editor();
    let open = first.execute("file.open", json!({"path": path})).unwrap();
    assert!(Session::default().execute("file.open", json!({"path": path})).is_err());
    let mut stale = Session::local_folder_editor();
    stale.execute("file.open", json!({"path": path})).unwrap();
    let noop = first.execute("file.save", json!({})).unwrap();
    assert_eq!(noop["folderRevision"], open["folderRevision"]);
    assert_eq!(noop["bytes"], 0);
    let before = manifest();

    let bin = first
        .project
        .root
        .children
        .iter()
        .find_map(|entry| match entry {
            BinEntry::Bin(bin) => Some(bin.id),
            _ => None,
        })
        .unwrap();
    first.execute("project.renameBin", json!({"bin":bin, "name":"Camera originals"})).unwrap();
    first.execute("file.projectSettings.general", json!({"titleSafe":[15,12]})).unwrap();
    first.execute("file.save", json!({})).unwrap();
    let saved = manifest();
    assert_eq!(saved["items"], before["items"]);
    let changes = saved["bins"].as_array().unwrap().iter().zip(before["bins"].as_array().unwrap()).filter(|(a, b)| a != b).count();
    assert_eq!(changes, 1);
    assert_ne!(saved["envelope"], before["envelope"]);

    stale.execute("project.setNotes", json!({"text":"Unsaved edits in the stale editor"})).unwrap();
    assert!(stale.execute("file.save", json!({})).unwrap_err().to_string().contains("stale project revision"));
    assert!(stale.is_dirty());
    assert_eq!(manifest(), saved);

    first.execute("project.setNotes", json!({"text":"Settings-only save"})).unwrap();
    first.execute("file.save", json!({})).unwrap();
    let settings_only = manifest();
    assert_ne!(settings_only["envelope"], saved["envelope"]);
    assert_eq!(settings_only["bins"], saved["bins"]);
    assert_eq!(settings_only["items"], saved["items"]);

    let copy = temp.path().join("reopened.fcproj");
    unpack(&folder, &copy).unwrap();
    let loaded = filmcraft_format::decode(&fs::read(copy).unwrap()).unwrap();
    assert_eq!(loaded.project.settings.title_safe, (15.0, 12.0));
    assert_eq!(loaded.project.notes, "Settings-only save");
    assert_eq!(loaded.project.root.find_bin(bin).unwrap().name, "Camera originals");

    let payload = folder.join(settings_only["items"][0][1].as_str().unwrap());
    fs::write(payload, b"corrupt record").unwrap();
    first.execute("project.setNotes", json!({"text":"This save must fail"})).unwrap();
    assert!(first.execute("file.save", json!({})).is_err());
    assert!(first.is_dirty());
    assert_eq!(manifest(), settings_only);
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn folder_autosave_keeps_the_manifest_and_recovers_a_detached_draft() {
    use filmcraft_format::project_folder::{ROOT, pack};
    use std::fs;

    let temp = tempfile::tempdir().unwrap();
    let source = temp.path().join("edit.fcproj");
    fs::write(&source, include_bytes!("../../format/tests/fixtures/v1-edit.fcproj")).unwrap();
    let folder = temp.path().join("folder");
    pack(&source, &folder, filmcraft_format::atomic_write_new).unwrap();
    let path = folder.join(ROOT);
    let previous = fs::read(&path).unwrap();
    let profile = temp.path().join("profile");
    let mut editor = Session::local_folder_editor();
    editor.start_autosave(autosave::AutosaveConfig::new(&profile)).unwrap();
    editor.execute("file.open", json!({"path":path})).unwrap();
    editor.execute("prefs.set", json!({"key":"autoSave.saveCurrentProject","value":true})).unwrap();
    editor
        .edit("Set offline originals and proxies", |p, _| {
            let media = p.item_mut(filmcraft_project::ItemId(5)).unwrap().as_media_mut().unwrap();
            media.media = filmcraft_project::MediaRef::File { path: "camera/original.mov".into() };
            media.proxy = Some(filmcraft_project::MediaRef::File { path: "proxy/offline.mov".into() });
            media.interpret.raw = Some(json!({"exposure":0.5}));
            Ok(())
        })
        .unwrap();
    editor.execute("project.setNotes", json!({"text":"Draft survives a restart"})).unwrap();
    assert!(editor.execute("file.autoSaveNow", json!({})).unwrap()["path"].is_string());
    assert_eq!(fs::read(&path).unwrap(), previous);
    assert!(editor.is_dirty());
    editor.shutdown();

    let mut recovered = Session::local_folder_editor();
    recovered.start_autosave(autosave::AutosaveConfig::new(&profile)).unwrap();
    let candidate = recovered.recovery_candidates()[0].clone();
    assert!(candidate.meta.checkpoint.is_some() && candidate.meta.clean_exit);
    let correction = recovered.persistence.as_ref().unwrap().session_dir.join("snapshot.fcproj");
    fs::create_dir(&correction).unwrap();
    assert!(recovered.execute("file.recover", json!({})).is_err());
    assert!(candidate.dir.join("session.json").is_file());
    fs::remove_dir(correction).unwrap();
    recovered.execute("file.recover", json!({})).unwrap();
    let media = recovered.project.item(filmcraft_project::ItemId(5)).unwrap().as_media().unwrap();
    assert_eq!(media.media, filmcraft_project::MediaRef::File { path: folder.join("camera").join("original.mov").to_str().unwrap().into() });
    assert_eq!(media.proxy, Some(filmcraft_project::MediaRef::File { path: folder.join("proxy").join("offline.mov").to_str().unwrap().into() }));
    assert_eq!(media.interpret.raw, Some(json!({"exposure":0.5})));
    assert!(!candidate.dir.exists());
    assert_eq!(recovered.project.notes, "Draft survives a restart");
    assert!(recovered.is_dirty());
    assert!(recovered.path.is_none());
    assert_eq!(fs::read(&path).unwrap(), previous);
    recovered.shutdown();
}
