//! Offline tools. Selection analysis is local, field changes are opt-in and
//! instructions compile only to the explicitly supported engine edits.
use crate::{DreamLabPdfApp, widgets};
use dreamlab_pdf_engine::{DocId, Edit, FieldValue, FormField, FormFieldKind, field_flags};
use std::collections::BTreeMap;

#[derive(Default)]
pub(crate) struct Tools {
    source: Option<(DocId, u64)>,
    input: String,
    days: i32,
    percent: f64,
    mirror: Option<Vec<Target>>,
    history: Vec<(DocId, u64)>,
    instruction: String,
    preview: Option<Result<Plan, String>>,
    note: String,
}
impl Tools {
    pub fn show(&mut self, app: &mut DreamLabPdfApp, ui: &mut egui::Ui, tool: usize) {
        let Some((index, id)) = app.active_ids() else {
            *self = Self::default();
            ui.label(tl!("Open a PDF to use these tools."));
            return;
        };
        let Some(doc) = app.session.get(id) else { return };
        let generation = doc.edit_generation();
        let copy = doc.permissions().is_none_or(|p| p.copy()) && (!doc.info.encrypted || doc.editable());
        let changed = self.source != Some((id, generation));
        if changed {
            self.input.clear();
            self.mirror = None;
            self.preview = None;
            if self.source.map(|s| s.0) != Some(id) {
                self.note.clear();
                self.instruction.clear();
            }
            self.source = Some((id, generation));
        }
        match tool {
            0 if copy => {
                let selected = app.views.get(index).and_then(|v| v.selected_text());
                if changed || self.input.is_empty() {
                    if let Some(s) = &selected {
                        self.input = s.chars().take(16000).collect();
                    }
                }
                ui.small(tl!("Select text on the page or paste a date, amounts or table below."));
                ui.horizontal_wrapped(|ui| {
                    if ui.add_enabled(selected.is_some(), egui::Button::new(tl!("Use selection"))).clicked()
                        && let Some(s) = selected
                    {
                        self.input = s.chars().take(16000).collect();
                    }
                    if ui.button(tl!("Read this page")).clicked() {
                        self.input = doc
                            .reading_lines(app.views[index].current)
                            .iter()
                            .filter(|l| !l.invisible)
                            .flat_map(|l| l.text.chars().chain(['\n']))
                            .take(16000)
                            .collect();
                    }
                });
                self.lens(ui);
            }
            1 if copy => self.mirror_ui(app, id, ui),
            2 => self.command(app, ui, index, id),
            _ => {
                ui.label(tl!("This PDF restricts copying."));
            }
        }
        if !self.note.is_empty() && tool != 0 {
            ui.separator();
            ui.label(&self.note);
        }
    }
    fn lens(&mut self, ui: &mut egui::Ui) {
        ui.add(
            egui::TextEdit::multiline(&mut self.input)
                .desired_width(f32::INFINITY)
                .desired_rows(4)
                .char_limit(16000)
                .hint_text(tl!("Try $45.25 and $29.00 or 2027-01-18")),
        );
        let s = self.input.trim();
        if s.is_empty() {
            return;
        }
        if self.input.chars().count() >= 16000 {
            ui.label(tl!("16,000 character limit reached. Shorten the selection before calculating."));
            return;
        }
        if let Some(date) = shift_date(s, 0) {
            ui.strong(tl!("Calendar days"));
            ui.horizontal_wrapped(|ui| {
                ui.add(egui::DragValue::new(&mut self.days).range(-3650..=3650).suffix(" days"));
                for d in [7, 14, 30, 90] {
                    if ui.small_button(format!("+{d}")).clicked() {
                        self.days = d;
                    }
                }
            });
            if let Some(new) = shift_date(&date, self.days) {
                copy_row(ui, &new);
            }
        } else if s.starts_with("https://") || s.starts_with("http://") {
            ui.strong(tl!("Link preview · offline"));
            if let Some((_, tail)) = s.split_once("://") {
                let host = tail.split(['/', '?', '#']).next().unwrap_or_default().rsplit('@').next().unwrap_or_default();
                ui.monospace(host);
            }
            ui.small(tl!("No connection made. Check the full address before opening it."));
        } else {
            let values: Vec<i64> = s.split_whitespace().filter_map(cents).collect();
            if !values.is_empty() {
                let sum: i64 = values.iter().sum();
                let amount = sum as f64 / 100.;
                ui.strong(format!("{} {}   ·   {amount:.2}", values.len(), tl!("amounts")));
                ui.small(tl!("Only standalone numbers with a decimal point or whole units. Check the values before using the sum."));
                ui.collapsing(tl!("Included values"), |ui| {
                    ui.label(values.iter().map(|&v| format!("{:.2}", v as f64 / 100.)).collect::<Vec<_>>().join(" + "));
                });
                ui.horizontal_wrapped(|ui| {
                    ui.label(tl!("Adjust by"));
                    ui.add(egui::DragValue::new(&mut self.percent).speed(0.1).range(-100.0..=1000.).suffix("%"));
                });
                let change = amount * self.percent / 100.;
                ui.small(format!("{}{change:.2}", if change >= 0. { "+" } else { "" }));
                copy_row(ui, &format!("{:.2}", amount + change));
            }
        }
        ui.separator();
        ui.small(format!("{} {}   ·   {} {}", s.split_whitespace().count(), tl!("words"), s.chars().count(), tl!("characters")));
        ui.horizontal_wrapped(|ui| {
            if ui.button(tl!("Copy text")).clicked() {
                ui.ctx().copy_text(s.to_owned());
            }
            if s.contains('\n')
                && ui
                    .button(tl!("Copy for spreadsheet"))
                    .on_hover_text(tl!("Split columns at tabs or two spaces. Formula-like cells are escaped."))
                    .clicked()
            {
                let rows = s
                    .lines()
                    .map(|line| {
                        line.replace('\t', "  ")
                            .split("  ")
                            .map(str::trim)
                            .filter(|c| !c.is_empty())
                            .map(|c| if c.starts_with(['=', '+', '-', '@']) { format!("'{c}") } else { c.to_owned() })
                            .collect::<Vec<_>>()
                            .join("\t")
                    })
                    .collect::<Vec<_>>();
                ui.ctx().copy_text(rows.join("\n"));
            }
        });
    }
}

fn copy_row(ui: &mut egui::Ui, s: &str) {
    ui.horizontal_wrapped(|ui| {
        ui.heading(s);
        if ui.small_button(tl!("Copy result")).clicked() {
            ui.ctx().copy_text(s.to_owned());
        }
    });
}
fn cents(s: &str) -> Option<i64> {
    let s = s.trim_end_matches([',', ';']);
    let neg = s.starts_with('-') || (s.starts_with('(') && s.ends_with(')'));
    let s = s.strip_prefix('(').and_then(|t| t.strip_suffix(')')).unwrap_or(s);
    let s = s.strip_prefix(['-', '+']).unwrap_or(s);
    let s = s.strip_prefix('$').unwrap_or(s);
    let (whole, decimal) = s.split_once('.').unwrap_or((s, ""));
    let groups = whole.split(',').collect::<Vec<_>>();
    if whole.len() > 13
        || decimal.len() > 2
        || !decimal.bytes().all(|c| c.is_ascii_digit())
        || groups.iter().enumerate().any(|(i, v)| {
            v.is_empty() || !v.bytes().all(|c| c.is_ascii_digit()) || (groups.len() > 1 && ((i == 0 && v.len() > 3) || (i > 0 && v.len() != 3)))
        })
    {
        return None;
    }
    let units = groups.concat().parse::<i64>().ok()?;
    if units > 9_999_999_999 {
        return None;
    }
    let frac = if decimal.is_empty() { 0 } else { decimal.parse::<i64>().ok()? * if decimal.len() == 1 { 10 } else { 1 } };
    Some((units * 100 + frac) * if neg { -1 } else { 1 })
}
fn shift_date(s: &str, delta: i32) -> Option<String> {
    if delta.unsigned_abs() > 3650 {
        return None;
    }
    let parts = s.split(['-', '/']).map(str::parse::<i32>).collect::<Result<Vec<_>, _>>().ok()?;
    let &[a, b, c] = parts.as_slice() else { return None };
    let (mut y, mut m, mut d) = if a >= 1000 {
        (a, b, c)
    } else if s.contains('/') {
        (c, a, b)
    } else {
        return None;
    };
    let month = |y: i32, m: i32| match m {
        2 if y % 4 == 0 && (y % 100 != 0 || y % 400 == 0) => 29,
        2 => 28,
        4 | 6 | 9 | 11 => 30,
        _ => 31,
    };
    if !(1000..=9999).contains(&y) || !(1..=12).contains(&m) || !(1..=month(y, m)).contains(&d) {
        return None;
    }
    for _ in 0..delta.unsigned_abs() {
        d += delta.signum();
        if d > month(y, m) {
            d = 1;
            m += 1;
            if m > 12 {
                m = 1;
                y += 1;
            }
        }
        if d < 1 {
            m -= 1;
            if m < 1 {
                m = 12;
                y -= 1;
            }
            d = month(y, m);
        }
    }
    (1000..=9999).contains(&y).then(|| format!("{y:04}-{m:02}-{d:02}"))
}

struct Target {
    id: DocId,
    version: u64,
    field: String,
    source: String,
    old: String,
    new: String,
    pages: String,
    approved: bool,
}
fn field_key(f: &FormField) -> Option<String> {
    if f.kind != FormFieldKind::Text
        || f.has(field_flags::PASSWORD)
        || f.name.len() > 128
        || f.value.len() > 1
        || f.widgets.is_empty()
        || f.widgets.iter().any(|w| w.hidden || w.page.is_none())
        || f.value.first().is_some_and(|s| s.len() > 1024)
    {
        return None;
    }
    let k = f.name.chars().filter(|c| !c.is_whitespace() && !matches!(c, '-' | '_' | ':')).flat_map(char::to_lowercase).collect::<String>();
    let key = match k.as_str() {
        "emailaddress" | "email" => "email",
        "telephone" | "phonenumber" | "phone" => "phone",
        "zipcode" | "postalcode" | "zip" => "zip",
        "givenname" | "firstname" => "firstname",
        "surname" | "lastname" => "lastname",
        "yourname" | "fullname" => "fullname",
        "" => return None,
        other => other,
    };
    Some(key.to_owned())
}
fn targets(app: &DreamLabPdfApp, source: DocId) -> Vec<Target> {
    let mut results = Vec::new();
    let Some(doc) = app.session.get(source) else { return results };
    // Discard ambiguous source matches, including repeated keys with different values.
    let mut answers: BTreeMap<String, Option<(&str, &str)>> = BTreeMap::new();
    for f in doc.form.iter().take(4096) {
        let Some(k) = field_key(f) else { continue };
        let Some(value) = f.value.first().filter(|s| !s.trim().is_empty()) else { continue };
        answers
            .entry(k)
            .and_modify(|v| {
                if v.is_some_and(|(_, old)| old != value.as_str()) {
                    *v = None;
                }
            })
            .or_insert(Some((&f.name, value)));
    }
    for view in app.views.iter().filter(|v| v.id != source) {
        let Some(target) = app.session.get(view.id) else { continue };
        if target.is_signed() || !target.allows_form_filling() || target.form.len() > 4096 || target.permissions().is_some_and(|p| !p.copy()) {
            continue;
        }
        let mut counts = BTreeMap::new();
        for field in target.form.iter() {
            *counts.entry(field.name.as_str()).or_insert(0usize) += 1;
        }
        for field in target.form.iter() {
            if field.read_only() || field.locked() || counts.get(field.name.as_str()) != Some(&1) {
                continue;
            }
            let Some(k) = field_key(field) else { continue };
            let Some(Some(&(from, value))) = answers.get(&k).map(Option::as_ref) else { continue };
            let old = field.value.first().map(String::as_str).unwrap_or("");
            if old == value || field.max_len.is_some_and(|m| value.chars().count() > m) {
                continue;
            }
            let pages = field.widgets.iter().filter_map(|w| w.page).map(|v| v.saturating_add(1).to_string()).take(100).collect::<Vec<_>>().join(", ");
            results.push(Target {
                id: target.id,
                version: target.edit_generation(),
                field: field.name.clone(),
                source: from.to_owned(),
                old: old.to_owned(),
                new: value.to_owned(),
                pages,
                approved: false,
            });
            if results.len() >= 200 {
                return results;
            }
        }
    }
    results
}
fn refresh(app: &mut DreamLabPdfApp, id: DocId) {
    // Background documents may contain scripts. Do not execute their UI requests
    // (for example Print or Save As) against the foreground tab.
    let _ = app.session.take_js_output(id);
    if let Some(doc) = app.session.get(id)
        && let Some(v) = app.views.iter_mut().find(|v| v.id == id)
    {
        v.document_changed(&doc.info);
    }
}

struct Plan {
    steps: Vec<(String, Edit)>,
    current: usize,
    pages: usize,
    order: Vec<String>,
}

fn number(s: &str) -> Option<usize> {
    match s {
        "one" | "first" => Some(1),
        "two" | "second" => Some(2),
        "three" | "third" => Some(3),
        "four" | "fourth" => Some(4),
        "five" | "fifth" => Some(5),
        "six" | "sixth" => Some(6),
        "seven" | "seventh" => Some(7),
        "eight" | "eighth" => Some(8),
        "nine" | "ninth" => Some(9),
        "ten" | "tenth" => Some(10),
        "eleven" | "eleventh" => Some(11),
        "twelve" | "twelfth" => Some(12),
        other => {
            let digits = other.trim_end_matches(|c: char| c.is_ascii_alphabetic());
            let n = digits.parse::<usize>().ok()?;
            let suffix = match (n % 100, n % 10) {
                (11..=13, _) => "th",
                (_, 1) => "st",
                (_, 2) => "nd",
                (_, 3) => "rd",
                _ => "th",
            };
            (digits == other || other.strip_prefix(digits) == Some(suffix)).then_some(n)
        }
    }
}
fn page_index(s: &str, n: usize, cur: usize) -> Result<usize, String> {
    let p = match s.trim() {
        "last" | "final" => Some(n),
        "current" | "this" => cur.checked_add(1),
        "next" => cur.checked_add(2),
        "previous" | "prior" => Some(cur),
        "penultimate" | "second last" | "second-to-last" => n.checked_sub(1),
        v => number(v),
    };
    p.filter(|i| (1..=n).contains(i)).map(|i| i - 1).ok_or_else(|| format!("Choose a page between 1 and {n} instead of “{s}”."))
}
fn page_set(spec: &str, n: usize, cur: usize, last: &[usize]) -> Result<Vec<usize>, String> {
    let list = spec
        .trim()
        .replace(" through ", "-")
        .replace(" to ", "-")
        .replace(" thru ", "-")
        .replace(" - ", "-")
        .replace(", and ", ",")
        .replace(" and ", ",")
        .replace("all except ", "all excluding ")
        .replace(" except ", " excluding ");
    let (list, excluded) = list.split_once(" excluding ").map_or((list.as_str(), None), |(s, e)| (s, Some(e)));
    let mut selected = std::collections::BTreeSet::new();
    for part in list.split(',').map(str::trim) {
        match part {
            "it" | "them" | "these" | "those" | "the copies" | "copies" | "copy" if !last.is_empty() => selected.extend(last.iter().copied()),
            "every" | "all" | "everything" | "entire document" | "whole document" => selected.extend(0..n),
            "odd" | "all odd" | "every odd" | "odd numbered" | "odd-numbered" => selected.extend((0..n).step_by(2)),
            "even" | "all even" | "every even" | "even numbered" | "even-numbered" => selected.extend((1..n).step_by(2)),
            "second-to-last" => {
                selected.insert(page_index(part, n, cur)?);
            }
            v if v.starts_with("last ") || v.starts_with("first ") || v.starts_with("next ") => {
                let (prefix, count) = v.split_once(' ').ok_or("Specify a count.")?;
                let k = number(count).filter(|k| (1..=n).contains(k)).ok_or("Check the number of pages to select.")?;
                let start = match prefix {
                    "last" => n - k,
                    "next" => cur + 1,
                    _ => 0,
                };
                if start + k > n {
                    return Err("Not enough following pages.".into());
                }
                selected.extend(start..start + k);
            }
            v => {
                if let Some((a, b)) = v.split_once('-') {
                    let (a, b) = (page_index(a, n, cur)?, page_index(b, n, cur)?);
                    if a > b {
                        return Err("Use an ascending page range. Use Reverse to change its order.".into());
                    }
                    selected.extend(a..=b);
                } else {
                    selected.insert(page_index(v, n, cur)?);
                }
            }
        }
        if selected.len() > 500 {
            return Err("Choose up to 500 pages per step.".into());
        }
    }
    if let Some(rest) = excluded {
        if rest.contains(" excluding ") {
            return Err("Use one exclusion list.".into());
        }
        for p in page_set(rest, n, cur, last)? {
            selected.remove(&p);
        }
    }
    if selected.is_empty() {
        return Err("No pages match. Specify page numbers or a range.".into());
    }
    Ok(selected.into_iter().collect())
}
fn describe(pages: &[usize]) -> String {
    let mut runs = vec![];
    let mut iter = pages.iter().copied().peekable();
    while let Some(a) = iter.next() {
        let mut end = a;
        while iter.next_if_eq(&(end + 1)).is_some() {
            end += 1;
        }
        runs.push(if end > a { format!("{}–{}", a + 1, end + 1) } else { (a + 1).to_string() });
    }
    runs.join(", ")
}
fn direction(spec: &str) -> Result<(&str, i64), String> {
    for (turn, d) in [
        ("90 degrees counterclockwise", -90),
        ("90 degrees clockwise", 90),
        ("90 degrees left", -90),
        ("90 degrees right", 90),
        ("270 degrees clockwise", -90),
        ("270 degrees counterclockwise", 90),
        ("to the left", -90),
        ("to the right", 90),
        ("to left", -90),
        ("to right", 90),
        ("counterclockwise", -90),
        ("anticlockwise", -90),
        ("clockwise", 90),
        ("right", 90),
        ("left", -90),
        ("upside down", 180),
        ("180 degrees", 180),
        ("90 degrees", 90),
        ("270 degrees", -90),
        ("180", 180),
    ] {
        if let Some(s) = spec.strip_suffix(turn).and_then(|v| v.strip_suffix(' ')) {
            return Ok((s.strip_suffix(" by").unwrap_or(s), d));
        }
        if let Some(s) = spec.strip_prefix(turn).and_then(|v| v.strip_prefix(' ')) {
            return Ok((s, d));
        }
    }
    Err("Give a rotation direction. Try “Rotate pages 1–3 right” or “Turn the last page upside down”.".into())
}
fn plan(text: &str, n: usize, current: usize, width: f64, height: f64) -> Result<Plan, String> {
    if n == 0 || current >= n || text.len() > 4096 || n > 10_000 {
        return Err("Use a short instruction on a document with up to 10,000 pages.".into());
    }
    let mut plan = Plan { steps: vec![], current, pages: n, order: (1..=n).map(|i| i.to_string()).collect() };
    let mut last = Vec::new();
    let mut script = text
        .to_ascii_lowercase()
        .replace(['–', '—'], "-")
        .replace('°', " degrees")
        .replace("counter-clockwise", "counterclockwise")
        .replace("counter clockwise", "counterclockwise")
        .replace(" and then ", "\n")
        .replace(" then ", "\n")
        .replace(". ", "\n");
    for verb in ["rotate", "turn", "duplicate", "move", "swap", "switch", "reverse", "add", "insert", "append", "copy", "reorder", "put", "exchange"]
    {
        for sep in [" and ", ", "] {
            script = script.replace(&format!("{sep}{verb} "), &format!("\n{verb} "));
        }
    }
    for raw in script.split(['\n', ';']).map(str::trim).filter(|s| !s.is_empty()) {
        if plan.steps.len() >= 12 {
            return Err("Use up to 12 steps at a time.".into());
        }
        let s = raw.trim_end_matches(['.', ',', '?', '!']).trim();
        let s = s.strip_prefix("could you ").or_else(|| s.strip_prefix("can you ")).or_else(|| s.strip_prefix("would you ")).unwrap_or(s);
        let words = s.split_whitespace().filter(|w| !matches!(*w, "please" | "the" | "page" | "pages")).collect::<Vec<_>>();
        let Some((verb, rest)) = words.split_first() else { return Err("Specify a page action.".into()) };
        let spec = rest.join(" ");
        let n = plan.pages;
        let original = (current + 1).to_string();
        let cur = plan.order.iter().position(|v| v == &original).unwrap_or(current);
        let select = |s: &str| page_set(s, n, cur, &last);
        let (label, edit, next) = match *verb {
            "turn" | "rotate" => {
                let (set, degrees) = direction(&spec)?;
                let pages = select(set)?;
                (format!("Rotate {}  ·  {degrees}°", describe(&pages)), Edit::RotatePages { pages: pages.clone(), degrees }, pages)
            }
            "duplicate" | "copy" => {
                let pages = select(&spec)?;
                if pages.len() > 100 {
                    return Err("Duplicate up to 100 pages per step.".into());
                }
                let at = pages.last().copied().ok_or("Select pages to duplicate.")? + 1;
                let copies = pages.iter().map(|&i| format!("{}′", plan.order[i])).collect::<Vec<_>>();
                plan.order.splice(at..at, copies);
                let next = (at..at + pages.len()).collect();
                (format!("Duplicate {} after page {at}", describe(&pages)), Edit::DuplicatePages { pages }, next)
            }
            "add" | "append" | "insert" => {
                if !width.is_finite() || !height.is_finite() || width <= 0. || height <= 0. {
                    return Err("Cannot determine page size.".into());
                }
                let cleaned = spec.strip_prefix("a ").unwrap_or(&spec);
                let (count, tail) = if let Some(t) = cleaned.strip_prefix("blank") {
                    (1, t)
                } else if let Some((k, t)) = cleaned.split_once(" blank") {
                    (number(k).filter(|i| (1..=10).contains(i)).ok_or("Insert 1–10 blank pages.")?, t)
                } else {
                    return Err("Try “Insert a blank page after page 2”.".into());
                };
                let at = match tail.trim() {
                    "" | "at end" | "to end" => n,
                    "at start" | "at beginning" | "at front" => 0,
                    v if v.starts_with("before ") => page_index(&v[7..], n, cur)?,
                    v if v.starts_with("after ") => page_index(&v[6..], n, cur)? + 1,
                    _ => return Err("Specify before or after a page number.".into()),
                };
                let edits = (at..at + count).map(|at| Edit::InsertBlankPage { at, width, height }).collect();
                plan.order.splice(at..at, (0..count).map(|_| String::from("blank")));
                (
                    format!("Insert {count} blank at {}  ·  {width:.0} × {height:.0} pt", at + 1),
                    Edit::Batch { label: "Insert blanks".into(), edits },
                    (at..at + count).collect(),
                )
            }
            "move" | "put" => {
                let (src, placement, dst) = [" before ", " after ", " to "]
                    .into_iter()
                    .find_map(|p| spec.rsplit_once(p).map(|(s, d)| (s, p.trim(), d)))
                    .or_else(|| spec.strip_suffix(" first").map(|s| (s, "to", "front")))
                    .or_else(|| spec.strip_suffix(" last").map(|s| (s, "to", "end")))
                    .ok_or("Try “Move pages 2–4 after page 6” or “Put the last page first”.")?;
                let pages = select(src)?;
                let remaining = n - pages.len();
                let at = match (placement, dst) {
                    ("to", "front" | "start" | "beginning" | "top" | "first") => 0,
                    ("to", "end" | "back" | "bottom" | "last") => remaining,
                    ("to", v) => page_index(v.strip_prefix("position ").unwrap_or(v), remaining + 1, cur)?,
                    (_, v) => {
                        let target = page_index(v, n, cur)?;
                        if pages.contains(&target) {
                            return Err("Choose a destination outside the moved pages.".into());
                        }
                        target - pages.partition_point(|p| *p < target) + usize::from(placement == "after")
                    }
                };
                let group = pages.iter().map(|&i| plan.order[i].clone()).collect::<Vec<_>>();
                for &i in pages.iter().rev() {
                    plan.order.remove(i);
                }
                plan.order.splice(at..at, group);
                let next = (at..at + pages.len()).collect();
                (format!("Move {} to position {}", describe(&pages), at + 1), Edit::MovePages { pages, to: at }, next)
            }
            "reverse" | "swap" | "switch" | "exchange" | "reorder" => {
                let mut order = if *verb == "reorder" {
                    let list = spec.strip_prefix("as ").or_else(|| spec.strip_prefix("to ")).unwrap_or(&spec);
                    let ids =
                        list.replace(", and ", ",").replace(" and ", ",").split(',').map(|v| page_index(v, n, cur)).collect::<Result<Vec<_>, _>>()?;
                    if ids.len() != n || ids.iter().collect::<std::collections::BTreeSet<_>>().len() != n {
                        return Err("List every page exactly once. Try “Reorder 3, 1, 2”.".into());
                    }
                    ids
                } else {
                    let mut ids = (0..n).collect::<Vec<_>>();
                    if *verb == "reverse" {
                        let s = spec.strip_prefix("order of ").unwrap_or(&spec);
                        let subset = select(if matches!(s, "" | "order" | "document") { "all" } else { s })?;
                        if subset.len() < 2 || subset.len() > 100 {
                            return Err("Reverse a selection of 2–100 pages.".into());
                        }
                        for (&pos, &source) in subset.iter().zip(subset.iter().rev()) {
                            ids[pos] = source;
                        }
                    } else {
                        let pair = select(&spec.replace(" with ", ","))?;
                        let &[a, b] = pair.as_slice() else {
                            return Err("Swap exactly two pages.".into());
                        };
                        ids.swap(a, b);
                    }
                    ids
                };
                let mut live = (0..n).collect::<Vec<_>>();
                let mut edits = Vec::new();
                let mut changed = vec![];
                for (target, &source) in order.iter().enumerate() {
                    if target != source {
                        changed.push(target);
                    }
                    if live[target] == source {
                        continue;
                    }
                    let from = live.iter().position(|&p| p == source).ok_or("Invalid page sequence.")?;
                    if edits.len() >= 100 {
                        return Err("Choose a smaller reorder of up to 100 moves.".into());
                    }
                    edits.push(Edit::MovePages { pages: vec![from], to: target });
                    live.remove(from);
                    live.insert(target, source);
                }
                if edits.is_empty() {
                    return Err("The requested order is already in place.".into());
                }
                plan.order = order.drain(..).map(|i| plan.order[i].clone()).collect();
                (format!("{verb}  ·  positions {}", describe(&changed)), Edit::Batch { label: "Page order".into(), edits }, changed)
            }
            "delete" | "remove" | "erase" | "overwrite" | "save" | "send" => {
                return Err("This action requires the dedicated document tools. No steps were applied.".into());
            }
            _ => return Err(format!("Unrecognized step “{raw}”. Try one of the examples.")),
        };
        plan.pages = plan.order.len();
        last = next;
        plan.steps.push((label, edit));
    }
    if plan.steps.is_empty() {
        return Err("Enter one or more instructions.".into());
    }
    Ok(plan)
}
impl Tools {
    fn command(&mut self, app: &mut DreamLabPdfApp, ui: &mut egui::Ui, index: usize, id: DocId) {
        let Some(doc) = app.session.get(id) else { return };
        if !doc.allows_assembly() || doc.is_signed() {
            ui.label(tl!("Page commands need an editable, unsigned PDF."));
            return;
        }
        let current = app.views[index].current;
        let Some(page) = doc.info.pages.get(current) else { return };
        if self.preview.as_ref().is_some_and(|p| p.as_ref().is_ok_and(|p| p.current != current)) {
            self.preview = None;
        }
        ui.strong(&doc.name);
        ui.small(tl!("Type in English. Join actions with “then” or use a separate line for each step."));
        if ui
            .add(
                egui::TextEdit::multiline(&mut self.instruction)
                    .char_limit(1024)
                    .desired_rows(3)
                    .desired_width(f32::INFINITY)
                    .hint_text(tl!("Move the last two pages to the front then rotate them left")),
            )
            .changed()
        {
            self.preview = None;
            self.note.clear();
        }
        ui.horizontal_wrapped(|ui| {
            for example in ["Rotate current page right", "Rotate even pages left", "Duplicate last page", "Add a blank page"] {
                if ui.small_button(example).clicked() {
                    if self.instruction.len() < 960 {
                        if !self.instruction.is_empty() {
                            self.instruction.push('\n');
                        }
                        self.instruction.push_str(example);
                    }
                    self.preview = None;
                    self.note.clear();
                }
            }
        });
        ui.collapsing(tl!("More instructions"), |ui| {
            ui.label(tl!("Try one of these examples, then adjust the page numbers."));
            for sample in [
                "Move the last page to the front",
                "Swap pages 1 and 2",
                "Reverse the first three pages",
                "Insert two blank pages after this page",
                "Rotate all pages except the first clockwise",
                "Duplicate pages 1 and 2 then rotate the copies left",
                "Reorder pages 3, 1, 2",
            ] {
                if ui.small_button(sample).clicked() && self.instruction.len() < 930 {
                    if !self.instruction.is_empty() {
                        self.instruction.push('\n');
                    }
                    self.instruction.push_str(sample);
                    self.preview = None;
                    self.note.clear();
                }
            }
        });
        ui.add_space(6.);
        ui.horizontal_wrapped(|ui| {
            if widgets::pill_button(ui, tl!("Preview steps"), true).clicked() {
                self.preview = Some(plan(&self.instruction, doc.info.pages.len(), current, f64::from(page.width), f64::from(page.height)));
                self.note.clear();
            }
            if ui.button(tl!("Clear")).clicked() {
                self.instruction.clear();
                self.preview = None;
                self.note.clear();
            }
        });
        let can_undo = doc.can_undo() == Some("DreamCommand");
        let mut run = false;
        match self.preview.as_ref() {
            Some(Ok(p)) => {
                ui.separator();
                for (i, (label, _)) in p.steps.iter().enumerate() {
                    ui.label(format!("{}   {label}", i + 1));
                }
                ui.strong(format!("{} → {} {}", doc.info.pages.len(), p.pages, tl!("pages")));
                if p.order.iter().enumerate().any(|(i, v)| v != &(i + 1).to_string()) {
                    ui.small(tl!("New order by original page number · ′ marks a copy"));
                    egui::ScrollArea::vertical().id_salt("command-order").max_height(94.).show(ui, |ui| {
                        for chunk in p.order.chunks(10) {
                            ui.monospace(chunk.join("  "));
                        }
                    });
                }
                ui.small(tl!("Each step uses the page numbers after the previous step. All steps share one undo."));
                run = widgets::pill_button(ui, tl!("Run steps"), true).clicked();
            }
            Some(Err(e)) => {
                ui.label(e);
            }
            None => (),
        }
        if run && let Some(Ok(p)) = self.preview.take() {
            let edits = p.steps.into_iter().map(|(_, edit)| edit).collect();
            if app.apply_edit(Edit::Batch { label: "DreamCommand".into(), edits }) {
                self.note = tl!("Applied. Save a copy when ready.").to_owned();
            }
        } else if can_undo && ui.button(tl!("Undo command")).clicked() {
            app.undo();
            self.note.clear();
            self.preview = None;
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn calendar_and_amounts() {
        assert_eq!(shift_date("2024-02-28", 1).as_deref(), Some("2024-02-29"));
        assert_eq!(shift_date("03/01/2100", -1).as_deref(), Some("2100-02-28"));
        assert_eq!(shift_date("2023-02-29", 1), None);
        assert_eq!(cents("($1,201.30)"), Some(-120130));
        assert_eq!(cents("1,12"), None);
        assert_eq!(cents("3e9"), None);
    }
    #[test]
    fn instructions_are_bounded_and_sequential() {
        let p = plan("duplicate last page then rotate page 3 left", 2, 0, 450., 780.).unwrap();
        assert_eq!(p.pages, 3);
        assert_eq!(p.steps[1].1, Edit::RotatePages { pages: vec![2], degrees: -90 });
        assert!(plan("Rotate page 2 then delete all pages", 2, 0, 450., 780.).is_err());
        assert!(plan("Rotate all pages", 999999, 0, 450., 780.).is_err());
        assert!(plan("Rotate pages 0-5", 5, 0, 450., 780.).is_err());
    }
    #[test]
    fn command_order_and_references() {
        let run = |s| plan(s, 5, 2, 612., 792.).unwrap();
        let p = run("Could you move the last two pages to the front, then rotate them 90 degrees clockwise?");
        assert_eq!(p.order, ["4", "5", "1", "2", "3"]);
        assert_eq!(p.steps[1].1, Edit::RotatePages { pages: vec![0, 1], degrees: 90 });
        let p = run("Insert two blank pages after this page then swap pages one and seven");
        assert_eq!(p.order, ["5", "2", "3", "blank", "blank", "4", "1"]);
        let p = run("Duplicate pages 1 and 2 then rotate the copies left");
        assert_eq!(p.steps[1].1, Edit::RotatePages { pages: vec![2, 3], degrees: -90 });
        assert_eq!(run("reverse pages 2 through 4").order, ["1", "4", "3", "2", "5"]);
        assert_eq!(run("Reorder 5, 4, 1, 3, 2").order, ["5", "4", "1", "3", "2"]);
        assert_eq!(run("Move pages 2-3 after page 4").order, ["1", "4", "2", "3", "5"]);
        assert_eq!(run("rotate all except the first upside down").steps[0].1, Edit::RotatePages { pages: vec![1, 2, 3, 4], degrees: 180 });
        for invalid in [
            "swap 1 and 1",
            "move 2-4 before 3",
            "rotate 2",
            "delete page 1",
            "reorder 1,2,2,4,5",
            "rotate them left",
            "duplicate page 1 then overwrite file",
        ] {
            assert!(plan(invalid, 5, 2, 612., 792.).is_err(), "{invalid}");
        }
    }
}
impl Tools {
    fn mirror_ui(&mut self, app: &mut DreamLabPdfApp, id: DocId, ui: &mut egui::Ui) {
        let Some(doc) = app.session.get(id) else { return };
        ui.strong(format!("{}  ·  {}", tl!("From"), doc.name));
        ui.small(tl!("Review matching text fields in other open PDFs. Passwords, locked destinations and signed files are skipped."));
        if app.views.len() < 2 {
            ui.label(tl!("Open a second PDF and return to this source tab."));
        }
        if widgets::pill_button(ui, tl!("Find matches"), true).clicked() {
            self.mirror = Some(targets(app, id));
            self.note.clear();
        }
        if !self.history.is_empty() && ui.button(tl!("Undo last sync")).clicked() {
            let mut undone = 0;
            let n = self.history.len();
            for (target, version) in self.history.drain(..) {
                if app.session.get(target).is_some_and(|d| d.edit_generation() == version && d.can_undo() == Some("DreamMirror"))
                    && app.session.undo(target).is_ok()
                {
                    refresh(app, target);
                    undone += 1;
                }
            }
            self.note = format!("{undone} / {n} {}. {}", tl!("documents restored"), tl!("Changed or closed tabs were skipped."));
            self.mirror = None;
        }
        let Some(rows) = &mut self.mirror else { return };
        if rows.iter().any(|m| app.session.get(m.id).is_none_or(|d| d.edit_generation() != m.version)) {
            self.mirror = None;
            self.note = tl!("A document changed. Find matches again.").to_owned();
            return;
        }
        if rows.is_empty() {
            ui.label(tl!("No matching fields need a change."));
            return;
        }
        if rows.len() == 200 {
            ui.label(tl!("Showing the first 200 matches."));
        }
        let mut prev = None;
        for (i, row) in rows.iter_mut().enumerate() {
            if prev != Some(row.id) {
                if let Some(doc) = app.session.get(row.id) {
                    ui.separator();
                    ui.strong(&doc.name);
                }
                prev = Some(row.id);
            }
            ui.push_id(i, |ui| {
                ui.checkbox(&mut row.approved, format!("{}   ·   {} {}", row.field, tl!("Page"), row.pages));
                ui.small(format!("{}  →  {}", row.source, row.field));
                if row.old.is_empty() {
                    ui.label(&row.new);
                } else {
                    ui.label(format!("{}  →  {}", row.old, row.new));
                }
            });
        }
        let approved = rows.iter().filter(|r| r.approved).count();
        ui.separator();
        ui.small(tl!("One undo step per PDF. Save each tab separately after checking the result."));
        let mut apply = false;
        ui.horizontal_wrapped(|ui| {
            apply = ui.add_enabled(approved > 0, egui::Button::new(format!("{} ({approved})", tl!("Apply selected")))).clicked();
            if ui.button(tl!("Dismiss")).clicked() {
                self.mirror = None;
            }
        });
        if !apply {
            return;
        }
        let mut edits: BTreeMap<u64, Vec<Edit>> = BTreeMap::new();
        for row in self.mirror.take().unwrap_or_default().into_iter().filter(|m| m.approved) {
            edits.entry(row.id.0).or_default().push(Edit::SetFieldValue { name: row.field, value: FieldValue::Text(row.new) });
        }
        self.history.clear();
        let mut errors = Vec::new();
        let count = edits.len();
        for (key, edits) in edits {
            let target = DocId(key);
            match app.session.apply(target, Edit::Batch { label: "DreamMirror".into(), edits }) {
                Ok(()) => {
                    refresh(app, target);
                    if let Some(doc) = app.session.get(target) {
                        self.history.push((target, doc.edit_generation()));
                    }
                }
                Err(e) => {
                    if let Some(doc) = app.session.get(target) {
                        errors.push(format!("{} · {e}", doc.name));
                    }
                }
            }
        }
        self.note = format!("{} / {count} {}. {}", self.history.len(), tl!("documents updated"), errors.join("\n"));
    }
}
