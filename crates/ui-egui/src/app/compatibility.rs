//! Review the saved project before changing its sharing policy.
use super::FilmcraftApp;
use serde_json::{Value, json};
use std::sync::{Arc, Mutex, mpsc};

#[derive(Clone)]
struct Check {
    epoch: u64,
    path: Option<String>,
    revision: String,
    enable: Option<Value>,
    receiver: Arc<Mutex<mpsc::Receiver<Result<Value, String>>>>,
    report: Option<Arc<Result<Value, String>>>,
}

impl Check {
    fn poll(&self) -> Option<Result<Value, String>> {
        let result = self.receiver.lock().map_err(|_| mpsc::TryRecvError::Disconnected).and_then(|rx| rx.try_recv());
        match result {
            Ok(value) => Some(value),
            Err(mpsc::TryRecvError::Empty) => None,
            Err(mpsc::TryRecvError::Disconnected) => Some(Err(tl!("Compatibility check interrupted.").to_owned())),
        }
    }
}

fn dialog_id() -> egui::Id {
    egui::Id::unique("project-compatibility")
}

impl FilmcraftApp {
    pub(crate) fn start_compatibility(&self, ctx: &egui::Context, enable: Option<Value>) -> Result<Value, String> {
        if enable.is_some() && self.session.is_dirty() {
            return Err(tl!("Save or discard edits before enabling sharing.").to_owned());
        }
        let job = self.session.compatibility_job()?;
        let (tx, rx) = mpsc::channel();
        let check = Check {
            epoch: self.session.document_epoch,
            path: self.session.path.clone(),
            revision: self.session.folder_revision().unwrap_or_default().to_owned(),
            enable,
            receiver: Arc::new(Mutex::new(rx)),
            report: None,
        };
        let wake = ctx.clone();
        std::thread::Builder::new()
            .name("project-compatibility".into())
            .spawn(move || {
                if tx.send(job().map_err(|e| e.to_string())).is_ok() {
                    wake.request_repaint();
                }
            })
            .map_err(|e| e.to_string())?;
        ctx.data_mut(|data| data.insert_temp(dialog_id(), Some(check)));
        Ok(json!({"dialog":"compatibility"}))
    }

    pub(super) fn show_compatibility(&mut self, ctx: &egui::Context) {
        let id = dialog_id();
        let Some(mut check) = ctx.data_mut(|d| d.remove_temp::<Option<Check>>(id).flatten()) else { return };
        if self.session.document_epoch != check.epoch || self.session.path != check.path || self.session.folder_revision() != Some(check.revision.as_str()) {
            self.ui.status = tl!("Project changed. Check compatibility again.").to_owned();
            return;
        }
        if check.report.is_none() {
            check.report = check.poll().map(Arc::new);
        }
        let mut close = false;
        let mut enable = false;
        let mut collect = false;
        let modal = egui::Modal::new(id).show(ctx, |ui| {
            ui.set_width(460.);
            ui.heading(tl!("Project Compatibility"));
            ui.label(tl!("Saved originals and proxies only. Check access on each computer before editing."));
            match check.report.as_deref() {
                None => { ui.spinner(); },
                Some(Err(e)) => { ui.label(e); },
                Some(Ok(report)) => {
                    ui.label(tlf!("Checked {files} references. Found {issues} warnings.", files = report["checked"], issues = report["count"]));
                    if report["count"] != 0 {
                        ui.label(tl!("Use short, distinct filenames and relative paths. Restore missing files or relink a copy. Clip and bin labels can stay as they are."));
                        if report["count"].as_u64().unwrap_or(0) > 100 { ui.label(tl!("Showing the first 100 warnings.")); }
                        egui::ScrollArea::vertical().max_height(240.).show(ui, |ui| {
                            for f in report["findings"].as_array().into_iter().flatten() {
                                let reason = match f["reason"].as_str().unwrap_or_default() {
                                    "unsafeName" => tl!("Filename may be invalid on another system"),
                                    "hostPath" => tl!("Machine-specific path or separator"),
                                    "longPath" => tl!("Path may be too long"),
                                    "collision" => tl!("Possible name collision"),
                                    "refused" => tl!("Path blocked by document policy"),
                                    "missing" => tl!("File missing"),
                                    _ => tl!("Cannot access file"),
                                };
                                let role = if f["role"] == "proxy" { tl!("Proxy") } else { tl!("Original") };
                                ui.label(format!("{} #{} · {} · {}", role, f["item"], reason, f["path"].as_str().unwrap_or_default().escape_debug()));
                                if let Some(other) = f["other"].as_u64() { ui.label(tlf!("Compare with item {other}", other)); }
                            }
                        });
                        if self.session.is_enabled("file.projectManager") && !self.session.shared_bin_list() && !self.session.shared_session_active() {
                            let b = ui.button(tl!("Prepare Portable Copy…"));
                            self.auto.add("compatibility.collect", b.rect, tl!("Prepare Portable Copy…"));
                            collect = b.clicked();
                        }
                    }
                    if check.enable.is_some() {
                        let b = ui.add_enabled(!self.session.is_dirty(), egui::Button::new(tl!("Enable Shared Editing")));
                        self.auto.add("compatibility.enable", b.rect, tl!("Enable Shared Editing"));
                        enable = b.clicked();
                    }
                }
            }
            let b = ui.button(tl!("Close"));
            self.auto.add("compatibility.close", b.rect, tl!("Close"));
            close = b.clicked();
        });
        if close || modal.should_close() {
            return;
        }
        if collect {
            if let Err(e) = crate::menus::invoke(self, ctx, "file.projectManager", json!({})) {
                self.ui.status = e;
            } else if let Some(d) = &mut self.ui.project_manager {
                d.mode = "portable".into();
                d.destination.clear();
            }
        } else if enable {
            if let Err(e) = self.session.execute("project.enableSharedEditing", check.enable.unwrap_or_default()) {
                self.ui.status = e.to_string();
            }
        } else {
            ctx.data_mut(|data| data.insert_temp(id, Some(check)));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn poisoned_receiver_cannot_enable_sharing_even_with_a_queued_report() {
        let (tx, rx) = mpsc::channel();
        let check = Check { epoch: 0, path: None, revision: String::new(), enable: Some(json!({})), receiver: Arc::new(Mutex::new(rx)), report: None };
        assert!(check.poll().is_none());
        tx.send(Ok(json!({"count":0}))).unwrap();
        let receiver = check.receiver.clone();
        assert!(
            std::thread::spawn(move || {
                let _guard = receiver.lock().unwrap();
                panic!("interrupt compatibility check");
            })
            .join()
            .is_err()
        );
        assert!(matches!(check.poll(), Some(Err(_))));
    }
}
