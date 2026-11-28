//! Gather all choices before submitting a single revision-bound Save.
use super::FilmcraftApp;
use serde_json::{Value, json};

#[derive(Clone, Default)]
struct ReviewDialog {
    review: Value,
    choices: Value,
    previous_focus: Option<egui::Id>,
}

impl FilmcraftApp {
    pub(super) fn show_shared_save(&mut self, ctx: &egui::Context) {
        let id = egui::Id::unique("shared-save-review");
        let previous = ctx.data_mut(|data| data.remove_temp::<ReviewDialog>(id));
        let Some(review) = self.session.shared_save_conflict().cloned() else {
            if let Some(focus) = previous.and_then(|dialog| dialog.previous_focus) {
                ctx.memory_mut(|memory| memory.request_focus(focus));
            }
            return;
        };
        let previous_focus = previous.as_ref().map(|dialog| dialog.previous_focus).unwrap_or_else(|| ctx.memory(|memory| memory.focused()));
        let prior = previous.filter(|dialog| dialog.review == review);
        let first_frame = prior.is_none();
        let mut choices = prior.map(|dialog| dialog.choices).unwrap_or_else(|| json!({"revision":review["revision"]}));
        let names = review["names"].as_object();
        let next = names.and_then(|names| names.iter().find(|(key, _)| choices["names"].get(*key).is_none()));
        let (title, labels, prefix) = if let Some((item, pair)) = next {
            let title = tlf!("Choose name for item {item}", item = item);
            let saved = tlf!("Use saved name “{name}”", name = pair["saved"].as_str().unwrap_or_default());
            let mine = tlf!("Use my name “{name}”", name = pair["proposed"].as_str().unwrap_or_default());
            (title, [saved, mine], format!("shared.name.{item}"))
        } else {
            let labels = [("saved", tl!("Use Saved Margin")), ("proposed", tl!("Use My Margin"))]
                .map(|(field, label)| format!("{}  {}% × {}%", label, review[field][0], review[field][1]));
            (tl!("Choose Title-Safe Margin").to_owned(), labels, "shared.margin".to_owned())
        };
        let needs_claim =
            next.and_then(|(item, _)| item.parse().ok()).map(filmcraft_project::ItemId).is_some_and(|id| !self.session.state.project_selection.contains(&id));
        let mut dismiss = false;
        let modal = egui::Modal::new(id).show(ctx, |ui| {
            ui.heading(&title);
            ui.label(tl!("Your edits will be saved together after the last choice."));
            if needs_claim {
                ui.label(tl!("To use your name, close this dialog and select the item after its holder releases it."));
            }
            for (label, value) in labels.iter().zip(["saved", "mine"]) {
                let button = ui.add_enabled(value == "saved" || !needs_claim, egui::Button::new(label));
                self.auto.add(&format!("{prefix}.{value}"), button.rect, label);
                if first_frame && value == "saved" {
                    button.request_focus();
                }
                if button.clicked() {
                    if let Some((item, _)) = next {
                        choices["names"][item] = json!(value);
                    } else {
                        choices["margin"] = json!(value);
                    }
                }
            }
            let close = ui.button(tl!("Close without saving"));
            self.auto.add("shared.save.dismiss", close.rect, tl!("Close without saving"));
            dismiss = close.clicked();
        });
        ctx.accesskit_node_builder(modal.response.id, |node| {
            node.set_role(egui::accesskit::Role::Dialog);
            node.set_label(title);
        });
        let complete = names.is_none_or(|pairs| pairs.keys().all(|key| choices["names"].get(key).is_some()))
            && (review.get("saved").is_none() || choices.get("margin").is_some());
        // Keep the old focus until the next frame confirms the dialog closed.
        let pending = if complete { json!({"revision":review["revision"]}) } else { choices.clone() };
        ctx.data_mut(|data| data.insert_temp(id, ReviewDialog { review, choices: pending, previous_focus }));
        if dismiss || modal.should_close() {
            let _ = crate::menus::invoke(self, ctx, "project.dismissSharedSave", json!({}));
        } else if complete && let Err(error) = crate::menus::invoke(self, ctx, "file.save", choices) {
            self.ui.status = error;
        }
    }
}
