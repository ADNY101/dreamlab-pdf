//! Spatial editing lives in document-independent world coordinates. Only
//! "Order by rows" or an explicit reorder changes the export sequence.
use super::{Arc, DocId, DreamLabPdfApp, Duration, PageRenderer, RenderRequest, Sheet, Weak, mpsc};
use crate::theme;
use egui::{Align2, Color32, Rect, Sense, Stroke, StrokeKind, Vec2, pos2, vec2};

const CARD: Vec2 = Vec2::new(166., 224.);
type Key = (DocId, usize);
struct Preview {
    key: Key,
    source: Weak<Vec<u8>>,
    image: Option<egui::ColorImage>,
}
#[derive(Default)]
pub(super) struct Board {
    #[cfg(windows)]
    library: super::layouts::Library,
    pub(super) open: bool,
    camera: Vec2,
    zoom: f32,
    active: Option<Key>,
    pending: Option<mpsc::Receiver<Preview>>,
    source: Option<DocId>,
    page: usize,
}
fn key(s: &Sheet) -> Key {
    (s.doc, s.page)
}
fn center(s: &Sheet) -> Vec2 {
    s.center.unwrap_or_default()
}
fn live(app: &DreamLabPdfApp, s: &Sheet) -> bool {
    app.session.get(s.doc).is_some_and(|d| !d.info.encrypted && d.allows_assembly() && s.source.ptr_eq(&Arc::downgrade(&d.bytes)))
}
fn tidy(sheets: &mut [Sheet]) {
    let cols = (sheets.len() as f32 * 1.6).sqrt().ceil().max(1.) as usize;
    for (i, s) in sheets.iter_mut().enumerate() {
        s.center = Some(vec2((i % cols) as f32 * 192., (i / cols) as f32 * 252.));
    }
}
fn reading_order(sheets: &mut [Sheet]) {
    sheets.sort_by(|a, b| center(a).y.total_cmp(&center(b).y));
    let mut start = 0;
    while let Some(first) = sheets.get(start) {
        let y = center(first).y;
        let group = &mut sheets[start..];
        let count = group.iter().take_while(|s| center(s).y - y < CARD.y * 0.5).count().max(1);
        group[..count].sort_by(|a, b| center(a).x.total_cmp(&center(b).x));
        start += count;
    }
}
impl Board {
    #[cfg(windows)]
    pub(super) fn saved_layouts(&mut self, ui: &mut egui::Ui, app: &mut DreamLabPdfApp, queue: &mut Vec<Sheet>) {
        if self.open {
            return;
        }
        if let Some((sheets, camera, zoom)) = self.library.panel(ui, app, queue, self.camera, self.zoom) {
            *queue = sheets;
            self.camera = camera;
            self.zoom = zoom;
            self.open = true;
            self.pending = None;
            self.active = None;
            self.source = queue.first().map(|s| s.doc);
            self.page = 1;
        }
    }
    fn fit(&mut self, sheets: &[Sheet], size: Vec2) {
        let Some(first) = sheets.first() else {
            self.camera = Vec2::ZERO;
            self.zoom = 1.;
            return;
        };
        let mut bounds = Rect::from_center_size(center(first).to_pos2(), CARD);
        for s in sheets {
            bounds = bounds.union(Rect::from_center_size(center(s).to_pos2(), CARD));
        }
        self.camera = bounds.center().to_vec2();
        self.zoom = ((size.x - 40.) / bounds.width()).min((size.y - 40.) / bounds.height()).clamp(0.02, 1.2);
    }
    fn zoom_at(&mut self, delta: Vec2, amount: f32) {
        let next = (self.zoom * amount).clamp(0.02, 5.);
        self.camera += delta * (1. / self.zoom - 1. / next);
        self.zoom = next;
    }
    fn previews(&mut self, app: &DreamLabPdfApp, ctx: &egui::Context, queue: &mut [Sheet], area: Rect) {
        if let Some(rx) = &self.pending {
            loop {
                match rx.try_recv() {
                    Ok(p) => {
                        if let Some(sheet) = queue.iter_mut().find(|s| key(s) == p.key && s.source.ptr_eq(&p.source) && live(app, s)) {
                            sheet.failed = p.image.is_none();
                            sheet.preview = p.image.map(|i| ctx.load_texture("Space page", i, egui::TextureOptions::LINEAR));
                        }
                    }
                    Err(mpsc::TryRecvError::Empty) => {
                        ctx.request_repaint_after(Duration::from_millis(80));
                        return;
                    }
                    Err(mpsc::TryRecvError::Disconnected) => break,
                }
            }
            self.pending = None;
        }
        let mut jobs = Vec::new();
        for s in queue.iter_mut() {
            if !live(app, s) {
                s.preview = None;
                continue;
            }
            if s.failed || s.preview.is_some() || !self.card(s, area).intersects(area) {
                continue;
            }
            let Some(info) = app.session.get(s.doc).and_then(|d| d.info.pages.get(s.page)) else { continue };
            let longest = info.width.max(info.height);
            if !longest.is_finite() || longest < 1. {
                s.failed = true;
                continue;
            }
            jobs.push((key(s), s.source.clone(), (224. / longest).min(4.)));
            if jobs.len() == 8 {
                break;
            }
        }
        if jobs.is_empty() {
            return;
        }
        let (tx, rx) = mpsc::channel();
        let repaint = ctx.clone();
        let work = move || {
            let mut previous = None;
            let mut renderer = None;
            for (key, source, scale) in jobs {
                let Some(bytes) = source.upgrade() else { continue };
                if previous != Some(key.0) {
                    renderer = Some(PageRenderer::new(bytes, Default::default()));
                    previous = Some(key.0);
                }
                let Some(rd) = &mut renderer else { continue };
                let pix = rd.render(RenderRequest { page: key.1, scale, ..Default::default() });
                let (w, h) = (pix.width as usize, pix.height as usize);
                let image = (pix.error.is_none() && (1..=226).contains(&w) && (1..=226).contains(&h) && pix.rgba.len() == w * h * 4)
                    .then(|| egui::ColorImage::from_rgba_premultiplied([w, h], &pix.rgba));
                if tx.send(Preview { key, source, image }).is_err() {
                    break;
                }
                repaint.request_repaint();
            }
        };
        #[cfg(not(target_arch = "wasm32"))]
        if std::thread::Builder::new().name("space-preview".into()).spawn(work).is_err() {
            for s in queue.iter_mut().filter(|s| s.preview.is_none()) {
                s.failed = true;
            }
            return;
        }
        #[cfg(target_arch = "wasm32")]
        work();
        self.pending = Some(rx);
        ctx.request_repaint_after(Duration::from_millis(80));
    }
    fn card(&self, s: &Sheet, area: Rect) -> Rect {
        Rect::from_center_size(area.center() + (center(s) - self.camera) * self.zoom, CARD * self.zoom)
    }
    fn canvas(&mut self, app: &DreamLabPdfApp, ui: &mut egui::Ui, queue: &mut [Sheet], size: Vec2) {
        let t = theme::Tokens::get(ui.ctx());
        let (area, response) = ui.allocate_exact_size(size, Sense::click_and_drag());
        let pointer = ui.input(|i| i.pointer.hover_pos());
        if response.hovered()
            && let Some(pos) = pointer
        {
            let factor = ui.input_mut(|i| {
                let wheel = i.smooth_scroll_delta.y;
                i.smooth_scroll_delta.y = 0.;
                (wheel * 0.004).exp() * i.zoom_delta()
            });
            if factor.is_finite() && factor != 1. {
                self.zoom_at(pos - area.center(), factor);
            }
        }
        let front = self.active.and_then(|k| queue.iter().position(|s| key(s) == k));
        let hit = |pos| {
            front.filter(|&i| self.card(&queue[i], area).contains(pos)).or_else(|| queue.iter().rposition(|s| self.card(s, area).contains(pos)))
        };
        let hovered = pointer.filter(|v| area.contains(*v)).and_then(&hit);
        if response.drag_started() || response.clicked() {
            self.active = ui.input(|i| i.pointer.press_origin()).or(pointer).and_then(hit).map(|i| key(&queue[i]));
        }
        if response.dragged() {
            let delta = response.drag_delta() / self.zoom;
            if let Some(s) = queue.iter_mut().find(|s| Some(key(s)) == self.active) {
                s.center = Some(center(s) + delta);
            } else {
                self.camera -= delta;
            }
            ui.ctx().set_cursor_icon(egui::CursorIcon::Grabbing);
        } else if response.hovered() {
            ui.ctx().set_cursor_icon(egui::CursorIcon::Grab);
        }
        if response.double_clicked()
            && let Some(i) = hovered
        {
            self.camera = center(&queue[i]);
            self.zoom = (area.height() / 255.).clamp(0.15, 3.);
        }
        self.previews(app, ui.ctx(), queue, area);
        let paint = ui.painter_at(area);
        paint.rect_filled(area, 6., t.pasteboard);
        let step = 32. * self.zoom * 2f32.powf((26. / (32. * self.zoom)).log2().ceil());
        let origin = area.center() - self.camera * self.zoom;
        let mut y = area.top() + (origin.y - area.top()).rem_euclid(step);
        while y < area.bottom() {
            let mut x = area.left() + (origin.x - area.left()).rem_euclid(step);
            while x < area.right() {
                paint.circle_filled(pos2(x, y), 1., t.border);
                x += step;
            }
            y += step;
        }
        if queue.is_empty() {
            paint.text(area.center(), Align2::CENTER_CENTER, tl!("Choose an open PDF above and add a page."), theme::regular(15.), t.text_muted);
        }
        let top = self.active.and_then(|k| queue.iter().position(|s| key(s) == k));
        for i in (0..queue.len()).filter(|i| Some(*i) != top).chain(top) {
            let s = &queue[i];
            let card = self.card(s, area);
            if !area.intersects(card) {
                continue;
            }
            let current = live(app, s);
            let accent = if !current {
                ui.visuals().warn_fg_color
            } else if top == Some(i) || hovered == Some(i) {
                t.accent
            } else {
                t.border
            };
            let z = self.zoom;
            paint.rect_filled(card.translate(vec2(1., 3.) * z), 5. * z, t.page_shadow);
            paint.rect_filled(card, 5. * z, t.card);
            paint.rect_stroke(card, 5. * z, Stroke::new(if top == Some(i) { 2. } else { 1. }, accent), StrokeKind::Inside);
            let frame = Rect::from_min_size(card.min + vec2(8., 8.) * z, vec2(150., 173.) * z);
            if current && let Some(tex) = &s.preview {
                let size = tex.size_vec2();
                let sheet = Rect::from_center_size(frame.center(), size * (frame.width() / size.x).min(frame.height() / size.y));
                paint.image(tex.id(), sheet, Rect::from_min_max(pos2(0., 0.), pos2(1., 1.)), Color32::WHITE);
                paint.rect_stroke(sheet, 0., Stroke::new(1., t.border), StrokeKind::Outside);
            } else if z > 0.4 {
                let text = if !current {
                    tl!("Source changed")
                } else if s.failed {
                    tl!("No preview")
                } else {
                    tl!("Loading…")
                };
                paint.text(frame.center(), Align2::CENTER_CENTER, text, theme::regular(12. * z), t.text_muted);
            }
            if z > 0.26 {
                let text = paint.with_clip_rect(card.shrink(4. * z).intersect(area));
                let font = (12. * z).clamp(7., 22.);
                text.text(
                    card.min + vec2(9., 193.) * z,
                    Align2::LEFT_CENTER,
                    format!("#{}    {} {}", i + 1, tl!("Page"), s.page + 1),
                    theme::semibold(font),
                    t.accent_text,
                );
                text.text(
                    card.min + vec2(9., 211.) * z,
                    Align2::LEFT_CENTER,
                    s.name.chars().take(48).collect::<String>(),
                    theme::regular(font),
                    t.text_muted,
                );
            }
        }
    }
    pub(super) fn show(&mut self, app: &DreamLabPdfApp, ctx: &egui::Context, queue: &mut Vec<Sheet>) -> bool {
        if !self.open {
            return false;
        }
        let size = ctx.content_rect().size();
        let extent = vec2((size.x - 84.).max(280.), (size.y - 282.).max(130.));
        if self.zoom == 0. || queue.iter().all(|s| s.center.is_none()) {
            tidy(queue);
            self.fit(queue, extent);
        } else if queue.iter().any(|s| s.center.is_none()) {
            let mut x = queue.iter().filter_map(|s| s.center.map(|p| p.x)).fold(0., f32::max) + 192.;
            for s in queue.iter_mut().filter(|s| s.center.is_none()) {
                s.center = Some(vec2(x, self.camera.y));
                x += 192.;
            }
            self.fit(queue, extent);
        }
        let mut create = false;
        let modal = egui::Modal::new(egui::Id::new("dreamspace-world")).show(ctx, |ui| {
            ui.set_width(extent.x);
            ui.horizontal_wrapped(|ui| {
                ui.heading("DreamSpace");
                if ui.button("−").clicked() {
                    self.zoom_at(Vec2::ZERO, 0.8);
                }
                ui.monospace(format!("{:.0}%", self.zoom * 100.));
                if ui.button("+").clicked() {
                    self.zoom_at(Vec2::ZERO, 1.25);
                }
                if ui.button(tl!("Fit all")).clicked() {
                    self.fit(queue, extent);
                }
                if ui.button(tl!("Tidy grid")).clicked() {
                    tidy(queue);
                    self.fit(queue, extent);
                }
                if ui.button(tl!("Order by rows")).on_hover_text(tl!("Set PDF order from left to right, then top to bottom")).clicked() {
                    reading_order(queue);
                }
                if ui.button(tl!("Close canvas")).clicked() {
                    self.open = false;
                }
            });
            if self.source.is_none_or(|id| app.session.get(id).is_none()) {
                self.source = app.active_ids().map(|(_, id)| id);
                self.page = 1;
            }
            ui.horizontal_wrapped(|ui| {
                let label = self
                    .source
                    .and_then(|id| app.session.get(id))
                    .map_or_else(|| tl!("Open document").to_owned(), |d| d.name.chars().take(34).collect());
                egui::ComboBox::from_id_salt("board-source").selected_text(label).show_ui(ui, |ui| {
                    for view in &app.views {
                        if let Some(d) = app.session.get(view.id)
                            && ui.selectable_value(&mut self.source, Some(view.id), &d.name).clicked()
                        {
                            self.page = view.current + 1;
                        }
                    }
                });
                if let Some(id) = self.source
                    && let Some(doc) = app.session.get(id)
                {
                    let count = doc.info.pages.len();
                    self.page = self.page.clamp(1, count.max(1));
                    ui.add(egui::DragValue::new(&mut self.page).range(1..=count.max(1)));
                    ui.label(format!("/ {count}"));
                    let page = self.page.saturating_sub(1);
                    let allowed = !doc.info.encrypted
                        && doc.allows_assembly()
                        && page < count
                        && queue.len() < 250
                        && !queue.iter().any(|s| key(s) == (id, page));
                    if ui.add_enabled(allowed, egui::Button::new(tl!("Place page"))).clicked() {
                        self.active = Some((id, page));
                        let mut p = self.camera;
                        for _ in 0..=queue.len() * 2 {
                            if !queue.iter().any(|s| (center(s) - p).length() < 170.) {
                                break;
                            }
                            p.x += 190.;
                        }
                        queue.push(Sheet {
                            doc: id,
                            name: doc.name.clone(),
                            page,
                            source: Arc::downgrade(&doc.bytes),
                            center: Some(p),
                            preview: None,
                            failed: false,
                        });
                        self.camera = p;
                        self.page = (self.page + 1).min(count);
                    }
                }
                if let Some(i) = queue.iter().position(|s| Some(key(s)) == self.active) {
                    ui.label(format!("#{}", i + 1));
                    if ui.button(tl!("Remove from canvas")).clicked() {
                        queue.remove(i);
                        self.active = None;
                    }
                }
            });
            self.canvas(app, ui, queue, extent);
            #[cfg(windows)]
            self.library.save_controls(ui, app, queue, self.camera, self.zoom);
            ui.horizontal_wrapped(|ui| {
                let ready = !queue.is_empty() && queue.iter().all(|s| live(app, s));
                create = ui.add_enabled(ready, egui::Button::new(tl!("Assemble numbered pages"))).clicked();
                ui.label(format!("{} / 250", queue.len()));
                ui.small(tl!("Drag a page to move it or drag blank space to pan. Scroll to zoom. Double-click to focus."));
            });
            ui.small(tl!("Numbers show PDF order. Moving a page changes only its position until you choose Order by rows."));
        });
        if modal.should_close() || create {
            self.open = false;
        }
        create
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn order_world_and_zoom() {
        let page = |index, x, y| Sheet {
            doc: DocId(1),
            name: String::new(),
            page: index,
            source: Weak::new(),
            center: Some(vec2(x, y)),
            preview: None,
            failed: false,
        };
        let mut sheets = vec![page(0, 30., 200.), page(1, -70., -1.), page(2, 300., -20.), page(3, -300., 240.)];
        reading_order(&mut sheets);
        assert_eq!(sheets.iter().map(|s| s.page).collect::<Vec<_>>(), [1, 2, 3, 0]);
        let mut board = Board::default();
        let area = Rect::from_min_size(pos2(0., 0.), vec2(1000., 710.));
        board.fit(&sheets, area.size());
        assert!(sheets.iter().all(|s| area.contains_rect(board.card(s, area))));
        let pointer = vec2(180., -100.);
        let anchor = board.camera + pointer / board.zoom;
        board.zoom_at(pointer, 1.3);
        assert!((board.camera + pointer / board.zoom - anchor).length() < 0.001);
    }
}
