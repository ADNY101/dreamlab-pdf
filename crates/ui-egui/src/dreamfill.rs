//! Local profile. Only the DPAPI envelope is ever handed to the file writer.
use crate::{theme, widgets};
use std::{io::Read, path::PathBuf};
use windows_dpapi::{Scope, decrypt_data, encrypt_data};
use zeroize::Zeroizing;

const FIELDS: [(&str, &str); 12] = [
    ("name", "Full name"),
    ("first", "First name"),
    ("last", "Last name"),
    ("email", "Email"),
    ("phone", "Phone"),
    ("street", "Street address"),
    ("unit", "Apt or unit"),
    ("city", "City"),
    ("state", "State or province"),
    ("zip", "Postal code"),
    ("country", "Country"),
    ("company", "Company"),
];
const PURPOSE: &[u8] = b"DreamLab PDF / DreamFill / v1";
type Values = [String; 12];

fn path() -> Option<PathBuf> {
    let base = PathBuf::from(std::env::var_os("LOCALAPPDATA")?);
    base.is_absolute().then(|| base.join("DreamLab PDF").join("DreamFill-v1.dpapi"))
}

fn read(file: &std::path::Path) -> Result<Option<Zeroizing<Values>>, ()> {
    let handle = match std::fs::File::open(file) {
        Ok(f) => f,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(_) => return Err(()),
    };
    let mut sealed = Vec::new();
    handle.take(65537).read_to_end(&mut sealed).map_err(|_| ())?;
    if sealed.is_empty() || sealed.len() > 65536 {
        return Err(());
    }
    let plain = Zeroizing::new(decrypt_data(&sealed, Scope::User, Some(PURPOSE)).map_err(|_| ())?);
    let values = Zeroizing::new(serde_json::from_slice::<Values>(&plain).map_err(|_| ())?);
    if values.iter().any(|s| s.chars().count() > 128 || s.chars().any(char::is_control)) {
        return Err(());
    }
    Ok(Some(values))
}

fn write(file: &std::path::Path, values: &Values) -> Result<(), ()> {
    if values.iter().all(|v| v.trim().is_empty()) || values.iter().any(|s| s.chars().count() > 128 || s.chars().any(char::is_control)) {
        return Err(());
    }
    let plain = Zeroizing::new(serde_json::to_vec(values).map_err(|_| ())?);
    let sealed = encrypt_data(&plain, Scope::User, Some(PURPOSE)).map_err(|_| ())?;
    std::fs::create_dir_all(file.parent().ok_or(())?).map_err(|_| ())?;
    crate::editing::write_atomically(file.to_str().ok_or(())?, &sealed).map_err(|_| ())
}

#[derive(Default)]
pub(crate) struct Profile {
    loaded: bool,
    saved: Option<Zeroizing<Values>>,
    draft: Option<Zeroizing<Values>>,
    deleting: bool,
    failed: bool,
    error: bool,
}

impl Profile {
    pub fn picker(&self, ui: &mut egui::Ui) -> Option<String> {
        self.saved.as_ref()?;
        let mut selected = None;
        ui.menu_button(tl!("Choose profile answer"), |ui| {
            ui.set_max_width(275.0);
            egui::ScrollArea::vertical().max_height(260.0).show(ui, |ui| {
                for (key, label) in FIELDS {
                    if let Some(value) = self.value(key) {
                        ui.label(egui::RichText::new(tl!(label)).small());
                        if ui.button(value).clicked() {
                            selected = Some(value.to_owned());
                            ui.close();
                        }
                    }
                }
            });
        });
        selected
    }
    pub fn value(&self, key: &str) -> Option<&str> {
        let index = FIELDS.iter().position(|(k, _)| *k == key)?;
        let text = self.saved.as_ref()?.get(index)?.trim();
        (!text.is_empty()).then_some(text)
    }
    pub fn cancel(&mut self) {
        self.draft = None;
        self.deleting = false;
        self.error = false;
    }
    pub fn controls(&mut self, ui: &mut egui::Ui) -> bool {
        if !self.loaded {
            self.loaded = true;
            match path().ok_or(()).and_then(|p| read(&p)) {
                Ok(values) => self.saved = values,
                Err(_) => self.failed = true,
            }
        }
        ui.separator();
        ui.horizontal_wrapped(|ui| {
            ui.label(egui::RichText::new("DreamFill").font(theme::semibold(14.0)));
            if self.draft.is_none() && !self.failed {
                let label = if self.saved.is_some() { tl!("Edit profile") } else { tl!("Set up profile") };
                if widgets::pill_button(ui, label, false).clicked() {
                    self.draft = Some(self.saved.clone().unwrap_or_default());
                }
            }
        });
        if self.failed {
            ui.label(tl!("Profile unavailable. Sign in to the original Windows account or restore the encrypted file."));
            if ui.button(tl!("Retry")).clicked() {
                self.loaded = false;
                self.failed = false;
            }
        }
        let Some(draft) = self.draft.as_mut() else { return false };
        ui.label(tl!(
            "Only fill in what you want to reuse. Windows encrypts this profile for your account. Review each suggestion before inserting it."
        ));
        ui.add_space(6.0);
        ui.horizontal_wrapped(|ui| {
            if widgets::pill_button(ui, tl!("Save profile"), true).clicked() {
                if path().ok_or(()).and_then(|p| write(&p, draft)).is_ok() {
                    self.saved = Some(draft.clone());
                    self.error = false;
                } else {
                    self.error = true;
                }
            }
        });
        let saved_now = self.saved.as_ref().is_some_and(|s| **s == **draft);
        if self.error {
            ui.label(tl!("Could not save changes. Check your entries and local storage."));
        }
        if saved_now {
            ui.label(tl!("Saved on this device"));
        }
        if ui.button(if saved_now { tl!("Return to guide") } else { tl!("Cancel") }).clicked() {
            self.cancel();
            return true;
        }
        if self.saved.is_some() {
            ui.separator();
            if self.deleting {
                ui.label(tl!("Delete the encrypted profile? Existing PDFs stay unchanged."));
                if ui.button(tl!("Confirm deletion")).clicked() {
                    if path().is_some_and(|p| std::fs::remove_file(p).is_ok()) {
                        self.saved = None;
                        self.cancel();
                    } else {
                        self.error = true;
                    }
                }
                if ui.button(tl!("Keep profile")).clicked() {
                    self.deleting = false;
                }
            } else if ui.button(tl!("Delete profile")).clicked() {
                self.deleting = true;
            }
        }
        if let Some(draft) = self.draft.as_mut() {
            for ((key, label), value) in FIELDS.iter().zip(draft.iter_mut()) {
                let response = ui.label(tl!(*label));
                ui.add(egui::TextEdit::singleline(value).id_salt(("dreamfill", key)).char_limit(128).desired_width(ui.available_width()))
                    .labelled_by(response.id);
            }
        }
        true
    }
}
