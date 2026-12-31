//! Per-document, in-memory review. Suggestions are never treated as required fields.
use crate::{
    DreamLabPdfApp, Mode, QuickTool,
    canvas::{DocView, Fit},
    theme::{self, Tokens},
    widgets,
};
use dreamlab_pdf_engine::{Edit, FieldValue, FormField, Shape};
use dreamlab_pdf_engine::{FormFieldKind as Kind, detect, field_flags};
use egui::{Color32, RichText, Stroke};
#[path = "verify_checks.rs"]
mod verify_checks;

fn contact_key(label: &str) -> Option<&'static str> {
    if label.len() > 100 {
        return None;
    }
    let normalized: String = label.chars().filter(|c| !c.is_whitespace() && !matches!(c, '-' | '_' | ':')).flat_map(char::to_lowercase).collect();
    if normalized == "addressline2" || normalized == "address2" {
        return Some("unit");
    }
    match normalized.trim_end_matches(|c: char| c.is_ascii_digit()) {
        "email" | "emailaddress" => Some("email"),
        "phone" | "telephone" | "phonenumber" => Some("phone"),
        "fullname" | "name" | "yourname" => Some("name"),
        "address" | "street" | "streetaddress" | "addressline" => Some("street"),
        "apt" | "unit" | "apartment" | "addressline2" => Some("unit"),
        "city" | "town" => Some("city"),
        "state" | "province" => Some("state"),
        "zip" | "zipcode" | "postalcode" => Some("zip"),
        "country" => Some("country"),
        "company" | "companyname" | "organization" => Some("company"),
        "firstname" | "givenname" => Some("first"),
        "lastname" | "surname" => Some("last"),
        _ => None,
    }
}

fn suggest<'a>(step: &Step, fields: &'a [FormField]) -> Option<&'a str> {
    if !step.native || step.kind != Kind::Text {
        return None;
    }
    let key = contact_key(&step.label)?;
    let dest = fields.iter().find(|f| f.name == step.label && f.widgets.iter().any(|w| w.page == Some(step.page) && w.rect == step.rect))?;
    if dest.has(field_flags::PASSWORD) || dest.value.iter().any(|s| !s.is_empty()) {
        return None;
    }
    let mut values = fields
        .iter()
        .filter(|f| f.kind == Kind::Text && !f.has(field_flags::PASSWORD) && f.widgets.iter().any(|w| !w.hidden) && contact_key(&f.name) == Some(key))
        .filter_map(|f| f.value.first())
        .map(|v| v.trim())
        .filter(|s| !s.is_empty());
    let value = values.next()?;
    (value.len() <= 128 && !value.chars().any(char::is_control) && values.all(|v| v == value)).then_some(value)
}

#[derive(Clone, Copy, PartialEq)]
enum Status {
    Pending,
    Reviewed,
    Skipped,
}

struct Step {
    page: usize,
    rect: [f64; 4],
    label: String,
    kind: Kind,
    native: bool,
    required: bool,
    status: Status,
}

pub(crate) struct Guide {
    checks: verify_checks::Checks,
    review_jump: Option<(usize, [f64; 4])>,
    steps: Vec<Step>,
    cursor: usize,
    through: usize,
    pages: usize,
    jump: bool,
    old_fit: Fit,
    old_zoom: f32,
    old_guides: bool,
    limited: bool,
}

impl Guide {
    pub fn committed(&mut self, edit: &Edit) -> bool {
        let Some(s) = self.steps.get_mut(self.cursor) else { return false };
        let [l, b, r, t] = s.rect;
        let answered = match edit {
            Edit::SetFieldValue { name, value } if s.native && name == &s.label => match value {
                FieldValue::Text(v) => !v.trim().is_empty(),
                FieldValue::Check(v) => *v,
                FieldValue::Choice(v) => !v.is_empty(),
                _ => false,
            },
            Edit::AddAnnotation(a) if !s.native && a.page == s.page => {
                let (x, y) = match &a.shape {
                    Shape::Mark { rect, .. } if s.kind == Kind::CheckBox => ((rect[0] + rect[2]) * 0.5, (rect[1] + rect[3]) * 0.5),
                    Shape::Typewriter { rect, .. } if s.kind == Kind::Text => (rect[0], (rect[1] + rect[3]) * 0.5),
                    _ => return false,
                };
                x >= l - 2.0 && x <= r + 2.0 && y >= b - 2.0 && y <= t + 2.0
            }
            _ => false,
        };
        if answered {
            s.status = Status::Reviewed;
            self.cursor += 1;
            self.jump = true;
        }
        answered
    }
    pub fn target(&self) -> Option<(usize, [f64; 4])> {
        self.steps.get(self.cursor).map(|s| (s.page, s.rect))
    }
    pub fn waiting(&self) -> Option<usize> {
        (self.cursor == self.steps.len() && self.through < self.pages && !self.limited).then_some(self.through)
    }
    pub fn take_jump(&mut self) -> Option<(usize, [f64; 4])> {
        if let Some(target) = self.review_jump.take() {
            self.jump = false;
            return Some(target);
        }
        if self.jump && self.target().is_some() {
            self.jump = false;
            self.target()
        } else {
            None
        }
    }
}

pub fn stop(view: &mut DocView) {
    if let Some(g) = view.guide.take() {
        view.fit = g.old_fit;
        view.zoom = g.old_zoom;
        view.hide_guides = g.old_guides;
        view.goto = Some((view.current, 0.0));
    }
}

pub fn start(app: &mut DreamLabPdfApp) {
    let Some((i, id)) = app.active_ids() else { return };
    let Some(doc) = app.session.get(id) else { return };
    let pages = doc.info.pages.len();
    if pages == 0 {
        return;
    }
    app.select_mode(Mode::Sign);
    app.quick_tool = QuickTool::Select;
    let v = &mut app.views[i];
    if v.guide.is_none() {
        v.guide = Some(Guide {
            checks: Default::default(),
            review_jump: None,
            steps: Vec::new(),
            cursor: 0,
            through: 0,
            pages,
            jump: true,
            old_fit: v.fit,
            old_zoom: v.zoom,
            old_guides: v.hide_guides,
            limited: false,
        });
        v.hide_guides = false;
        v.go_to_page(0);
    }
}

// Read only the page being visited, so starting a large document does not block on every page.
fn discover(app: &mut DreamLabPdfApp, ctx: &egui::Context) {
    let Some((i, id)) = app.active_ids() else { return };
    let Some(doc) = app.session.get(id) else { return };
    let v = &mut app.views[i];
    let Some(g) = v.guide.as_mut() else { return };
    if doc.info.pages.len() != g.pages {
        stop(v);
        return;
    }
    let Some(page) = g.waiting() else { return };
    let Some(info) = doc.info.pages.get(page) else { return };
    if doc.allows_annotation()
        && (v.fill_targets.as_ref().is_none_or(|(p, _)| *p != page) || (v.scan.page == Some(page) && (!v.scan.ready || !v.scan.hits.is_empty())))
    {
        return;
    }
    let begin = g.steps.len();
    g.checks.inspect_page(doc, page);
    if doc.allows_form_filling() {
        for f in doc.form.iter().filter(|f| !f.read_only() && f.kind != Kind::PushButton) {
            if f.kind == Kind::Signature && doc.signatures.iter().any(|sig| sig.field == f.name && sig.signed) {
                continue;
            }
            let Some(w) = f.widgets.iter().find(|w| !w.hidden && w.page == Some(page)) else { continue };
            if f.kind == Kind::Signature && g.steps.iter().any(|s| s.native && s.page == page && s.rect == w.rect && s.label == f.name) {
                continue;
            }
            if g.steps.len() >= 8192 {
                g.limited = true;
                break;
            }
            g.steps.push(Step {
                page,
                rect: w.rect,
                label: f.name.chars().take(101).collect(),
                kind: f.kind,
                native: true,
                required: f.has(field_flags::REQUIRED),
                status: Status::Pending,
            });
        }
    }
    if doc.allows_annotation()
        && let Some((_, targets)) = &v.fill_targets
    {
        for c in targets {
            if g.steps.len() >= 8192 {
                g.limited = true;
                break;
            }
            let check = c.kind == detect::Kind::CheckBox;
            let name = c.name.trim_end_matches(|c: char| c.is_ascii_digit()).trim();
            let generic = name.is_empty() || matches!(name, "Text" | "Check Box");
            let label =
                if generic { if check { tl!("Checkbox") } else { tl!("Writing area") }.to_string() } else { c.name.chars().take(100).collect() };
            let lower = label.to_lowercase();
            let kind = if check {
                Kind::CheckBox
            } else if lower.contains("signature") || lower.starts_with("sign here") || lower.starts_with("initials") {
                Kind::Signature
            } else {
                Kind::Text
            };
            g.steps.push(Step { page, rect: c.rect, label, kind, native: false, required: false, status: Status::Pending });
        }
    }
    let key = |s: &Step| info.user_to_view(s.rect[0] as f32, s.rect[3] as f32);
    if let Some(slice) = g.steps.get_mut(begin..) {
        slice.sort_by(|a, b| {
            let (a, b) = (key(a), key(b));
            a[1].total_cmp(&b[1]).then(a[0].total_cmp(&b[0]))
        });
    }
    g.through += 1;
    g.jump = true;
    ctx.request_repaint();
}

pub fn panel(app: &mut DreamLabPdfApp, ui: &mut egui::Ui) {
    if app.mode != Mode::Sign {
        return;
    }
    discover(app, ui.ctx());
    let Some((i, id)) = app.active_ids() else { return };
    let Some(doc) = app.session.get(id) else { return };
    let Some(g) = app.views[i].guide.as_mut() else { return };
    g.checks.refresh(doc);
    let t = Tokens::get(ui.ctx());
    let mut reuse = None;
    let (mut close, mut save, mut sign, mut moved) = (false, false, false, false);
    let reviewed = g.steps.iter().filter(|s| s.status == Status::Reviewed).count();
    let skipped = g.steps.iter().filter(|s| s.status == Status::Skipped).count();
    let empty_required = |f: &FormField| {
        f.has(field_flags::REQUIRED)
            && f.kind != Kind::Signature
            && !f.read_only()
            && f.kind != Kind::PushButton
            && f.widgets.iter().any(|w| !w.hidden)
            && f.value.iter().all(|s| s.trim().is_empty())
    };
    let missing = doc.form.iter().filter(|f| empty_required(f)).count();
    let unsigned = |f: &FormField| {
        f.kind == Kind::Signature && f.widgets.iter().any(|w| !w.hidden) && !doc.signatures.iter().any(|sig| sig.field == f.name && sig.signed)
    };
    let unsigned_count = doc.form.iter().filter(|f| unsigned(f)).count();
    let unvisited = doc.form.iter().filter(|f| unsigned(f)).find_map(|f| {
        let w = f.widgets.iter().find(|w| !w.hidden && w.page.is_some_and(|p| p >= g.through && p < g.pages))?;
        let page = w.page?;
        (!g.steps.iter().any(|s| s.native && s.label == f.name && s.page == page)).then_some((f, page, w.rect))
    });
    let needs_review = |s: &Step| {
        if s.kind != Kind::Signature {
            return false;
        }
        if s.native {
            return doc.form.iter().any(|f| f.name == s.label && unsigned(f));
        }
        let [l, b, r, t] = s.rect;
        !doc.info.annotations.iter().any(|a| {
            let [x, y, u, v] = a.rect.map(f64::from);
            a.page == s.page && a.fill_sign && matches!(a.subtype.as_str(), "Ink" | "Stamp") && x < r && u > l && y < t && v > b && (u - x) > 18.0
        })
    };
    let paper = g.steps.iter().filter(|s| !s.native && needs_review(s)).count();
    egui::Panel::right("autopilot").resizable(false).exact_size(268.0).frame(egui::Frame::NONE.fill(t.panel).inner_margin(16)).show(ui, |ui| {
        egui::ScrollArea::vertical().show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.label(RichText::new("Autopilot").font(theme::semibold(20.0)).color(t.text));
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    close = crate::icons::button(ui, "x", 26.0, false, tl!("Close Autopilot")).clicked();
                });
            });
            ui.label(RichText::new(tl!("Offline  ·  On this device")).color(if t.dark() {
                Color32::from_rgb(101, 228, 202)
            } else {
                Color32::from_rgb(0, 112, 100)
            }));
            ui.add_space(14.0);
            ui.label(format!("{reviewed} / {} {}   ·   {skipped} {}", g.steps.len(), tl!("reviewed"), tl!("skipped")));
            ui.add(egui::ProgressBar::new(reviewed as f32 / g.steps.len().max(1) as f32).desired_height(5.0).fill(t.accent));
            ui.add_space(6.0);
            ui.label(RichText::new(format!("{}  {} / {}", tl!("Pages scanned"), g.through, g.pages)).small().color(t.text_muted));
            #[cfg(windows)]
            if app.dreamfill.controls(ui) {
                return;
            }
            ui.separator();
            ui.label(RichText::new("DreamVerify").font(theme::semibold(14.0)));
            if let Some((page, rect)) = g.checks.panel(ui, doc) {
                if let Some(index) = g.steps.iter().position(|s| s.native && s.page == page && s.rect == rect) {
                    g.cursor = index;
                }
                g.review_jump = Some((page, rect));
                app.quick_tool = QuickTool::Select;
            }
            if unsigned_count > 0 {
                ui.colored_label(t.accent_text, format!("{unsigned_count} {}", tl!("unsigned PDF signature fields")));
            }
            if paper > 0 {
                ui.label(format!("{paper} {}", tl!("possible signature lines to check")));
            }
            if unsigned_count + paper > 0 {
                if let Some(index) = g
                    .steps
                    .iter()
                    .enumerate()
                    .cycle()
                    .skip(g.cursor.saturating_add(1))
                    .take(g.steps.len())
                    .find(|(_, s)| needs_review(s))
                    .map(|(idx, _)| idx)
                {
                    if widgets::pill_button(ui, tl!("Find missing signature"), false).clicked() {
                        g.cursor = index;
                        g.jump = true;
                        app.quick_tool = QuickTool::Select;
                    }
                } else if let Some((field, page, rect)) = unvisited
                    && g.steps.len() < 8192
                {
                    if widgets::pill_button(ui, tl!("Find missing signature"), false).clicked() {
                        g.cursor = g.steps.len();
                        g.steps.push(Step {
                            page,
                            rect,
                            label: field.name.clone(),
                            kind: Kind::Signature,
                            native: true,
                            required: field.has(field_flags::REQUIRED),
                            status: Status::Pending,
                        });
                        g.jump = true;
                        app.quick_tool = QuickTool::Select;
                    }
                } else {
                    ui.label(tl!("Check the remaining pages for signature fields."));
                }
            } else {
                ui.label(RichText::new(tl!("No unsigned fields found so far. Check scanned pages visually.")).small().color(t.text_muted));
            }
            ui.add_space(12.0);
            if let Some(s) = g.steps.get_mut(g.cursor) {
                egui::Frame::NONE.fill(t.card).stroke(Stroke::new(1.0, t.border)).corner_radius(12).inner_margin(12).show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.label(RichText::new(format!("{} {}   /   {} {}", tl!("Page"), s.page + 1, tl!("Field"), g.cursor + 1)).color(t.accent_text));
                    ui.label(RichText::new(&s.label).font(theme::semibold(17.0)));
                    let source = if s.required {
                        tl!("Required by PDF")
                    } else if s.native {
                        tl!("PDF field")
                    } else {
                        tl!("Suggested area")
                    };
                    ui.label(RichText::new(source).small().color(t.text_muted));
                    let from_pdf = suggest(s, &doc.form);
                    #[cfg(windows)]
                    if !s.native && s.kind == Kind::Text && doc.allows_annotation() {
                        let [l, b, r, t] = s.rect;
                        let occupied = doc.info.annotations.iter().any(|a| {
                            let [x, y, u, v] = a.rect.map(f64::from);
                            a.page == s.page && a.fill_sign && x < r && u > l && y < t && v > b
                        });
                        if !occupied && let Some(value) = app.dreamfill.picker(ui) {
                            reuse = Some(crate::fill_sign::typed(
                                s.page,
                                [l + 1.0, (b + t) * 0.5 + crate::fill_sign::TEXT_SIZE * 0.6],
                                &value,
                                &app.comment_prefs.author,
                            ));
                        }
                    }
                    if let Some(value) = from_pdf {
                        ui.add_space(6.0);
                        ui.label(tl!("From this PDF"));
                        ui.label(RichText::new(value).color(t.accent_text));
                        if widgets::pill_button(ui, tl!("Use this answer"), false).clicked() {
                            reuse = Some(Edit::SetFieldValue { name: s.label.clone(), value: FieldValue::Text(value.to_owned()) });
                        }
                    }
                    #[cfg(windows)]
                    if from_pdf.is_none()
                        && s.kind == Kind::Text
                        && s.native
                        && let Some(f) = doc
                            .form
                            .iter()
                            .find(|f| f.name == s.label && f.widgets.iter().any(|w| !w.hidden && w.page == Some(s.page) && w.rect == s.rect))
                        && !f.read_only()
                        && !f.has(field_flags::PASSWORD)
                        && f.value.iter().all(|s| s.is_empty())
                        && let Some(key) = contact_key(&s.label).or_else(|| f.tooltip.as_deref().and_then(contact_key))
                        && let Some(value) = app.dreamfill.value(key)
                        && f.max_len.is_none_or(|n| value.chars().count() <= n as usize)
                    {
                        ui.label(tl!("From your profile"));
                        ui.label(RichText::new(value).color(t.accent_text));
                        if widgets::pill_button(ui, tl!("Use profile answer"), true).clicked() {
                            reuse = Some(Edit::SetFieldValue { name: f.name.clone(), value: FieldValue::Text(value.to_owned()) });
                        }
                    }
                    ui.add_space(10.0);
                    ui.label(match s.kind {
                        Kind::CheckBox | Kind::Radio => tl!("Click the highlighted box if it applies."),
                        Kind::Signature if s.native => tl!("Click the field to open certificate signing."),
                        Kind::Signature => tl!("Choose Sign, then click the highlighted line."),
                        Kind::Combo | Kind::List => tl!("Click the field to choose an option."),
                        _ => tl!("Click the highlight to type. Press Enter to finish."),
                    });
                    ui.add_space(8.0);
                    ui.horizontal_wrapped(|ui| {
                        if widgets::pill_button(ui, tl!("Locate"), false).clicked() {
                            g.jump = true;
                        }
                        if !s.native && s.kind != Kind::CheckBox {
                            sign = widgets::ghost_button(ui, "signature", tl!("Sign here")).clicked();
                        }
                    });
                });
                ui.add_space(10.0);
                ui.horizontal_wrapped(|ui| {
                    if widgets::pill_button(ui, tl!("Reviewed"), true).clicked() {
                        s.status = Status::Reviewed;
                        moved = true;
                    }
                    if widgets::pill_button(ui, tl!("Skip"), false).clicked() {
                        s.status = Status::Skipped;
                        moved = true;
                    }
                });
                if moved {
                    g.cursor += 1;
                }
            } else if let Some(page) = g.waiting() {
                ui.spinner();
                ui.label(format!("{} {}", tl!("Checking page"), page + 1));
            } else {
                ui.heading(tl!("Review"));
                if g.limited {
                    ui.label(tl!("Guide limit reached. Check remaining pages manually."));
                }
                if g.steps.is_empty() {
                    ui.label(tl!("No fields detected. Use the toolbar to place text or marks manually."));
                }
                ui.label(tl!("Check the document before saving. Reviewed areas can still be blank."));
                if let Some(index) = g.steps.iter().position(|s| s.status == Status::Pending)
                    && widgets::pill_button(ui, tl!("Review remaining"), false).clicked()
                {
                    g.cursor = index;
                    moved = true;
                }
                if widgets::pill_button(ui, tl!("Save as…"), true).clicked() {
                    save = true;
                }
            }
            ui.add_space(8.0);
            if missing > 0 {
                ui.colored_label(t.accent_text, format!("{missing} {}", tl!("required PDF fields appear empty")));
                if g.cursor == g.steps.len()
                    && g.waiting().is_none()
                    && widgets::pill_button(ui, tl!("Find required field"), false).clicked()
                    && let Some(index) = g.steps.iter().position(|s| s.required && doc.form.iter().any(|f| f.name == s.label && empty_required(f)))
                {
                    g.cursor = index;
                    moved = true;
                }
            }
            if let Some(index) = g.steps.iter().position(|s| s.status == Status::Skipped)
                && widgets::pill_button(ui, tl!("Review skipped"), false).clicked()
            {
                g.cursor = index;
                moved = true;
            }
            if g.cursor > 0 && widgets::ghost_button(ui, "chevron-up", tl!("Previous field")).clicked() {
                g.cursor -= 1;
                moved = true;
            }
            ui.separator();
            for (index, s) in g.steps.iter().enumerate().skip(g.cursor.saturating_sub(3)).take(9) {
                let mark = match s.status {
                    Status::Reviewed => "✓",
                    Status::Skipped => "–",
                    Status::Pending => "·",
                };
                if ui.selectable_label(index == g.cursor, format!("{mark}  {} {}   ·   {}", tl!("Page"), s.page + 1, s.label)).clicked() {
                    g.cursor = index;
                    moved = true;
                }
            }
        });
    });
    if moved {
        g.jump = true;
        app.quick_tool = QuickTool::Select;
    }
    if close {
        #[cfg(windows)]
        app.dreamfill.cancel();
        stop(&mut app.views[i]);
        app.quick_tool = QuickTool::Select;
    }
    if let Some(edit) = reuse {
        app.apply_edit(edit);
    }
    if save {
        app.run_command("file.save_as");
    }
    if sign {
        app.execute("sign.fill.signature");
    }
}
