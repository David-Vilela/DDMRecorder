//! Small questions: yes/no and "type a name".

use eframe::egui;

use super::{Done, Pal, modal};
use crate::i18n::tr;

/// Yes / No question.
pub struct Confirm {
    id: String,
    title: String,
    text: String,
}

impl Confirm {
    pub fn new(id: &str, title: &str, text: impl Into<String>) -> Confirm {
        Confirm { id: id.into(), title: title.into(), text: text.into() }
    }

    pub fn show(&mut self, ctx: &egui::Context, p: &Pal) -> Done<()> {
        let mut res = Done::Open;
        let m = egui::Modal::new(egui::Id::unique(&self.id)).show(ctx, |ui| {
            ui.set_max_width(460.0);
            ui.label(&self.title);
            ui.add_space(4.0);
            ui.label(egui::RichText::new(&self.text).color(p.ink));
            ui.add_space(12.0);
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui.button(tr("Não")).clicked() {
                    res = Done::Cancel;
                }
                let yes = ui.button(tr("Sim"));
                if yes.clicked() || ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                    res = Done::Ok(());
                }
            });
        });
        if m.should_close() {
            res = Done::Cancel;
        }
        res
    }
}

/// A small box to type a text (a name).
pub struct AskText {
    id: String,
    title: String,
    prompt: String,
    pub value: String,
    focused: bool,
}

impl AskText {
    pub fn new(id: &str, title: &str, prompt: &str, value: &str) -> AskText {
        AskText { id: id.into(), title: title.into(), prompt: prompt.into(), value: value.into(), focused: false }
    }

    pub fn show(&mut self, ctx: &egui::Context, p: &Pal) -> Done<String> {
        let title = self.title.clone();
        let ((), ok, cancel) = modal(ctx, p, &self.id, &title, Some("OK"), |ui| {
            ui.label(&self.prompt);
            let r = ui.add(egui::TextEdit::singleline(&mut self.value).desired_width(260.0));
            if !self.focused {
                r.request_focus();
                self.focused = true;
            }
        });
        if ok || ctx.input(|i| i.key_pressed(egui::Key::Enter)) {
            return Done::Ok(self.value.clone());
        }
        if cancel { Done::Cancel } else { Done::Open }
    }
}
