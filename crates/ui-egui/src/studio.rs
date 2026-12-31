//! One dock for document tools. Preserve each tool's state across tab switches.
use crate::{DreamLabPdfApp, Mode, theme};
#[cfg(windows)]
#[path = "phone.rs"]
mod phone;
#[derive(Default)]
pub(crate) struct Studio {
    pub open: bool,
    selected: usize,
    intelligence: crate::intelligence::Tools,
    pub(crate) protection: crate::protection::Tools,
    workspace: crate::workspace::Tools,
    #[cfg(windows)]
    phone: phone::Phone,
}
pub(crate) fn toggle(app: &mut DreamLabPdfApp) {
    app.studio.open = !app.studio.open;
    if app.studio.open {
        app.select_mode(Mode::Read);
    }
}
pub(crate) fn panel(app: &mut DreamLabPdfApp, root: &mut egui::Ui) {
    if !app.studio.open {
        #[cfg(windows)]
        app.studio.phone.cancel();
        app.studio.workspace.stop_reading();
        return;
    }
    let mut state = std::mem::take(&mut app.studio);
    let tokens = theme::Tokens::get(root.ctx());
    let width = (root.available_width() * 0.36).clamp(315., 490.);
    egui::Panel::right("dreamlab-studio")
        .resizable(true)
        .default_size(width)
        .size_range(300.0..=700.0)
        .frame(egui::Frame::NONE.fill(tokens.panel).inner_margin(14))
        .show(root, |ui| {
            ui.horizontal(|ui| {
                ui.heading("Studio");
                ui.colored_label(tokens.accent_text, tl!("Offline"));
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui.button(tl!("Close studio")).clicked() {
                        state.open = false;
                    }
                });
            });
            ui.add_space(8.);
            let labels =
                ["DreamLens", "DreamMirror", "DreamCommand", "DreamGuard", "DreamTime", "DreamErase", "DreamRead", "DreamCapture", "DreamSpace"];
            let hints = [
                "Find amounts and patterns on this page",
                "Review matching fields across open PDFs",
                "Preview a sequence of page edits",
                "Inspect private content before sharing",
                "Compare and recover earlier versions",
                "Review scan cleanup before applying it",
                "Listen to this page with a local voice",
                "Bring in photos or a signature from your phone",
                "Organize pages and reopen saved layouts",
            ];
            ui.spacing_mut().item_spacing.y = 5.;
            let columns = if ui.available_width() < 317. { 2 } else { 3 };
            let button_width = ((ui.available_width() - 4. * (columns - 1) as f32) / columns as f32).floor();
            for first in (0..labels.len()).step_by(columns) {
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 4.;
                    for i in first..(first + columns).min(labels.len()) {
                        let active = state.selected == i;
                        let button = egui::Button::selectable(active, egui::RichText::new(labels[i]).size(12.))
                            .corner_radius(7)
                            .fill(if active { tokens.accent_soft } else { tokens.panel })
                            .stroke(egui::Stroke::new(1., if active { tokens.accent } else { tokens.border }));
                        let response = ui.add_sized([button_width, 29.], button).on_hover_text(hints[i]);
                        if response.clicked() {
                            state.selected = i;
                        }
                        if response.has_focus() {
                            let keys = [
                                (egui::Key::ArrowLeft, -1),
                                (egui::Key::ArrowRight, 1),
                                (egui::Key::ArrowUp, -(columns as isize)),
                                (egui::Key::ArrowDown, columns as isize),
                            ];
                            for (key, offset) in keys {
                                if let Some(next) = i.checked_add_signed(offset).filter(|&n| n < labels.len())
                                    && ui.input_mut(|input| input.consume_key(egui::Modifiers::NONE, key))
                                {
                                    state.selected = next;
                                    ui.data_mut(|d| d.insert_temp(egui::Id::new("studio-keyboard"), next));
                                    ui.ctx().request_repaint();
                                }
                            }
                        }
                        let focus = egui::Id::new("studio-keyboard");
                        if ui.data(|d| d.get_temp::<usize>(focus)) == Some(i) {
                            ui.data_mut(|d| d.remove::<usize>(focus));
                            response.request_focus();
                        }
                    }
                });
            }
            if state.selected != 6 || !state.open {
                state.workspace.stop_reading();
            }
            ui.separator();
            ui.add_space(5.);
            let i = state.selected;
            #[cfg(windows)]
            if i != 7 || !state.open {
                state.phone.cancel();
            }
            egui::ScrollArea::vertical().id_salt(("studio-scroll", i)).auto_shrink([false, false]).show(ui, |ui| {
                ui.push_id(i, |ui| match i / 3 {
                    0 => state.intelligence.show(app, ui, i % 3),
                    1 => state.protection.show(app, ui, i % 3),
                    _ => {
                        #[cfg(windows)]
                        if i == 7 && state.open {
                            state.phone.show(app, ui);
                            ui.separator();
                        }
                        state.workspace.show(app, ui, i % 3)
                    }
                });
            });
        });
    app.studio = state;
}
