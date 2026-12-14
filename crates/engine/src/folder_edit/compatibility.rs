//! Read-only preflight of the saved revision, including unopened bins.
use crate::{EngineError, Result, Session};
use filmcraft_format::project_folder::FolderDirectory;
use filmcraft_project::MediaRef;
use serde_json::{Value, json};
use std::{collections::BTreeMap, io, path::Path};

fn path_key(path: &str) -> (String, bool) {
    let mut parts = Vec::new();
    let mut unsafe_name = false;
    for part in path.split(['/', '\\']) {
        match part {
            "" | "." => continue,
            ".." if parts.last().is_some_and(|s| *s != "..") => {
                parts.pop();
                continue;
            }
            ".." => (),
            _ => unsafe_name |= craft_docpath::names::safe_file_name(part, "_") != part,
        }
        parts.push(part);
    }
    let key = parts.iter().map(|s| if *s == ".." { *s } else { s.trim_end_matches([' ', '.']) }).collect::<Vec<_>>().join("/").to_lowercase();
    (icu_normalizer::ComposingNormalizer::new_nfc().normalize(&key).into_owned(), unsafe_name)
}

impl Session {
    pub(crate) fn check_compatibility(&mut self, _: &Value) -> Result<Value> {
        self.compatibility_job().map_err(EngineError::Other)?().map_err(|e| EngineError::Other(e.to_string()))
    }

    /// Capture only saved document state. Run the returned job off the UI thread.
    pub fn compatibility_job(&self) -> std::result::Result<impl FnOnce() -> io::Result<Value> + Send + 'static, String> {
        let revision = self.folder_revision().ok_or("Open a modular project first")?.to_owned();
        let manifest = self.path.clone().ok_or("No project path")?;
        let services = self.services.clone();
        Ok(move || {
            let path = Path::new(&manifest);
            let directory = FolderDirectory::open(path)?;
            let changed = || io::Error::other("Project changed. Reload and check again.");
            if directory.revision != revision {
                return Err(changed());
            }
            let mut seen = BTreeMap::new();
            let mut remaining = directory.remaining_item_bytes;
            let mut findings = Vec::new();
            let mut count = 0usize;
            let mut checked = 0usize;
            for (id, _) in directory.item_keys() {
                let item = directory.read_item(id, &mut remaining)?;
                let Some(media) = item.as_media() else { continue };
                for (role, reference) in [("original", Some(&media.media)), ("proxy", media.proxy.as_ref())] {
                    let Some(MediaRef::File { path: stored }) = reference else { continue };
                    checked += 1;
                    let mut warn = |reason: &str, other: Option<u64>| {
                        count += 1;
                        if findings.len() < 100 {
                            findings.push(json!({"item":id,"role":role,"path":stored.chars().take(256).collect::<String>(),"reason":reason,"other":other}));
                        }
                    };
                    let (key, unsafe_name) = path_key(stored);
                    if unsafe_name {
                        warn("unsafeName", None);
                    }
                    if stored.starts_with(['/', '\\']) || stored.contains(':') || stored.contains('\\') {
                        warn("hostPath", None);
                    }
                    let first = seen.entry(key).or_insert_with(|| (stored.clone(), id.0));
                    if &first.0 != stored {
                        warn("collision", Some(first.1));
                    }
                    let Ok(resolved) = crate::doc_path::resolve(stored, Some(path)) else {
                        warn("refused", None);
                        continue;
                    };
                    if resolved.encode_utf16().count() >= 260 || stored.encode_utf16().count() >= 260 {
                        warn("longPath", None);
                    }
                    if let Err(e) = services.file_size(&resolved) {
                        warn(if e.kind() == io::ErrorKind::NotFound { "missing" } else { "inaccessible" }, None);
                    }
                }
            }
            if FolderDirectory::published_revision(path)? != revision {
                return Err(changed());
            }
            Ok(json!({"revision":revision,"checked":checked,"count":count,"findings":findings}))
        })
    }
}

#[test]
fn portable_comparison_only() {
    assert_eq!(path_key("A/../B/É.mov").0, path_key("b\\e\u{301}.MOV").0);
    assert_ne!(path_key("../A").0, path_key("A").0);
    for name in ["NUL.mov", "COM1", "dir. /x", "a?b", "a.", "x/y*"] {
        assert!(path_key(name).1);
    }
    assert!(!path_key("../A/影片.mp4").1);
}
