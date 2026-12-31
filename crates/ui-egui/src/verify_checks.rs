//! Advisory checks only. No field values are persisted, logged or shown in warnings.
use super::{FormField, Kind, contact_key, field_flags};
use dreamlab_pdf_engine::Document;
use dreamlab_pdf_fonts::{helvetica_width, wrap};
use std::collections::BTreeMap;

type Target = (usize, [f64; 4]);
#[derive(Default)]
pub(super) struct Checks {
    generation: Option<u64>,
    conflicts: Vec<(Target, Target)>,
    clipped: Vec<Target>,
    instructions: Vec<Target>,
    request: Option<Target>,
    conflict: usize,
    overflow: usize,
    attachment: usize,
}

fn attachment_request(label: &str) -> bool {
    if label.len() > 500 {
        return false;
    }
    let text = label.to_ascii_lowercase();
    let s = text.trim_start_matches(|c: char| !c.is_ascii_alphabetic());
    if ["optional", "if applicable", "if available", "if any", "if required", "do not", "not required", "where applicable", "if needed", "unless "]
        .iter()
        .any(|p| s.contains(p))
    {
        return false;
    }
    [
        "attach ",
        "please attach ",
        "must attach ",
        "you must attach ",
        "include a copy of ",
        "enclose a copy of ",
        "please enclose ",
        "required attachment",
        "attachment required",
        "attachments required",
        "supporting documents required",
        "proof of identity required",
    ]
    .iter()
    .any(|p| s.starts_with(p))
}

// Do not compare distinct roles, households or address lines simply because
// a field name ends in a number. Confirmations and repeated contact fields
// are compared only inside the same parent field.
fn identity(name: &str) -> Option<(&str, &'static str)> {
    if name.len() > 160 {
        return None;
    }
    let (scope, leaf) = name.rsplit_once('.').unwrap_or(("", name));
    let label: String = leaf.chars().filter(|c| c.is_ascii_alphanumeric()).map(|c| c.to_ascii_lowercase()).collect();
    let label = label.strip_prefix("confirm").or_else(|| label.strip_prefix("reenter")).or_else(|| label.strip_prefix("repeat")).unwrap_or(&label);
    let label = label.strip_suffix("confirmation").or_else(|| label.strip_suffix("confirm")).unwrap_or(label);
    let key = contact_key(label)?;
    if !matches!(key, "email" | "phone") {
        return None;
    }
    Some((scope, key))
}
fn comparable(key: &str, value: &str) -> String {
    if key == "phone" && value.chars().all(|c| c.is_ascii_digit() || matches!(c, '-' | '(' | ')' | '+' | '.' | ' ')) {
        value.chars().filter(char::is_ascii_digit).collect()
    } else {
        value.trim().to_lowercase()
    }
}
fn size(da: &str) -> Option<f64> {
    let mut previous = "";
    let mut found = None;
    for token in da.split_ascii_whitespace().take(128) {
        if token == "Tf" {
            found = previous.parse::<f64>().ok().filter(|n| (0.0..=1000.).contains(n));
        }
        previous = token;
    }
    found
}
fn may_clip(f: &FormField, text: &str, rect: [f64; 4], rotation: i64) -> bool {
    if f.max_len.is_some_and(|max| max > 0 && text.chars().count() > max) {
        return true;
    }
    if f.has(field_flags::COMB) || text.is_empty() || text.len() > 8192 {
        return false;
    }
    let Some(font_size) = size(&f.da) else {
        return false;
    };
    // Auto-sized fields shrink as far as 4 pt in the appearance writer.
    let em = if font_size == 0. { 4. } else { font_size };
    let [x, y, r, t] = rect;
    let (w, h) = if rotation % 180 == 90 { (t - y, r - x) } else { (r - x, t - y) };
    if !(w > 0. && h > 0. && w.is_finite() && h.is_finite()) {
        return false;
    }
    if !f.has(field_flags::MULTILINE) {
        return text.contains(['\n', '\r']) || helvetica_width(text, em) > w * 1.06 || 0.925 * em > h * 1.06;
    }
    let normalized = text.replace("\r\n", "\n");
    let width = (w - 4.).max(1.);
    if helvetica_width(&normalized, em) > width * (h / em).ceil() * 1.3 {
        return true;
    }
    if text.len() > 2048 {
        return normalized.lines().count() as f64 * em > h;
    }
    let lines = wrap(&normalized, em, width);
    ((lines.len().saturating_sub(1) as f64) * 1.15 + 0.925) * em > h * 1.06
}

impl Checks {
    pub(super) fn inspect_page(&mut self, doc: &Document, page: usize) {
        if self.instructions.len() >= 128 {
            return;
        }
        if let Some(line) = doc.text_lines(page).into_iter().take(4096).find(|l| !l.invisible && l.decodable && attachment_request(&l.text)) {
            self.instructions.push((page, line.rect));
        }
    }
    pub(super) fn refresh(&mut self, doc: &Document) {
        if self.generation == Some(doc.edit_generation()) {
            return;
        }
        self.generation = Some(doc.edit_generation());
        self.conflicts.clear();
        self.clipped.clear();
        self.request = None;
        let mut seen = BTreeMap::new();
        for f in doc.form.iter().take(8192) {
            if f.has(field_flags::PASSWORD) || f.kind == Kind::Signature || f.kind == Kind::PushButton {
                continue;
            }
            let mut visible = f.widgets.iter().filter(|w| !w.hidden && w.page.is_some_and(|p| p < doc.info.pages.len()));
            let Some(widget) = visible.next() else {
                continue;
            };
            let Some(page) = widget.page else {
                continue;
            };
            let target = (page, widget.rect);
            if self.request.is_none()
                && (f.has(field_flags::FILE_SELECT) && f.has(field_flags::REQUIRED)
                    || attachment_request(&f.name)
                    || f.tooltip.as_deref().is_some_and(attachment_request))
            {
                self.request = Some(target);
            }
            if f.kind != Kind::Text || f.has(field_flags::FILE_SELECT) {
                continue;
            }
            let Some(value) = f.value.first().filter(|s| !s.trim().is_empty()) else {
                continue;
            };
            if value.len() <= 256
                && let Some((scope, key)) = identity(&f.name)
            {
                let normalized = comparable(key, value);
                if !normalized.is_empty() {
                    let (first, original) = seen.entry((scope, key)).or_insert_with(|| (target, normalized.clone()));
                    if normalized != *original {
                        self.conflicts.push((*first, target));
                    }
                }
            }
            if let Some(w) = std::iter::once(widget).chain(visible).find(|w| may_clip(f, value, w.rect, w.rotation))
                && let Some(p) = w.page
            {
                self.clipped.push((p, w.rect));
            }
        }
    }
    pub(super) fn panel(&mut self, ui: &mut egui::Ui, doc: &Document) -> Option<Target> {
        let mut jump = None;
        let count = self.conflicts.len();
        if count > 0 {
            self.conflict %= count;
            let (a, b) = self.conflicts[self.conflict];
            ui.label(format!("Contact answers differ · {} / {count}", self.conflict + 1));
            ui.horizontal_wrapped(|ui| {
                if ui.small_button(format!("First · p. {}", a.0 + 1)).clicked() {
                    jump = Some(a);
                }
                if ui.small_button(format!("Compare · p. {}", b.0 + 1)).clicked() {
                    jump = Some(b);
                }
                if count > 1 && ui.small_button("Next pair").clicked() {
                    self.conflict = (self.conflict + 1) % count;
                }
            });
        }
        let count = self.clipped.len();
        if count > 0 {
            self.overflow %= count;
            let target = self.clipped[self.overflow];
            if ui
                .small_button(format!("Check text fit · {} / {count} · p. {}", self.overflow + 1, target.0 + 1))
                .on_hover_text("Text may exceed the field or character limit. Check the printable result.")
                .clicked()
            {
                jump = Some(target);
                self.overflow = (self.overflow + 1) % count;
            }
        }
        if doc.info.attachments.is_empty() && !doc.info.annotations.iter().any(|a| a.subtype == "FileAttachment") {
            let count = self.instructions.len().max(usize::from(self.request.is_some()));
            if count > 0 {
                self.attachment %= count;
                if let Some(target) = self.instructions.get(self.attachment).copied().or(self.request) {
                    ui.small(
                        "An attachment may be requested. No file is embedded. Check whether to send it separately or use Comment → Attach file.",
                    );
                    if ui.small_button(format!("Check request · p. {}", target.0 + 1)).clicked() {
                        jump = Some(target);
                        self.attachment = (self.attachment + 1) % count;
                    }
                }
            }
        }
        jump
    }
}

#[cfg(test)]
mod verify_tests {
    use super::*;
    #[test]
    fn requests_and_distinct_contacts() {
        assert!(attachment_request("2. Please attach proof of insurance."));
        assert!(!attachment_request("Do not attach receipts."));
        assert!(!attachment_request("Attach supporting letter if applicable."));
        assert_eq!(identity("Applicant.Email"), identity("Applicant.Confirm e-mail"));
        assert_ne!(identity("Applicant.Email"), identity("Spouse.Email"));
        assert!(identity("Address2").is_none());
        assert_eq!(comparable("phone", "(123) 456-7890"), comparable("phone", "1234567890"));
    }
    #[test]
    fn form_warnings_refresh_after_edit() {
        let data = b"%PDF-1.7
1 0 obj << /Type /Catalog /Pages 2 0 R /AcroForm << /Fields [5 0 R 6 0 R 7 0 R] /DA (/Helv 11 Tf 0 g) >> >> endobj
2 0 obj << /Type /Pages /Kids [3 0 R] /Count 1 /MediaBox [0 0 300 400] >> endobj
3 0 obj << /Type /Page /Parent 2 0 R /Annots [5 0 R 6 0 R 7 0 R] >> endobj
5 0 obj << /Type /Annot /Subtype /Widget /FT /Tx /T (Email) /V (a@b.test) /P 3 0 R /Rect [20 330 240 355] >> endobj
6 0 obj << /Type /Annot /Subtype /Widget /FT /Tx /T (Confirm Email) /V (verylongaddress@b.test) /P 3 0 R /Rect [20 140 95 165] >> endobj
7 0 obj << /Type /Annot /Subtype /Widget /FT /Tx /T (Email2) /Ff 8192 /V (ignore-this-password) /P 3 0 R /Rect [20 110 27 135] >> endobj
trailer << /Root 1 0 R >>
%%EOF";
        let mut app = dreamlab_pdf_engine::Session::new();
        let id = app.open("test.pdf", None, std::sync::Arc::new(data.to_vec()), None).unwrap();
        let mut checks = Checks::default();
        checks.refresh(app.get(id).unwrap());
        assert_eq!(checks.conflicts.len(), 1);
        assert_eq!(checks.clipped.len(), 1);
        app.apply(
            id,
            dreamlab_pdf_engine::Edit::SetFieldValue {
                name: "Confirm Email".into(),
                value: dreamlab_pdf_engine::FieldValue::Text("A@b.test".into()),
            },
        )
        .unwrap();
        checks.refresh(app.get(id).unwrap());
        assert!(checks.conflicts.is_empty() && checks.clipped.is_empty());
    }
}
