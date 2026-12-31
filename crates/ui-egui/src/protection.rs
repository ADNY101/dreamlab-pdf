//! Offline inspection, encrypted local checkpoints and non-destructive page cleanup.
use crate::DreamLabPdfApp;
use dreamlab_pdf_engine::{DocId, Edit, FieldValue, FormFieldKind, Hidden, ImageResolution, Session, field_flags};
use dreamlab_pdf_render::{PageRenderer, RenderRequest};
use std::sync::{
    Arc,
    mpsc::{Receiver, TryRecvError, channel},
};
type Pdf = Arc<Vec<u8>>;
type Res<T> = Result<T, String>;
type Report = Vec<(Hidden, usize)>;
#[cfg(windows)]
#[path = "history.rs"]
mod history;
const MAX_HISTORY: usize = 2 << 30;
const MAX_PDF: usize = 256 << 20;
const MAX_VERSIONS: usize = 256;
struct Snapshot {
    id: Option<DocId>,
    file: Option<std::path::PathBuf>,
    meta: Meta,
    bytes: Option<Pdf>,
    size: usize,
}
#[derive(serde::Serialize, serde::Deserialize, PartialEq)]
struct Meta {
    source: String,
    path: Option<String>,
    when: u64,
    #[serde(default)]
    nanos: u32,
    name: String,
    pages: usize,
}
impl Snapshot {
    fn read(&self) -> Res<Pdf> {
        if let Some(bytes) = &self.bytes {
            return Ok(bytes.clone());
        }
        #[cfg(windows)]
        if let Some(file) = &self.file {
            return history::restore(file, self);
        }
        Err("This checkpoint is unavailable.".into())
    }
    fn found(&self, query: &str) -> bool {
        query.is_empty()
            || self.meta.source.to_lowercase().contains(query)
            || self.meta.name.to_lowercase().contains(query)
            || timestamp(self.meta.when).contains(query)
    }
    fn matches(&self, doc: &dreamlab_pdf_engine::Document) -> bool {
        self.id == Some(doc.id) || self.meta.path.is_some() && self.meta.path == doc.path
    }
}
fn timestamp(seconds: u64) -> String {
    let mut days = (seconds / 86400).min(2932896);
    let leap = |y: u64| y % 4 == 0 && (y % 100 != 0 || y % 400 == 0);
    let mut year = 1970;
    loop {
        let n = if leap(year) { 366 } else { 365 };
        if days < n {
            break;
        }
        days -= n;
        year += 1;
    }
    let mut month = 1;
    for n in [31, if leap(year) { 29 } else { 28 }, 31, 30, 31, 30, 31, 31, 30, 31, 30, 31] {
        if days < n {
            break;
        }
        days -= n;
        month += 1;
    }
    format!("{year:04}-{month:02}-{:02} {:02}:{:02}:{:02} UTC", days + 1, seconds / 3600 % 24, seconds / 60 % 60, seconds % 60)
}
struct Shot {
    w: usize,
    h: usize,
    scale: f32,
    rgba: Vec<u8>,
}
enum Work {
    Inspect(Report, Option<Pdf>),
    Pair(Shot, Shot, Option<Pdf>, String),
}
#[derive(Default)]
pub(crate) struct Tools {
    snapshots: Vec<Snapshot>,
    loaded: bool,
    temporary: bool,
    automatic: Vec<DocId>,
    confirmation: Option<usize>,
    notice: String,
    title: String,
    search: String,
    oldest: bool,
    serial: usize,
    selected: usize,
    context: Option<(DocId, u64, usize, usize)>,
    rx: Option<Receiver<Res<Work>>>,
    report: Report,
    output: Option<Pdf>,
    pair: Option<[egui::TextureHandle; 2]>,
    note: String,
    strength: Option<u8>,
    angle: f32,
    monochrome: bool,
    changes: Vec<(String, String, String)>,
}
fn open(bytes: Pdf) -> Res<(Session, DocId)> {
    let mut s = Session::new();
    let id = s.open("Preview.pdf", None, bytes, None).map_err(|e| e.to_string())?;
    Ok((s, id))
}
fn guard(bytes: Pdf, clean: bool) -> Res<Work> {
    let (mut s, id) = open(bytes)?;
    let inspect = |s: &Session, id| {
        let report = s.get(id).ok_or("Document unavailable.")?.hidden_info();
        if report.is_empty() { Err("Inspection unavailable for this file.".to_string()) } else { Ok(report) }
    };
    if !clean {
        return Ok(Work::Inspect(inspect(&s, id)?, None));
    }
    s.apply(id, Edit::Sanitize).map_err(|e| e.to_string())?;
    let out = s.save_full_bytes(id).map_err(|e| e.to_string())?;
    let (check, other) = open(out.clone())?;
    if check.get(other).map(|d| d.info.pages.len()) != s.get(id).map(|d| d.info.pages.len()) {
        return Err("Page count changed during cleanup.".into());
    }
    Ok(Work::Inspect(inspect(&check, other)?, Some(out)))
}
fn render(bytes: Pdf, page: usize, max: f32) -> Res<Shot> {
    let info = dreamlab_pdf_render::inspect(bytes.clone(), None).map_err(|e| e.to_string())?;
    let p = info.pages.get(page).ok_or("This page is missing from the selected version.")?;
    if ![p.width, p.height].iter().all(|n| (1.0..=14000.).contains(n)) {
        return Err("Invalid page size.".into());
    }
    let scale = (max / p.width.max(p.height)).min(3.);
    let mut renderer = PageRenderer::new(bytes, Default::default());
    let shot = renderer.render(RenderRequest { page, scale, ..Default::default() });
    if let Some(err) = shot.error {
        return Err(err);
    }
    let (w, h) = (shot.width as usize, shot.height as usize);
    if !shot.warnings.is_empty() || !(1..=2600).contains(&w) || !(1..=2600).contains(&h) || shot.rgba.len() != 4 * w * h {
        return Err("Page preview was incomplete. No copy made.".into());
    }
    Ok(Shot { w, h, scale, rgba: shot.rgba.to_vec() })
}
impl Shot {
    fn thumbnail(&self, ctx: &egui::Context) -> egui::TextureHandle {
        let stride = self.w.max(self.h).div_ceil(640);
        let mut rgba = Vec::new();
        for row in self.rgba.chunks_exact(4 * self.w).step_by(stride) {
            for p in row.chunks_exact(4).step_by(stride) {
                rgba.extend_from_slice(p);
            }
        }
        let size = [self.w.div_ceil(stride), self.h.div_ceil(stride)];
        ctx.load_texture("Document review", egui::ColorImage::from_rgba_premultiplied(size, &rgba), egui::TextureOptions::LINEAR)
    }
    fn pdf(&self) -> Res<Pdf> {
        let mut raw = Vec::new();
        let mut enc = png::Encoder::new(&mut raw, self.w as u32, self.h as u32);
        enc.set_color(png::ColorType::Rgba);
        enc.set_depth(png::BitDepth::Eight);
        let mut writer = enc.write_header().map_err(|e| e.to_string())?;
        writer.write_image_data(&self.rgba).map_err(|e| e.to_string())?;
        writer.finish().map_err(|e| e.to_string())?;
        Session::new()
            .create_from_images_with_resolution(&[("Page.png".into(), raw)], ImageResolution::Dpi(72. * f64::from(self.scale)))
            .map_err(|e| e.to_string())
    }
}
fn compare(old: Pdf, new: Pdf, page: usize) -> Res<Work> {
    let a = render(old, page, 850.)?;
    let b = render(new, page, 850.)?;
    let note = if (a.w, a.h) != (b.w, b.h) {
        "Page proportions changed.".to_owned()
    } else {
        let changed = a.rgba.chunks_exact(4).zip(b.rgba.chunks_exact(4)).filter(|(p, q)| p.iter().zip(*q).any(|(x, y)| x.abs_diff(*y) > 12)).count();
        format!("{changed} changed preview pixels on page {}", page + 1)
    };
    Ok(Work::Pair(a, b, None, note))
}
fn erase(bytes: Pdf, page: usize, strength: u8, angle: f32, mono: bool) -> Res<Work> {
    let a = render(bytes, page, 2400.)?;
    let (w, h) = (a.w, a.h);
    // Local paper white from tile luminance percentiles, bilinearly interpolated.
    let tile = (w.min(h) / 14).max(20);
    let (cols, rows) = (w.div_ceil(tile), h.div_ceil(tile));
    let mut hist = vec![[0u32; 64]; cols * rows];
    let lum = |p: &[u8]| (f32::from(p[0]) * 0.299 + f32::from(p[1]) * 0.587 + f32::from(p[2]) * 0.114).min(255.);
    for (i, p) in a.rgba.chunks_exact(4).enumerate() {
        hist[(i / w / tile) * cols + (i % w) / tile][lum(p) as usize / 4] += 1;
    }
    let paper: Vec<_> = hist
        .iter()
        .map(|bins| {
            let cutoff = bins.iter().sum::<u32>() / 10;
            let mut n = 0;
            for (k, val) in bins.iter().enumerate().rev() {
                n += val;
                if n > cutoff {
                    return (k as f32 * 4. + 3.).max(148.);
                }
            }
            255.
        })
        .collect();
    let mut b = Shot { w, h, scale: a.scale, rgba: vec![255; a.rgba.len()] };
    let (s, c) = angle.to_radians().sin_cos();
    let (cx, cy) = ((w - 1) as f32 * 0.5, (h - 1) as f32 * 0.5);
    // Fit the rotated page inside the original canvas so edge marks survive.
    let fit = c.abs() + s.abs() * w.max(h) as f32 / w.min(h) as f32;
    let mix = |x: f32, y: f32, t: f32| x + (y - x) * t;
    for (i, out) in b.rgba.chunks_exact_mut(4).enumerate() {
        let (u, v) = ((i % w) as f32 - cx, (i / w) as f32 - cy);
        let (x, y) = (cx + fit * (c * u + s * v), cy + fit * (c * v - s * u));
        if x < 0. || y < 0. || x > w as f32 - 1. || y > h as f32 - 1. {
            continue;
        }
        let (tx, ty) = ((x / tile as f32 - 0.5).max(0.), (y / tile as f32 - 0.5).max(0.));
        let row = |j: usize| {
            let base = j.min(rows - 1) * cols;
            mix(paper[base + (tx as usize).min(cols - 1)], paper[base + (tx as usize + 1).min(cols - 1)], tx.fract())
        };
        let white = mix(row(ty as usize), row(ty as usize + 1), ty.fract());
        let gain = mix(1., 260. / white, f32::from(strength) / 100.);
        for (k, ch) in out.iter_mut().take(3).enumerate() {
            let sample = |i: usize, j: usize| f32::from(a.rgba[4 * (j.min(h - 1) * w + i.min(w - 1)) + k]);
            let line = |j| mix(sample(x as usize, j), sample(x as usize + 1, j), x.fract());
            *ch = (gain * mix(line(y as usize), line(y as usize + 1), y.fract())).round() as u8;
        }
        if mono {
            let value = lum(out).round() as u8;
            out[..3].fill(value);
        }
    }
    let pdf = b.pdf()?;
    Ok(Work::Pair(a, b, Some(pdf), format!("Page {} · {w} × {h} pixels", page + 1)))
}
impl Tools {
    fn load_versions(&mut self) {
        if self.loaded {
            return;
        }
        self.loaded = true;
        #[cfg(windows)]
        match history::load() {
            Ok((versions, skipped)) => {
                self.snapshots = versions;
                self.serial = self.snapshots.len();
                if skipped {
                    self.notice = "Some versions were unreadable or over the limit. Their files were left untouched.".into();
                }
            }
            Err(e) => self.notice = e,
        }
    }
    fn capture(&mut self, doc: &dreamlab_pdf_engine::Document, auto: bool) {
        let bytes = doc.bytes.clone();
        if bytes.len() > MAX_PDF {
            self.notice = "This PDF exceeds the 256 MiB per-version limit.".into();
            return;
        }
        if self.snapshots.len() >= MAX_VERSIONS || self.snapshots.iter().map(|s| s.size).sum::<usize>().saturating_add(bytes.len()) > MAX_HISTORY {
            self.notice = "History is full. Discard a checkpoint to make space.".into();
            return;
        }
        self.serial += 1;
        let name = if auto {
            format!("Saved version {}", self.serial)
        } else if self.title.trim().is_empty() {
            format!("Checkpoint {}", self.serial)
        } else {
            self.title.trim().chars().take(60).collect()
        };
        let elapsed = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default();
        let meta = Meta {
            name,
            when: elapsed.as_secs(),
            nanos: elapsed.subsec_nanos(),
            source: doc.name.clone(),
            path: doc.path.clone(),
            pages: doc.info.pages.len(),
        };
        let mut snapshot = Snapshot { id: Some(doc.id), file: None, meta, size: bytes.len(), bytes: Some(bytes) };
        self.notice = "Checkpoint kept in memory only.".into();
        #[cfg(windows)]
        if auto || !self.temporary {
            match history::save(&snapshot) {
                Ok(file) => {
                    snapshot.file = Some(file);
                    snapshot.bytes = None;
                    self.notice = "Encrypted checkpoint saved on this PC.".into();
                }
                Err(e) => self.notice = format!("{e} This version is in memory only."),
            }
        }
        if snapshot.file.is_none()
            && self.snapshots.iter().filter(|s| s.bytes.is_some()).map(|s| s.size).sum::<usize>().saturating_add(snapshot.size) > MAX_PDF
        {
            self.notice = "Checkpoint not saved. In-memory history reached 256 MiB.".into();
            return;
        }
        if !auto {
            self.title.clear();
        }
        self.search.clear();
        self.selected = self.snapshots.len();
        self.snapshots.push(snapshot);
        self.confirmation = None;
    }
    /// Called only after the normal Save or Save As has succeeded.
    pub(crate) fn on_save(&mut self, doc: &dreamlab_pdf_engine::Document) {
        if self.automatic.contains(&doc.id) && !doc.info.encrypted && doc.allows_modification() && doc.path.is_some() {
            self.capture(doc, true);
        }
    }
    fn discard(&mut self, i: usize) {
        self.confirmation = None;
        #[cfg(windows)]
        if let Some(file) = self.snapshots[i].file.as_ref()
            && let Err(e) = std::fs::remove_file(file)
            && e.kind() != std::io::ErrorKind::NotFound
        {
            self.notice = "Could not discard this version. Check local storage.".into();
            return;
        }
        self.snapshots.remove(i);
        self.selected = usize::MAX;
        self.reset();
        self.notice = "Checkpoint discarded.".into();
    }
    fn ask_discard(&mut self, ui: &mut egui::Ui, i: usize) -> bool {
        if self.confirmation == Some(i) {
            ui.label(tl!("Permanently discard this checkpoint?"));
            if ui.button(tl!("Confirm discard")).clicked() {
                self.discard(i);
                return true;
            }
            if ui.button(tl!("Keep version")).clicked() {
                self.confirmation = None;
            }
        } else if ui.small_button(tl!("Discard checkpoint")).clicked() {
            self.confirmation = Some(i);
        }
        false
    }
    fn library(&mut self, app: &mut DreamLabPdfApp, ui: &mut egui::Ui, current: Option<DocId>) {
        let mut index = None;
        let mut remove = None;
        let query = self.search.trim().to_lowercase();
        for j in 0..self.snapshots.len() {
            let i = if self.oldest { j } else { self.snapshots.len() - 1 - j };
            let s = &self.snapshots[i];
            if !s.found(&query) {
                continue;
            }
            if current.and_then(|id| app.session.get(id)).is_some_and(|doc| s.matches(doc)) {
                continue;
            }
            ui.push_id(("history", i), |ui| {
                ui.strong(&s.meta.source);
                ui.label(format!("{} · {} pages", s.meta.name, s.meta.pages));
                ui.small(format!("{} · {:.2} MiB", timestamp(s.meta.when), s.size as f64 / 1048576.));
                if ui.button(tl!("Open saved copy")).clicked() {
                    index = Some(i);
                }
                if ui.small_button(tl!("Discard version")).clicked() {
                    self.confirmation = Some(i);
                }
                if self.confirmation == Some(i) {
                    if ui.button(tl!("Confirm discard")).clicked() {
                        remove = Some(i);
                    }
                    if ui.button(tl!("Keep version")).clicked() {
                        self.confirmation = None;
                    }
                }
            });
        }
        if let Some(i) = remove {
            self.discard(i);
        } else if let Some(i) = index {
            match self.snapshots[i].read() {
                Ok(bytes) => app.open_created("Checkpoint.pdf", bytes, "Opened a separate copy. Save it to keep it."),
                Err(e) => self.notice = e,
            }
        }
    }
    fn reset(&mut self) {
        self.rx = None;
        self.output = None;
        self.note.clear();
        self.pair = None;
        self.report.clear();
        self.changes.clear();
    }
    fn start(&mut self, job: impl FnOnce() -> Res<Work> + Send + 'static) {
        self.output = None;
        self.note.clear();
        self.pair = None;
        let (tx, rx) = channel();
        self.rx = Some(rx);
        let run = move || {
            let _ = tx.send(job());
        };
        #[cfg(not(target_arch = "wasm32"))]
        if let Err(e) = std::thread::Builder::new().name("DreamLab review".into()).spawn(run) {
            self.rx = None;
            self.note = e.to_string();
        }
        #[cfg(target_arch = "wasm32")]
        run();
    }
    fn poll(&mut self, ui: &mut egui::Ui) {
        if let Some(rx) = &self.rx {
            match rx.try_recv() {
                Ok(Ok(Work::Inspect(r, out))) => {
                    self.report = r;
                    self.output = out;
                }
                Ok(Ok(Work::Pair(a, b, out, note))) => {
                    self.pair = Some([a.thumbnail(ui.ctx()), b.thumbnail(ui.ctx())]);
                    self.output = out;
                    self.note = note;
                }
                Ok(Err(e)) => self.note = e,
                Err(TryRecvError::Disconnected) => self.note = "Review interrupted. Your source was preserved.".into(),
                Err(TryRecvError::Empty) => {
                    ui.spinner();
                    ui.ctx().request_repaint_after(std::time::Duration::from_millis(80));
                    return;
                }
            }
            self.rx = None;
        }
    }
    pub fn show(&mut self, app: &mut DreamLabPdfApp, ui: &mut egui::Ui, tool: usize) {
        if tool == 1 {
            self.load_versions();
            self.automatic.retain(|&id| app.session.get(id).is_some());
            ui.small(format!(
                "{} / {MAX_VERSIONS} {} · {:.1} / 2048 MiB",
                self.snapshots.len(),
                tl!("versions"),
                self.snapshots.iter().map(|s| s.size).sum::<usize>() as f64 / 1048576.
            ));
            if !self.snapshots.is_empty() {
                let changed =
                    ui.add(egui::TextEdit::singleline(&mut self.search).hint_text(tl!("Name or date · YYYY-MM-DD")).char_limit(120)).changed();
                ui.horizontal(|ui| {
                    ui.checkbox(&mut self.oldest, tl!("Oldest first"));
                    if !self.search.is_empty() && ui.small_button(tl!("Clear search")).clicked() {
                        self.search.clear();
                    }
                });
                if changed {
                    self.confirmation = None;
                }
                let query = self.search.trim().to_lowercase();
                if !query.is_empty() && !self.snapshots.iter().any(|s| s.found(&query)) {
                    ui.label(tl!("No matching versions."));
                }
            }
            if !self.notice.is_empty() {
                ui.label(&self.notice);
            }
        }
        let Some((index, id)) = app.active_ids() else {
            self.reset();
            if tool == 1 && !self.snapshots.is_empty() {
                self.library(app, ui, None);
                return;
            }
            ui.label(tl!("Open a PDF first."));
            return;
        };
        let Some(doc) = app.session.get(id) else { return };
        let page = app.views[index].current;
        let key = (id, doc.edit_generation(), page, tool);
        if self.context != Some(key) {
            if self.context.is_none_or(|c| c.0 != id) {
                self.title.clear();
            }
            self.confirmation = None;
            self.context = Some(key);
            self.reset();
        }
        if doc.info.encrypted || !doc.allows_modification() {
            ui.label(tl!("Open an unprotected editable PDF to use these tools."));
            return;
        }
        if tool != 1 && (doc.is_signed() || doc.redaction_marks() > 0) {
            ui.label(tl!("Use an unsigned copy and apply any pending redactions first."));
            return;
        }
        self.poll(ui);
        if self.rx.is_some() {
            ui.label(tl!("Processing locally…"));
            return;
        }
        let bytes = doc.bytes.clone();
        let mut output = None;
        let mut restore = None;
        match tool {
            0 => {
                ui.label(tl!("Check nine categories of hidden information before sharing."));
                if ui.button(tl!("Inspect document")).clicked() {
                    self.reset();
                    self.start(move || guard(bytes, false));
                    return;
                }
                if !self.report.is_empty() {
                    ui.strong(if self.output.is_some() { tl!("Rechecked copy · remaining items") } else { tl!("Current document") });
                    for &(h, n) in &self.report {
                        ui.horizontal(|ui| {
                            ui.monospace(format!("{n:>3}"));
                            ui.label(tl!(h.label()));
                        });
                    }
                    ui.small(tl!("A sharing copy strips these categories and flattens fields. Visible answers, page images and unrecognized private data can remain. Review before sharing."));
                    if bytes.starts_with(b"%PDF-1.7\n%DreamLabFlow") {
                        ui.label(tl!("This file carries an editable layout. Export a flattened copy before sharing."));
                    } else if let Some(out) = &self.output {
                        if self.report.iter().any(|(_, n)| *n > 0) {
                            ui.strong(tl!("Items remain. Review the counts above."));
                        }
                        if ui.button(tl!("Open reviewed copy")).clicked() {
                            output = Some(("Review.pdf", out.clone()));
                        }
                    } else if ui.button(tl!("Create sharing copy")).clicked() {
                        self.start(move || guard(bytes, true));
                    }
                }
            }
            1 => {
                ui.label(tl!("Restore a checkpoint as a copy or compare changed fields."));
                #[cfg(windows)]
                {
                    ui.small(tl!(
                        "Checkpoints include all PDF contents. Saved versions are encrypted for your Windows account and survive closing the app."
                    ));
                    ui.checkbox(&mut self.temporary, tl!("Keep manual snapshots in memory only"));
                    let mut auto = self.automatic.contains(&id);
                    if ui.checkbox(&mut auto, tl!("Keep a version on each save in this tab")).changed() {
                        self.automatic.retain(|&d| d != id);
                        if auto {
                            self.automatic.push(id);
                        }
                    }
                }
                #[cfg(not(windows))]
                ui.small(tl!("Checkpoints stay in memory for this session."));
                ui.add(egui::TextEdit::singleline(&mut self.title).char_limit(60).hint_text(tl!("Checkpoint name")));
                if ui.button(tl!("Capture snapshot")).clicked() {
                    self.reset();
                    self.capture(doc, false);
                }
                let old = self.selected;
                let query = self.search.trim().to_lowercase();
                let matches = |s: &Snapshot| s.matches(doc) && s.found(&query);
                if !self.snapshots.get(old).is_some_and(matches) {
                    self.selected = self.snapshots.iter().rposition(matches).unwrap_or(usize::MAX);
                }
                egui::ScrollArea::vertical().id_salt("checkpoint-list").max_height(186.).auto_shrink([false, true]).show(ui, |ui| {
                    for j in 0..self.snapshots.len() {
                        let i = if self.oldest { j } else { self.snapshots.len() - 1 - j };
                        let s = &self.snapshots[i];
                        if !matches(s) {
                            continue;
                        }
                        ui.push_id(i, |ui| {
                            ui.selectable_value(
                                &mut self.selected,
                                i,
                                format!(
                                    "{} · {} pages · {:.2} MiB\n{} · {}",
                                    s.meta.name,
                                    s.meta.pages,
                                    s.size as f64 / 1048576.,
                                    timestamp(s.meta.when),
                                    if s.file.is_some() { tl!("Encrypted") } else { tl!("Memory") }
                                ),
                            );
                        });
                    }
                });
                if old != self.selected {
                    self.confirmation = None;
                    self.reset();
                }
                if let Some(s) = self.snapshots.get(self.selected).filter(|s| s.matches(doc)) {
                    if ui.button(tl!("Compare page")).clicked() {
                        let saved = match s.read() {
                            Ok(v) => v,
                            Err(e) => {
                                self.notice = e;
                                return;
                            }
                        };
                        self.changes.clear();
                        if let Ok((prior, key)) = open(saved.clone())
                            && let Some(before) = prior.get(key)
                        {
                            for f in before.form.iter().take(1000).filter(|f| f.kind == FormFieldKind::Text && !f.has(field_flags::PASSWORD)) {
                                if let Some(now) = doc.form.iter().take(1000).find(|x| {
                                    x.name == f.name
                                        && x.kind == f.kind
                                        && !x.has(field_flags::PASSWORD)
                                        && !x.read_only()
                                        && x.widgets.iter().any(|w| w.page == Some(page) && !w.hidden)
                                }) && f.value != now.value
                                {
                                    self.changes.push((f.name.clone(), f.value.first().cloned().unwrap_or_default(), now.display_value()));
                                }
                            }
                        }
                        self.start(move || compare(saved, bytes, page));
                        return;
                    }
                    if ui.button(tl!("Open snapshot copy")).clicked() {
                        match s.read() {
                            Ok(saved) => output = Some(("Checkpoint.pdf", saved)),
                            Err(e) => self.notice = e,
                        }
                    }
                    if self.ask_discard(ui, self.selected) {
                        return;
                    }
                    for (i, (name, was, now)) in self.changes.iter().enumerate() {
                        ui.push_id(i, |ui| {
                            ui.strong(name);
                            ui.label(format!("{} → {}", was.chars().take(100).collect::<String>(), now.chars().take(100).collect::<String>()));
                            if ui.button(tl!("Restore earlier value")).clicked() {
                                restore = Some(Edit::SetFieldValue { name: name.clone(), value: FieldValue::Text(was.clone()) });
                            }
                        });
                    }
                }
                if self.snapshots.iter().any(|s| !s.matches(doc)) {
                    ui.collapsing(tl!("Other documents and unsaved copies"), |ui| self.library(app, ui, Some(id)));
                }
            }
            _ => {
                ui.label(tl!("Lift paper shadows and straighten the current page."));
                let strength = self.strength.get_or_insert(75);
                let changed = ui.add(egui::Slider::new(strength, 0..=100).text(tl!("Lighten"))).changed();
                let angle = ui.add(egui::Slider::new(&mut self.angle, -7.0..=7.0).step_by(0.1).suffix("°").text(tl!("Deskew"))).changed();
                let mono = ui.checkbox(&mut self.monochrome, tl!("Grayscale")).changed();
                if changed || angle || mono {
                    self.reset();
                }
                ui.small(tl!(
                    "Creates a separate image-only page. Text, links and form controls lose interactivity. Check faint marks and page edges."
                ));
                if ui.button(tl!("Preview cleanup")).clicked() {
                    let args = (self.strength.unwrap_or(75), self.angle, self.monochrome);
                    self.start(move || erase(bytes, page, args.0, args.1, args.2));
                    return;
                }
                if let Some(out) = &self.output
                    && ui.button(tl!("Open cleaned page")).clicked()
                {
                    output = Some(("Cleaned page.pdf", out.clone()));
                }
            }
        }
        if !self.note.is_empty() {
            ui.label(&self.note);
        }
        if let Some(pair) = &self.pair {
            let w = ((ui.available_width() - 12.) * 0.5).clamp(45., 320.);
            ui.horizontal_top(|ui| {
                for (i, img) in pair.iter().enumerate() {
                    ui.vertical(|ui| {
                        ui.set_width(w);
                        ui.small(match (tool, i) {
                            (1, 0) => tl!("Snapshot"),
                            (1, _) => tl!("Current"),
                            (_, 0) => tl!("Original"),
                            _ => tl!("Cleaned"),
                        });
                        let size = img.size_vec2();
                        ui.image((img.id(), size * (w / size.x).min(330. / size.y)));
                    });
                }
            });
        }
        if let Some(edit) = restore {
            app.apply_edit(edit);
        }
        if let Some((name, data)) = output {
            app.open_created(name, data, "Opened a separate copy. Save it to keep it.");
        }
    }
}
