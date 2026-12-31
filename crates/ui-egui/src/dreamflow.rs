//! Offline scan editor with image replacement and optional interactive fields.
use crate::{DreamLabPdfApp, Mode, QuickTool, canvas::PageXform, theme, widgets};
use dreamlab_pdf_engine::{BorderStyle, FieldFont, FieldLook, FieldProps};
use dreamlab_pdf_engine::{Edit, FieldValue, NewField, ocr};
use dreamlab_pdf_fonts::{helvetica_width, wrap_with};
use dreamlab_pdf_render::PageInfo;
use dreamlab_pdf_render::{DocInfo, RenderedPage};
use egui::{Color32, Stroke};
use std::sync::mpsc::{Receiver, TryRecvError, channel};

#[derive(Clone, Copy, PartialEq)]
enum Kind {
    Text,
    Cell,
    Check(bool),
}
#[derive(Clone)]
struct Region {
    bounds: [f32; 4],
    kind: Kind,
    text: String,
}
#[path = "dreamflow_book.rs"]
mod book;
#[path = "dreamflow_fonts.rs"]
mod local;
struct ResultPage {
    runs: Vec<(Bounds, dreamlab_pdf_engine::TextLine)>,
    pixels: Vec<u8>,
    native: Vec<dreamlab_pdf_engine::TextLine>,
    regions: Vec<Region>,
    ocr_failed: bool,
    samples: Vec<ScanWord>,
    // Compact horizontal ink runs also protect drawings that OCR doesn't read.
    ink: Vec<Vec<u64>>,
    width: usize,
}

pub(crate) struct Flow {
    scan: bool,
    fields: bool,
    caret: Option<egui::Pos2>,
    commit: bool,
    original: Option<std::sync::Weak<Vec<u8>>>,
    studio: Option<book::Studio>,
    pub page: usize,
    rx: Option<Receiver<ResultPage>>,
    result: Option<ResultPage>,
    selected: Option<usize>,
    draft: String,
    focus: bool,
    toggle: bool,
    failed: bool,
    drawing: bool,
    corner: Option<(f32, f32)>,
    layout: Layout,
}

fn hit([l, t, r, b]: [f32; 4], x: f32, y: f32) -> bool {
    x >= l && x <= r && y >= t && y <= b
}

// Pair parallel rules sharing the same endpoints. Require a continuous vertical
// boundary between them at each column edge, so text baselines are not rows.
fn cells(data: &[u8], w: usize, h: usize, scale: f32) -> Vec<Region> {
    let dark = |x: usize, y: usize| data[(y * w + x) * 4 + 1] < 165;
    let mut rows: Vec<(usize, usize, usize)> = Vec::new();
    let min = (scale * 50.0).max(32.0) as usize;
    for y in 0..h {
        let mut x = 0;
        while x < w {
            if !dark(x, y) {
                x += 1;
                continue;
            }
            let l = x;
            while x < w && dark(x, y) {
                x += 1;
            }
            if x - l >= min && rows.len() < 1024 {
                if let Some(last) = rows.last_mut()
                    && y - last.0 <= 3
                    && last.1.abs_diff(l) <= 3
                    && last.2.abs_diff(x) <= 3
                {
                    last.0 = y;
                } else {
                    rows.push((y, l, x));
                }
            }
        }
    }
    let mut out = Vec::new();
    for (idx, &(top, l, r)) in rows.iter().enumerate() {
        let Some(&(bottom, _, _)) = rows.iter().skip(idx + 1).find(|(_, a, b)| l.abs_diff(*a) <= 4 && r.abs_diff(*b) <= 4) else { continue };
        let dy = bottom - top;
        if dy < 10 || dy as f32 > scale * 120.0 {
            continue;
        }
        let mut edges = Vec::new();
        for x in l..r {
            if (top..=bottom).filter(|&y| dark(x, y)).count() * 10 >= dy * 9 && edges.last().is_none_or(|&old| x - old > 4) {
                edges.push(x);
            }
        }
        if edges.len() < 3 {
            continue;
        }
        let margin = (scale * 0.9).max(1.0);
        for pair in edges.windows(2) {
            let [a, b] = *pair else { continue };
            if ((b - a) as f32) < scale * 9.0 {
                continue;
            }
            let bounds = [
                (a as f32 + margin) / w as f32,
                (top as f32 + margin) / h as f32,
                (b as f32 - margin) / w as f32,
                (bottom as f32 - margin) / h as f32,
            ];
            out.push(Region { bounds, kind: Kind::Cell, text: String::new() });
            if out.len() >= 384 {
                return out;
            }
        }
    }
    out
}

#[derive(Clone)]
struct ScanWord {
    text: String,
    rect: [f32; 4],
}

#[cfg(windows)]
fn native_lines(bytes: &[u8], w: usize, h: usize) -> windows::core::Result<Vec<Vec<ScanWord>>> {
    use windows::{
        Graphics::Imaging::{BitmapPixelFormat, SoftwareBitmap},
        Media::Ocr::OcrEngine,
        Security::Cryptography::CryptographicBuffer,
    };
    let gray: Vec<u8> =
        bytes.chunks_exact(4).map(|p| ((77 * u32::from(p[0]) + 150 * u32::from(p[1]) + 29 * u32::from(p[2]) + 128) >> 8) as u8).collect();
    let buffer = CryptographicBuffer::CreateFromByteArray(&gray)?;
    let bitmap = SoftwareBitmap::CreateCopyFromBuffer(&buffer, BitmapPixelFormat::Gray8, w as i32, h as i32)?;
    let reader = OcrEngine::TryCreateFromUserProfileLanguages()?;
    let result = reader.RecognizeAsync(&bitmap)?.join()?;
    let mut lines = Vec::new();
    for line in result.Lines()? {
        let mut words = Vec::new();
        for word in line.Words()? {
            let r = word.BoundingRect()?;
            words.push(ScanWord { text: word.Text()?.to_string_lossy(), rect: [r.X, r.Y, r.X + r.Width, r.Y + r.Height] });
        }
        lines.push(words);
    }
    Ok(lines)
}

fn read_lines(bytes: &[u8], w: usize, h: usize) -> Option<Vec<Vec<ScanWord>>> {
    #[cfg(windows)]
    if let Ok(lines) = native_lines(bytes, w, h) {
        return Some(lines);
    }
    let lines = ocr::engine().ok()?.recognize(bytes, w as u32, h as u32).ok()?;
    Some(lines.into_iter().map(|l| l.words.into_iter().map(|word| ScanWord { text: word.text, rect: word.rect }).collect()).collect())
}

fn analyze(bytes: &[u8], w: usize, h: usize, scale: f32) -> ResultPage {
    analyze_scan(bytes, w, h, scale, None)
}
fn analyze_scan(bytes: &[u8], w: usize, h: usize, scale: f32, detail: Option<(&[u8], usize, usize)>) -> ResultPage {
    let mut regions = cells(bytes, w, h, scale);
    let mut scan = crate::scan_fields::Scan::default();
    scan.read(bytes, w, h, scale);
    for (bounds, check) in scan.hits {
        let [l, t, r, b] = bounds;
        if check || !regions.iter().any(|s| hit(s.bounds, (l + r) * 0.5, (t + b) * 0.5)) {
            regions.push(Region { bounds, kind: if check { Kind::Check(false) } else { Kind::Text }, text: String::new() });
        }
    }
    for bounds in scan.marked {
        regions.push(Region { bounds, kind: Kind::Check(true), text: String::new() });
    }
    regions.sort_by_key(|s| !matches!(s.kind, Kind::Check(_)));
    let mut recognized = read_lines(bytes, w, h);
    // Retry at the original sampling density only for sparse results or tiny print.
    let sparse = recognized.as_ref().is_none_or(|lines| {
        let words = lines.iter().flatten().take(8000);
        let n = words.clone().count();
        n < 6 || words.filter(|v| v.rect[3] - v.rect[1] < 14.).count() * 4 > n
    });
    if sparse
        && let Some((pixels, dx, dy)) = detail
        && dx.max(dy) <= 4096
        && let Some(mut fine) = read_lines(pixels, dx, dy)
    {
        let score = |lines: &[Vec<ScanWord>]| {
            lines.iter().flatten().take(8000).map(|word| word.text.chars().filter(|c| c.is_alphanumeric()).take(32).count()).sum::<usize>()
        };
        if score(&fine) > recognized.as_deref().map_or(0, score) {
            for word in fine.iter_mut().flatten() {
                for (k, c) in word.rect.iter_mut().enumerate() {
                    *c *= if k % 2 == 0 { w as f32 / dx as f32 } else { h as f32 / dy as f32 };
                }
            }
            recognized = Some(fine);
        }
    }
    let ocr_failed = recognized.is_none();
    let mut samples = Vec::new();
    for line in recognized.unwrap_or_default().into_iter().take(1000) {
        let mut current: Option<Region> = None;
        for word in line.into_iter().take(180) {
            let [l, t, r, b] = word.rect;
            if !word.rect.iter().all(|v| v.is_finite()) || r <= l || b <= t || b - t > h as f32 * 0.25 {
                continue;
            }
            let (x, y) = ((l + r) * 0.5 / w as f32, (t + b) * 0.5 / h as f32);
            if samples.len() < 8000 {
                samples.push(ScanWord { text: word.text.clone(), rect: [l / w as f32, t / h as f32, r / w as f32, b / h as f32] });
            }
            if let Some(area) = regions.iter_mut().find(|v| hit(v.bounds, x, y)) {
                if !matches!(area.kind, Kind::Check(_)) && area.text.len() < 1024 {
                    if !area.text.is_empty() {
                        area.text.push(' ');
                    }
                    area.text.push_str(&word.text);
                }
                continue;
            }
            let bounds = [(l - 2.0) / w as f32, (t - 3.0) / h as f32, (r + 2.0) / w as f32, (b + 3.0) / h as f32].map(|v| v.clamp(0.0, 1.0));
            if let Some(prev) = current.as_mut()
                && l - prev.bounds[2] * (w as f32) < (b - t) * 1.4
            {
                prev.bounds[1] = prev.bounds[1].min(bounds[1]);
                prev.bounds[2] = prev.bounds[2].max(bounds[2]);
                prev.bounds[3] = prev.bounds[3].max(bounds[3]);
                prev.text.push(' ');
                prev.text.push_str(&word.text);
            } else {
                if let Some(old) = current.take() {
                    regions.push(old);
                }
                current = Some(Region { bounds, kind: Kind::Text, text: word.text });
            }
        }
        if let Some(old) = current {
            regions.push(old);
        }
        if regions.len() >= 1200 {
            break;
        }
    }
    let ink = bytes
        .chunks_exact(4 * w)
        .map(|row| {
            let mut mask = vec![0u64; w.div_ceil(64)];
            for (x, pixel) in row.chunks_exact(4).enumerate() {
                if pixel[3] > 128 && pixel[1] < 180 {
                    mask[x / 64] |= 1u64 << (x % 64);
                }
            }
            mask
        })
        .collect();
    ResultPage { regions, ocr_failed, samples, ink, width: w, pixels: Vec::new(), native: Vec::new(), runs: Vec::new() }
}

impl ResultPage {
    // Estimate the paper and lettering independently. Sampling only the
    // selected line avoids carrying a nearby banner into an unrelated field.
    fn colors(&self, b: Bounds) -> ([u8; 3], [u8; 3]) {
        let w = self.width;
        let h = self.ink.len();
        let [l, t, r, d] = b;
        let (x0, x1, y0, y1) = ((l * w as f32) as usize, (r * w as f32) as usize, (t * h as f32) as usize, (d * h as f32) as usize);
        let mut counts = std::collections::BTreeMap::new();
        for y in (y0..y1).step_by(((y1 - y0) / 24).max(1)) {
            for x in (x0..x1).step_by(((x1 - x0) / 120).max(1)) {
                if let Some(&[r, g, b]) = self.pixels.get((y * w + x) * 4..(y * w + x) * 4 + 3) {
                    let key = [r / 16, g / 16, b / 16];
                    let count = counts.entry(key).or_insert((0usize, [r, g, b]));
                    count.0 += 1;
                }
            }
        }
        let paper = counts.values().max_by_key(|c| c.0).map_or([255; 3], |v| v.1);
        let dist = |v: [u8; 3]| v.iter().zip(paper).map(|(a, b)| usize::from(a.abs_diff(b))).sum::<usize>();
        let fg = counts.values().filter(|v| v.0 >= 3 && dist(v.1) > 145).max_by_key(|v| dist(v.1)).map_or([0; 3], |v| v.1);
        (paper, fg)
    }
    fn line(&self, area: &Region, p: &PageInfo) -> Option<usize> {
        if area.text.is_empty() || p.rotation != 0 {
            return None;
        }
        let clean = |s: &str| s.split_whitespace().collect::<String>();
        let known = clean(&area.text);
        self.native.iter().position(|line| {
            let [l, b, r, t] = line.rect;
            let [x, y] = p.user_to_view(((l + r) * 0.5) as f32, ((b + t) * 0.5) as f32);
            !line.invisible
                && line.decodable
                && (4.0..=96.).contains(&line.size)
                && hit(area.bounds, x / p.width, y / p.height)
                && clean(&line.text) == known
        })
    }
}

fn user_rect(p: &dreamlab_pdf_render::PageInfo, [l, t, r, b]: [f32; 4]) -> [f64; 4] {
    let a = p.view_to_user(l * p.width, t * p.height);
    let z = p.view_to_user(r * p.width, b * p.height);
    [a[0].min(z[0]), a[1].min(z[1]), a[0].max(z[0]), a[1].max(z[1])].map(f64::from)
}

type Bounds = [f32; 4];
fn overlaps(a: Bounds, b: Bounds) -> bool {
    a[0] < b[2] && a[2] > b[0] && a[1] < b[3] && a[3] > b[1]
}
fn union(a: Bounds, b: Bounds) -> Bounds {
    [a[0].min(b[0]), a[1].min(b[1]), a[2].max(b[2]), a[3].max(b[3])]
}

// Only join neighbouring lines in the same column. Keep the source lines
// separate until the user explicitly requests a paragraph.
fn paragraph(result: &ResultPage, area: &Region, p: &PageInfo) -> (Bounds, String) {
    let a = area.bounds;
    let height = a[3] - a[1];
    let mut lines: Vec<_> = result
        .regions
        .iter()
        .filter(|r| {
            let b = r.bounds;
            r.kind == Kind::Text && !r.text.is_empty() && (a[0] - b[0]).abs() * p.width < 12. && (0.65..1.45).contains(&((b[3] - b[1]) / height))
        })
        .collect();
    lines.sort_by(|x, y| x.bounds[1].total_cmp(&y.bounds[1]));
    let Some(i) = lines.iter().position(|r| r.bounds == a) else { return (a, area.text.clone()) };
    let connected = |i: usize| {
        let prev = lines[i].bounds;
        let next = lines[i + 1].bounds;
        let gap = next[1] - prev[3];
        gap >= -0.3 * height && gap < height * 0.86 && (prev[2] - prev[0]) * p.width > 35.
    };
    let (mut start, mut end) = (i, i);
    while start > 0 && connected(start - 1) {
        start -= 1;
    }
    while end + 1 < lines.len() && connected(end) {
        end += 1;
    }
    let block = &lines[start..=end];
    let bounds = block.iter().fold(a, |b, r| union(b, r.bounds));
    if result.regions.iter().any(|r| overlaps(r.bounds, bounds) && !block.iter().any(|x| x.bounds == r.bounds)) {
        return (a, area.text.clone());
    }
    (bounds, block.iter().map(|r| r.text.as_str()).collect::<Vec<_>>().join(" "))
}

struct Grid {
    bounds: Bounds,
    rows: Vec<Vec<String>>,
    widths: Vec<f32>,
    row: usize,
    col: usize,
}
impl Grid {
    fn detect(result: &ResultPage, area: &Region, p: &PageInfo) -> Option<Self> {
        let mut bounds = area.bounds;
        let (dx, dy) = (3.4 / p.width, 3.4 / p.height);
        loop {
            let old = bounds;
            for r in &result.regions {
                let [l, t, x, y] = bounds;
                if r.kind == Kind::Cell && overlaps([l - dx, t - dy, x + dx, y + dy], r.bounds) {
                    bounds = union(bounds, r.bounds);
                }
            }
            if old == bounds {
                break;
            }
        }
        let mut cells: Vec<_> = result.regions.iter().filter(|r| overlaps(bounds, r.bounds)).collect();
        if cells.len() > 96 || cells.len() < 2 || cells.iter().any(|r| r.kind != Kind::Cell) {
            return None;
        }
        cells.sort_by(|a, b| a.bounds[1].total_cmp(&b.bounds[1]).then(a.bounds[0].total_cmp(&b.bounds[0])));
        let n = cells.iter().take_while(|r| r.bounds[1] == cells[0].bounds[1]).count();
        if n < 2 || cells.len() % n != 0 {
            return None;
        }
        let mut rows = Vec::new();
        let mut active = (0, 0);
        for (i, line) in cells.chunks(n).enumerate() {
            for (j, c) in line.iter().enumerate() {
                if c.bounds[1] != line[0].bounds[1] || (c.bounds[0] - cells[j].bounds[0]).abs() > dx || (c.bounds[2] - cells[j].bounds[2]).abs() > dx
                {
                    return None;
                }
                if c.bounds == area.bounds {
                    active = (i, j);
                }
            }
            rows.push(line.iter().map(|r| r.text.clone()).collect());
        }
        let widths = cells[..n].iter().map(|r| r.bounds[2] - r.bounds[0]).collect();
        let [l, t, r, b] = bounds;
        Some(Self {
            bounds: [l - dx * 0.52, t - dy * 0.52, r + dx * 0.52, b + dy * 0.52].map(|v| v.clamp(0., 1.)),
            rows,
            widths,
            row: active.0,
            col: active.1,
        })
    }
    fn controls(&mut self, ui: &mut egui::Ui, draft: &mut String) {
        self.rows[self.row][self.col] = draft.clone();
        let (m, n) = (self.rows.len(), self.widths.len());
        ui.label(format!("{} × {}    ·    Row {}   Column {}", m, n, self.row + 1, self.col + 1));
        ui.horizontal(|ui| {
            if ui.add_enabled((m + 1) * n <= 96, egui::Button::new(tl!("Insert row"))).clicked() {
                self.row += 1;
                self.rows.insert(self.row, vec![String::new(); n]);
            }
            if ui.add_enabled(m > 1, egui::Button::new(tl!("Delete row"))).clicked() {
                self.rows.remove(self.row);
                self.row = self.row.min(m - 2);
            }
        });
        ui.horizontal(|ui| {
            if ui.add_enabled(self.rows.len() * (n + 1) <= 96, egui::Button::new(tl!("Insert column"))).clicked() {
                self.widths.insert(self.col + 1, self.widths[self.col]);
                self.col += 1;
                for row in &mut self.rows {
                    row.insert(self.col, String::new());
                }
            }
            if ui.add_enabled(n > 1, egui::Button::new(tl!("Delete column"))).clicked() {
                self.widths.remove(self.col);
                for row in &mut self.rows {
                    row.remove(self.col);
                }
                self.col = self.col.min(n - 2);
            }
        });
        ui.horizontal(|ui| {
            if ui.button(tl!("Equal widths")).clicked() {
                self.widths.fill(1.);
            }
            let total: f32 = self.widths.iter().sum();
            let mut percent = self.widths[self.col] * 100. / total;
            if self.widths.len() > 1 && ui.add(egui::DragValue::new(&mut percent).range(5.0..=95.0).suffix("%")).changed() {
                let rest: f32 = self.widths.iter().enumerate().filter(|(i, _)| *i != self.col).map(|(_, w)| *w).sum();
                for (i, w) in self.widths.iter_mut().enumerate() {
                    *w = if i == self.col { percent } else { (*w / rest.max(0.0001) * (100. - percent)).max(0.001) };
                }
            }
        });
        *draft = self.rows[self.row][self.col].clone();
        ui.small(tl!("Click a cell or press Tab to move. Review all OCR values before applying the entire grid."));
    }
}
struct Placement {
    bounds: Bounds,
    text: String,
    size: f64,
    multi: bool,
}
struct Layout {
    run: Option<Bounds>,
    local: Option<usize>,
    native: Option<usize>,
    colors: ([u8; 3], [u8; 3]),
    font: FieldFont,
    size: f64,
    paragraph: Option<Bounds>,
    grid: Option<Grid>,
    preview: Vec<Placement>,
}
impl Default for Layout {
    fn default() -> Self {
        Self {
            local: None,
            native: None,
            run: None,
            colors: ([255; 3], [0; 3]),
            font: FieldFont::Helvetica,
            size: 11.,
            paragraph: None,
            grid: None,
            preview: Vec::new(),
        }
    }
}
fn measure(font: FieldFont, text: &str, size: f64) -> f64 {
    let base = helvetica_width(text, size);
    match font {
        FieldFont::Courier => text.chars().count() as f64 * 0.6 * size,
        FieldFont::Times => base * 0.92,
        _ => base,
    }
}
impl Layout {
    // Compare the relative widths of several OCR words at a common em size.
    fn matched(result: &ResultPage, bounds: Bounds, p: &PageInfo) -> Self {
        let mut samples = Vec::new();
        for word in &result.samples {
            let [l, t, r, b] = word.rect;
            if hit(bounds, (l + r) / 2., (t + b) / 2.) && word.text.chars().count() >= 2 {
                let factor = if word.text.chars().any(|c| "gjpqy".contains(c)) { 0.93 } else { 0.73 };
                samples.push((word.text.as_str(), ((r - l) * p.width) as f64, ((b - t) * p.height) as f64 / factor));
            }
        }
        if samples.is_empty() {
            return Self::default();
        }
        let mut best = Self::default();
        let mut score = f64::INFINITY;
        for font in FieldFont::ALL {
            let mut sizes: Vec<_> = samples.iter().map(|(s, w, _)| (w + 0.55) / measure(font, s, 1.).max(0.1)).collect();
            sizes.sort_by(f64::total_cmp);
            let size = sizes[sizes.len() / 2].clamp(4., 96.);
            let cost = samples
                .iter()
                .map(|(s, w, h)| ((measure(font, s, size) - w - 0.55) / w.max(1.)).abs() + 0.32 * ((size - h) / size).abs())
                .sum::<f64>()
                / samples.len() as f64
                + if font != FieldFont::Helvetica { 0.018 } else { 0. };
            if cost < score {
                score = cost;
                best.font = font;
                best.size = (size * 2.).round() / 2.;
            }
        }
        if let Some(face) = local::estimate(result, bounds, p, best.size as f32, false, false) {
            best.local = Some(face.id);
            best.size = face.size as f64;
            best.font = match face.family {
                1 => FieldFont::Times,
                2 => FieldFont::Courier,
                _ => FieldFont::Helvetica,
            };
        }
        best.colors = result.colors(bounds);
        best
    }
    fn lines(&self, s: &str, size: f64, width: f64) -> Vec<String> {
        wrap_with(s, size, width, |s, z| {
            self.local.and_then(|i| local::width(i, s, z)).unwrap_or_else(|| measure(self.font, s, z).max(helvetica_width(s, z)))
        })
    }
    fn plan(&self, area: &Region, draft: &str, result: &ResultPage, p: &PageInfo, occupied: &[Bounds]) -> Option<Vec<Placement>> {
        let mut out = Vec::new();
        let mut add = |bounds: Bounds, text: &str, multi: bool, grid: bool| {
            let pad = if grid { 5.2 } else { 4. };
            let width = ((bounds[2] - bounds[0]) * p.width) as f64 - pad;
            let height = ((bounds[3] - bounds[1]) * p.height) as f64 - pad;
            if width < 3. || height < 3. || occupied.iter().any(|b| overlaps(*b, bounds)) {
                return None;
            }
            let fits = |size: f64| {
                if multi {
                    self.lines(text, size, width).len() as f64 * size * 1.15 <= height
                } else {
                    size * 0.96 <= height
                        && self
                            .local
                            .and_then(|i| local::width(i, text, size))
                            .unwrap_or_else(|| measure(self.font, text, size).max(helvetica_width(text, size)))
                            <= width
                }
            };
            let mut size = self.size;
            if !fits(size) {
                if !fits(4.) {
                    return None;
                }
                let (mut lo, mut hi) = (8, (size * 2.).ceil() as i32);
                while hi - lo > 1 {
                    let mid = (lo + hi) / 2;
                    if fits(mid as f64 / 2.) { lo = mid } else { hi = mid }
                }
                size = lo as f64 / 2.;
            }
            out.push(Placement { bounds, text: text.to_owned(), size, multi });
            Some(())
        };
        if let Some(g) = &self.grid {
            let [l, t, r, b] = g.bounds;
            let sum: f32 = g.widths.iter().sum();
            let dy = (b - t) / g.rows.len() as f32;
            for (i, row) in g.rows.iter().enumerate() {
                let y = t + i as f32 * dy;
                let mut x = l;
                for (j, text) in row.iter().enumerate() {
                    let right = x + (r - l) * g.widths[j] / sum;
                    add([x, y, right, y + dy], text, false, true)?;
                    x = right;
                }
            }
        } else {
            let mut b = self.paragraph.or(self.run).unwrap_or(area.bounds);
            if area.kind == Kind::Text && (self.run.is_none() || self.paragraph.is_some()) {
                let original = b;
                let obstacles: Vec<_> =
                    result.regions.iter().map(|r| r.bounds).filter(|r| !overlaps(*r, original)).chain(occupied.iter().copied()).collect();
                let dx = 2.5 / p.width;
                let dy = 2. / p.height;
                let expanded = [(b[0] - dx).max(0.), (b[1] - dy).max(0.), (b[2] + dx).min(1.), (b[3] + dy).min(1.)];
                if !obstacles.iter().any(|r| overlaps(*r, expanded)) {
                    b = expanded;
                }
                if self.paragraph.is_some() {
                    let width = ((b[2] - b[0]) * p.width) as f64 - 4.;
                    let needed = self.lines(draft, self.size, width.max(1.)).len() as f64 * self.size * 1.15 + 4.5;
                    let mut bottom = (b[1] + needed as f32 / p.height).max(b[3]).min(1.);
                    for r in obstacles {
                        if r[1] >= b[3] && r[0] < b[2] && r[2] > b[0] {
                            bottom = bottom.min(r[1]);
                        }
                    }
                    let h = result.ink.len() as f32;
                    let left = (b[0] * result.width as f32) as usize;
                    let right = ((b[2] * result.width as f32).ceil() as usize).min(result.width);
                    for y in (b[3] * h).ceil() as usize..(bottom * h) as usize {
                        let row = &result.ink[y];
                        if (left..right).filter(|x| row[x / 64] & (1u64 << (x % 64)) != 0).take(4).count() == 4 {
                            bottom = (y as f32 / h - 1. / p.height).max(b[3]);
                            break;
                        }
                    }
                    b[3] = bottom;
                }
            }
            add(b, draft, self.paragraph.is_some(), false)?;
        }
        Some(out)
    }
}

impl Flow {
    pub(crate) fn rebuilding(&self) -> bool {
        self.studio.is_some()
    }
    fn new(page: usize) -> Self {
        Self {
            caret: None,
            commit: false,
            original: None,
            studio: None,
            scan: false,
            fields: false,
            page,
            rx: None,
            result: None,
            selected: None,
            draft: String::new(),
            focus: false,
            toggle: false,
            failed: false,
            drawing: false,
            corner: None,
            layout: Layout::default(),
        }
    }
    pub fn waiting(&self) -> bool {
        self.rx.is_none() && self.result.is_none() && !self.failed
    }
    pub fn receive(&mut self, ctx: &egui::Context, r: RenderedPage) {
        if !self.waiting() || self.page != r.request.page {
            return;
        }
        let (w, h) = (r.width as usize, r.height as usize);
        if r.error.is_some() || !(8..=1800).contains(&w) || !(8..=1800).contains(&h) || r.rgba.len() != 4 * w * h {
            self.failed = true;
            return;
        }
        let (tx, rx) = channel();
        self.rx = Some(rx);
        let repaint = ctx.clone();
        let work = move || {
            local::load();
            let mut result = analyze(&r.rgba, w, h, r.request.scale);
            result.pixels = r.rgba.to_vec();
            let _ = tx.send(result);
            repaint.request_repaint();
        };
        #[cfg(not(target_arch = "wasm32"))]
        if std::thread::Builder::new().name("dreamflow".into()).spawn(work).is_err() {
            self.failed = true;
        }
        #[cfg(target_arch = "wasm32")]
        work();
    }
    pub fn paint(&mut self, ui: &mut egui::Ui, resp: &egui::Response, xf: &PageXform, info: &DocInfo, page: usize) -> bool {
        if page != self.page {
            return false;
        }
        let Some(p) = info.pages.get(page) else { return false };
        let Some(result) = self.result.as_mut() else { return false };
        if self.drawing {
            if resp.contains_pointer()
                && let Some(pos) = ui.input(|i| i.pointer.hover_pos())
            {
                ui.ctx().set_cursor_icon(egui::CursorIcon::Crosshair);
                let (x, y) = xf.screen_to_norm(pos);
                if let Some((a, b)) = self.corner {
                    let bounds = [a.min(x), b.min(y), a.max(x), b.max(y)];
                    let rect = xf.user_rect(info, page, user_rect(p, bounds).map(|v| v as f32));
                    ui.painter().rect_stroke(rect, 2, Stroke::new(2.0, theme::Tokens::get(ui.ctx()).accent_text), egui::StrokeKind::Inside);
                    if resp.clicked() && (x - a).abs() * p.width >= 5.0 && (y - b).abs() * p.height >= 5.0 {
                        result.regions.insert(0, Region { bounds, kind: Kind::Text, text: String::new() });
                        self.selected = Some(0);
                        self.layout = Layout::default();
                        self.draft.clear();
                        self.focus = true;
                        self.drawing = false;
                        self.corner = None;
                    }
                } else if resp.clicked() {
                    self.corner = Some((x, y));
                }
            }
            return true;
        }
        let mut over = false;
        for (i, area) in result.regions.iter().enumerate() {
            let rect = xf.user_rect(info, page, user_rect(p, area.bounds).map(|v| v as f32));
            if !rect.intersects(ui.clip_rect()) {
                continue;
            }
            let hot = !over && resp.contains_pointer() && ui.input(|input| input.pointer.hover_pos().is_some_and(|pos| rect.contains(pos)));
            let color = match area.kind {
                Kind::Check(_) => Color32::from_rgb(0, 145, 120),
                Kind::Cell => Color32::from_rgb(29, 108, 211),
                Kind::Text => Color32::from_rgb(104, 68, 204),
            };
            let active = hot || self.selected == Some(i);
            ui.painter().rect_filled(rect, 2, color.gamma_multiply(if active { 0.16 } else { 0.045 }));
            ui.painter().rect_stroke(
                rect,
                2,
                Stroke::new(if active { 2.0 } else { 0.8 }, color.gamma_multiply(if active { 1.0 } else { 0.6 })),
                egui::StrokeKind::Inside,
            );
            if hot {
                over = true;
                ui.ctx().set_cursor_icon(if matches!(area.kind, Kind::Check(_)) { egui::CursorIcon::PointingHand } else { egui::CursorIcon::Text });
                if resp.clicked()
                    && self.layout.grid.is_none()
                    && self.layout.paragraph.is_none()
                    && self.selected.is_none_or(|j| result.regions.get(j).is_some_and(|v| v.text == self.draft))
                {
                    self.selected = Some(i);
                    self.layout = Layout::matched(result, area.bounds, p);
                    self.draft = area.text.clone();
                    if let Some((bounds, line)) =
                        result.runs.iter().find(|(b, _)| hit(*b, (area.bounds[0] + area.bounds[2]) * 0.5, (area.bounds[1] + area.bounds[3]) * 0.5))
                    {
                        self.layout.run = Some(*bounds);
                        self.layout.size = line.size;
                        self.layout.local = local::named(&line.base_font, line.size as f32).map(|v| v.id);
                        self.layout.colors.1 = line.color.map(|v| (v * 255.).round() as u8);
                        self.draft = line.text.clone();
                    }
                    if let Some(j) = result.line(area, p)
                        && let Some(line) = result.native.get(j)
                    {
                        self.layout.native = Some(j);
                        self.draft = line.text.clone();
                        self.layout.size = line.size;
                        self.layout.local = local::named(&line.base_font, line.size as f32).map(|v| v.id).or(self.layout.local);
                    }
                    self.toggle = matches!(area.kind, Kind::Check(_));
                    self.caret = if xf.rot == 0 && !self.toggle { resp.interact_pointer_pos() } else { None };
                    self.focus = self.caret.is_none();
                    ui.ctx().request_repaint();
                }
            }
        }
        if self.selected.is_some() && xf.rot == 0 {
            let zoom = xf.rect.width() / p.width;
            for (i, item) in self.layout.preview.iter().enumerate() {
                let rect = xf.user_rect(info, page, user_rect(p, item.bounds).map(|v| v as f32));
                if !rect.intersects(ui.clip_rect()) {
                    continue;
                }
                let mut active = true;
                if let Some(grid) = self.layout.grid.as_mut() {
                    let n = grid.widths.len();
                    active = i == grid.row * n + grid.col;
                    if resp.contains_pointer() && ui.input(|input| input.pointer.hover_pos().is_some_and(|pos| rect.contains(pos))) {
                        over = true;
                        if resp.clicked() {
                            grid.row = i / n;
                            grid.col = i % n;
                            self.draft = item.text.clone();
                            self.focus = true;
                        }
                    }
                }
                let paint = ui.painter().with_clip_rect(ui.clip_rect().intersect(rect));
                if self.layout.grid.is_none() && !item.multi {
                    let (paper, ink) = self.layout.colors;
                    let size = (item.size as f32 * zoom).clamp(8., 110.);
                    let face =
                        self.layout.local.and_then(|id| local::preview(ui.ctx(), id, size)).unwrap_or_else(|| egui::FontId::proportional(size));
                    let id = ui.id().with(("flow-direct", page, self.selected));
                    let mut child =
                        ui.new_child(egui::UiBuilder::new().id_salt(id).max_rect(rect).layout(egui::Layout::left_to_right(egui::Align::Center)));
                    child.set_clip_rect(rect.intersect(ui.clip_rect()));
                    paint.rect_filled(rect, 0, Color32::from_rgb(paper[0], paper[1], paper[2]));
                    let mut output = egui::TextEdit::singleline(&mut self.draft)
                        .id(id)
                        .font(face)
                        .frame(egui::Frame::NONE)
                        .text_color(Color32::from_rgb(ink[0], ink[1], ink[2]))
                        .margin(1)
                        .desired_width(rect.width())
                        .char_limit(1024)
                        .show(&mut child);
                    if let Some(pos) = self.caret.take() {
                        output.response.request_focus();
                        let cursor = output.galley.cursor_from_pos(pos - output.galley_pos);
                        output.state.cursor.set_char_range(Some(egui::text::CCursorRange::one(cursor)));
                        output.state.store(ui.ctx(), id);
                    }
                    if output.response.lost_focus() && ui.input(|input| input.key_pressed(egui::Key::Enter)) {
                        self.commit = true;
                        ui.ctx().request_repaint();
                    }
                    if output.response.hovered() {
                        over = true;
                    }
                    paint.rect_stroke(rect, 2, Stroke::new(1.5, theme::Tokens::get(ui.ctx()).accent_text), egui::StrokeKind::Inside);
                    continue;
                }
                paint.rect_filled(rect, 0, if active { Color32::from_rgb(242, 240, 255) } else { Color32::WHITE });
                paint.rect_stroke(
                    rect,
                    0,
                    Stroke::new(if active { 2. } else { 1. }, if active { Color32::from_rgb(95, 60, 205) } else { Color32::DARK_GRAY }),
                    egui::StrokeKind::Inside,
                );
                let size = item.size as f32 * zoom;
                let font = if self.layout.font == FieldFont::Courier { egui::FontId::monospace(size) } else { egui::FontId::proportional(size) };
                let lines =
                    if item.multi { self.layout.lines(&item.text, item.size, (rect.width() / zoom) as f64 - 4.) } else { vec![item.text.clone()] };
                let mut y = if item.multi { rect.top() + 2. * zoom + size * 0.52 } else { rect.center().y };
                for line in lines {
                    paint.text(egui::pos2(rect.left() + 2. * zoom, y), egui::Align2::LEFT_CENTER, line, font.clone(), Color32::BLACK);
                    y += size * 1.15;
                }
            }
        }
        over
    }
}

pub fn start(app: &mut DreamLabPdfApp) {
    let Some((i, id)) = app.active_ids() else { return };
    if !app.session.get(id).is_some_and(|d| d.allows_modification() && d.allows_form_filling()) {
        app.notify_tr("This document does not allow form editing");
        return;
    }
    crate::autopilot::stop(&mut app.views[i]);
    app.select_mode(Mode::Sign);
    app.quick_tool = QuickTool::Select;
    app.views[i].flow = Some(Flow::new(app.views[i].current));
}

pub fn panel(app: &mut DreamLabPdfApp, ui: &mut egui::Ui) {
    if app.mode != Mode::Sign {
        return;
    }
    let Some((index, id)) = app.active_ids() else { return };
    let Some(doc) = app.session.get(id) else { return };
    let view = &mut app.views[index];
    let Some(flow) = view.flow.as_mut() else { return };
    if flow.studio.is_some() {
        book::show(app, ui.ctx(), index);
        return;
    }
    if flow.page != view.current && flow.selected.is_none() {
        *flow = Flow::new(view.current);
    }
    let page = flow.page;
    let Some(info) = doc.info.pages.get(page) else {
        view.flow = None;
        return;
    };
    if let Some(rx) = flow.rx.as_ref() {
        match rx.try_recv() {
            Ok(mut result) => {
                let images = doc.page_images(page);
                flow.scan = !doc.is_signed() && images.iter().any(|im| !im.is_form);
                if flow.scan && images.iter().any(|im| im.is_form && im.name.starts_with("DFRun")) {
                    let lines = doc.reading_lines(page);
                    for im in images.iter().filter(|im| im.is_form && im.name.starts_with("DFRun")).take(1000) {
                        let [l, b, r, t] = im.rect;
                        let mut inside = lines.iter().take(5000).filter(|line| {
                            let [x, y, u, v] = line.rect;
                            let (cx, cy) = ((x + u) * 0.5, (y + v) * 0.5);
                            !line.invisible && (4.0..=96.).contains(&line.size) && cx >= l && cx <= r && cy >= b && cy <= t
                        });
                        let Some(line) = inside.next() else { continue };
                        if inside.next().is_some() {
                            continue;
                        }
                        let [x, y] = info.user_to_view(l as f32, t as f32);
                        let [u, v] = info.user_to_view(r as f32, b as f32);
                        let bounds = [x.min(u) / info.width, y.min(v) / info.height, u.max(x) / info.width, v.max(y) / info.height];
                        if !bounds.iter().all(|v| (0.0..=1.0).contains(v)) {
                            continue;
                        }
                        result
                            .regions
                            .retain(|a| a.kind != Kind::Text || !hit(bounds, (a.bounds[0] + a.bounds[2]) * 0.5, (a.bounds[1] + a.bounds[3]) * 0.5));
                        result.regions.push(Region { bounds, kind: Kind::Text, text: line.text.clone() });
                        result.runs.push((bounds, line.clone()));
                    }
                }
                if !doc.info.fonts.is_empty() {
                    result.native = doc.text_lines(page);
                }
                flow.original = Some(std::sync::Arc::downgrade(&doc.bytes));
                flow.result = Some(result);
                flow.rx = None;
            }
            Err(TryRecvError::Disconnected) => {
                flow.failed = true;
                flow.rx = None;
            }
            Err(TryRecvError::Empty) => ui.ctx().request_repaint_after(std::time::Duration::from_millis(150)),
        }
    }
    let blocked: Vec<_> = doc
        .form
        .iter()
        .flat_map(|f| &f.widgets)
        .filter(|w| w.page == Some(page))
        .map(|w| {
            let [l, b, r, t] = w.rect;
            let [x, y] = info.user_to_view(l as f32, t as f32);
            let [u, v] = info.user_to_view(r as f32, b as f32);
            [x.min(u) / info.width, y.min(v) / info.height, x.max(u) / info.width, y.max(v) / info.height]
        })
        .collect();
    if let Some(result) = flow.result.as_mut() {
        let occupied: Vec<_> = doc.form.iter().flat_map(|f| &f.widgets).filter(|w| w.page == Some(page)).map(|w| w.rect).collect();
        let selected = flow.selected.take();
        let mut kept = 0;
        let mut pos = 0;
        result.regions.retain(|a| {
            let [l, b, r, t] = user_rect(info, a.bounds);
            let keep = r - l >= 4.0 && t - b >= 4.0 && !occupied.iter().any(|&[x, y, u, v]| l < u && r > x && b < v && t > y);
            if keep {
                if selected == Some(pos) {
                    flow.selected = Some(kept);
                }
                kept += 1;
            }
            pos += 1;
            keep
        });
    }
    let (mut apply, mut done, mut save, mut rescan) = (flow.toggle || std::mem::take(&mut flow.commit), false, false, false);
    let mut turn = 0;
    flow.toggle = false;
    let t = theme::Tokens::get(ui.ctx());
    egui::Panel::right("dreamflow").resizable(false).exact_size(278.0).frame(egui::Frame::NONE.fill(t.panel).inner_margin(16)).show(ui, |ui| {
        egui::ScrollArea::vertical().show(ui, |ui| {
            ui.heading("DreamFlow");
            if flow.selected.is_none() && !flow.drawing {
                ui.strong(tl!("Keep layout"));
                ui.small(tl!("Click a highlighted line and type. Enter applies the edit on the original page."));
                ui.add_space(6.);
                if doc.info.encrypted || !doc.allows_assembly() {
                    ui.small(tl!("Document reconstruction is unavailable for protected PDFs."));
                } else {
                    let label = if doc.bytes.starts_with(b"%PDF-1.7\n%DreamLabFlow9\n") { tl!("Resume document") } else { tl!("Rebuild document") };
                    if widgets::pill_button(ui, label, true).clicked() {
                        flow.studio = Some(book::Studio::start(doc.bytes.clone(), doc.info.pages.clone()));
                        ui.ctx().request_repaint();
                    }
                    ui.small(tl!("All pages · editable copy with flowing text and tables"));
                }
                ui.separator();
            }
            ui.label(egui::RichText::new(format!("{} {}   ·   {}", tl!("Page"), page + 1, tl!("Offline"))).color(t.accent_text));
            ui.add_space(10.0);
            if flow.failed {
                ui.label(tl!("Could not read this page. Try scanning it again."));
            } else if let Some(result) = flow.result.as_ref() {
                if flow.scan {
                    ui.checkbox(&mut flow.fields, tl!("Create form fields"));
                    if !flow.fields {
                        ui.small(tl!("Replace scan pixels · selectable text"));
                    }
                }
                let mut counts = [0usize; 3];
                for area in &result.regions {
                    counts[match area.kind {
                        Kind::Text => 0,
                        Kind::Cell => 1,
                        Kind::Check(_) => 2,
                    }] += 1;
                }
                for (label, n, color) in [
                    (tl!("Text areas"), counts[0], t.accent_text),
                    (tl!("Table cells"), counts[1], if t.dark() { Color32::LIGHT_BLUE } else { Color32::from_rgb(24, 93, 177) }),
                    (tl!("Checkboxes"), counts[2], if t.dark() { Color32::LIGHT_GREEN } else { Color32::from_rgb(0, 107, 94) }),
                ] {
                    ui.colored_label(color, format!("{n}   {label}"));
                }
                if result.ocr_failed {
                    ui.label(tl!("OCR unavailable. Check your Windows language pack or local OCR models."));
                }
                ui.separator();
                if let Some(area) = flow.selected.and_then(|i| result.regions.get(i)) {
                    ui.label(
                        egui::RichText::new(if area.kind == Kind::Cell { tl!("Edit cell") } else { tl!("Edit text") }).font(theme::semibold(16.0)),
                    );
                    let lay = &mut flow.layout;
                    let check = matches!(area.kind, Kind::Check(_));
                    if !check && lay.grid.is_none() && lay.paragraph.is_none() {
                        if area.kind == Kind::Cell {
                            if result.ocr_failed {
                                ui.small(tl!("Table restructuring requires local OCR to preserve existing cell text."));
                            } else if let Some(mut grid) = Grid::detect(result, area, info) {
                                if ui.button(tl!("Restructure table")).clicked() {
                                    grid.rows[grid.row][grid.col] = flow.draft.clone();
                                    *lay = Layout::matched(result, grid.bounds, info);
                                    lay.grid = Some(grid);
                                    flow.focus = true;
                                }
                            } else {
                                ui.small(tl!("Restructuring needs an intact rectangular grid of up to 96 cells."));
                            }
                        } else if ui.button(tl!("Reflow paragraph")).clicked() {
                            let (bounds, text) = paragraph(result, area, info);
                            let draft = if area.text.is_empty() { flow.draft.clone() } else { text.replacen(&area.text, &flow.draft, 1) };
                            *lay = Layout::matched(result, bounds, info);
                            lay.paragraph = Some(bounds);
                            flow.draft = draft;
                            flow.focus = true;
                        }
                    }
                    let multi = lay.paragraph.is_some();
                    let edit = if multi {
                        egui::TextEdit::multiline(&mut flow.draft).desired_rows(6).char_limit(12000)
                    } else {
                        egui::TextEdit::singleline(&mut flow.draft).char_limit(1024)
                    };
                    let editor_id = ui.make_persistent_id(("flow_draft", page, flow.selected, multi));
                    let tab = if lay.grid.is_some() && ui.memory(|m| m.has_focus(editor_id)) {
                        ui.input_mut(|input| {
                            if input.consume_key(egui::Modifiers::SHIFT, egui::Key::Tab) {
                                -1
                            } else if input.consume_key(egui::Modifiers::NONE, egui::Key::Tab) {
                                1
                            } else {
                                0
                            }
                        })
                    } else {
                        0
                    };
                    let editor = ui.add(edit.id(editor_id).desired_width(ui.available_width()));
                    if std::mem::take(&mut flow.focus) {
                        editor.request_focus();
                    }
                    if let Some(grid) = lay.grid.as_mut() {
                        grid.controls(ui, &mut flow.draft);
                        if tab != 0 {
                            let n = grid.widths.len();
                            let index = ((grid.row * n + grid.col) as i32 + tab).rem_euclid((n * grid.rows.len()) as i32) as usize;
                            grid.row = index / n;
                            grid.col = index % n;
                            flow.draft = grid.rows[grid.row][grid.col].clone();
                            editor.request_focus();
                        }
                    }
                    if !check {
                        ui.separator();
                        if let Some(line) = lay.native.and_then(|j| result.native.get(j)) {
                            ui.strong(tl!("Original PDF text"));
                            ui.label(format!("{}   {:.1} pt", line.base_font, line.size));
                            if ui.button(tl!("Use a field instead")).clicked() {
                                lay.native = None;
                                flow.fields = true;
                            }
                        }
                        if !flow.fields
                            && flow.scan
                            && lay.native.is_none()
                            && let Some(face) = local::picker(ui, &mut lay.local)
                        {
                            lay.font = match face.family {
                                1 => FieldFont::Times,
                                2 => FieldFont::Courier,
                                _ => FieldFont::Helvetica,
                            };
                        }
                        if lay.native.is_none() {
                            if !flow.scan || flow.fields {
                                lay.local = None;
                            }
                            ui.small(if lay.local.is_some() { tl!("Embedded on save") } else { tl!("Portable PDF font") });
                            ui.horizontal(|ui| {
                                egui::ComboBox::from_id_salt("flow-face").width(119.).selected_text(lay.font.label()).show_ui(ui, |ui| {
                                    for font in FieldFont::ALL {
                                        if ui.selectable_value(&mut lay.font, font, font.label()).clicked() {
                                            lay.local = None;
                                        }
                                    }
                                });
                                ui.add(egui::DragValue::new(&mut lay.size).speed(0.5).range(4.0..=96.0).suffix(" pt"));
                            });
                            if ui.small_button(tl!("Match scan")).clicked() {
                                let style =
                                    Layout::matched(result, lay.grid.as_ref().map(|g| g.bounds).or(lay.paragraph).unwrap_or(area.bounds), info);
                                lay.font = style.font;
                                lay.size = style.size;
                                lay.local = style.local;
                            }
                        }
                        lay.preview = lay.plan(area, &flow.draft, result, info, &blocked).unwrap_or_default();
                        if let Some(line) = lay.native.and_then(|j| result.native.get(j)) {
                            let norm = |text: &str| measure(lay.font, text, 1.);
                            if norm(&flow.draft) > norm(&line.text) * 1.02 {
                                ui.label(tl!("New line may run into nearby content. Shorten it or use a fitted field."));
                                apply = false;
                            }
                        }
                        if lay.preview.is_empty() {
                            ui.label(tl!("Cannot fit safely. Shorten the text or adjust the layout."));
                        } else if let Some(min) = lay.preview.iter().map(|v| v.size).reduce(f64::min)
                            && min < lay.size
                        {
                            ui.label(format!("{} {min:.1} pt", tl!("Reduced to fit · minimum")));
                        }
                    }
                    let valid = check
                        || (!lay.preview.is_empty()
                            && lay
                                .native
                                .and_then(|j| result.native.get(j))
                                .is_none_or(|line| measure(lay.font, &flow.draft, 1.) <= measure(lay.font, &line.text, 1.) * 1.02));
                    apply &= valid;
                    apply |= valid && !multi && lay.grid.is_none() && editor.lost_focus() && ui.input(|input| input.key_pressed(egui::Key::Enter));
                    ui.horizontal_wrapped(|ui| {
                        ui.add_enabled_ui(valid, |ui| {
                            apply |= widgets::pill_button(ui, tl!("Apply edit"), true).clicked();
                        });
                        if widgets::pill_button(ui, tl!("Cancel"), false).clicked() {
                            flow.selected = None;
                            *lay = Layout::default();
                        }
                    });
                } else {
                    if flow.drawing {
                        ui.label(if flow.corner.is_some() {
                            tl!("Click the opposite corner to finish.")
                        } else {
                            tl!("Click one corner of the text or cell you want to replace.")
                        });
                        if ui.button(tl!("Cancel selection")).clicked() {
                            flow.drawing = false;
                            flow.corner = None;
                        }
                    } else {
                        ui.label(tl!("Click a violet text area or a blue cell to edit. Click a teal checkbox to toggle it."));
                        flow.drawing = ui.button(tl!("Select missed area")).clicked();
                    }
                }
                ui.add_space(10.0);
                ui.small(tl!("Source text keeps its PDF font when supported. Checkboxes stay interactive."));
            } else {
                ui.spinner();
                ui.label(tl!("Reading text and finding cells on this device…"));
            }
            ui.separator();
            ui.label(
                egui::RichText::new(if flow.scan && !flow.fields {
                    tl!("Save a copy to keep the original. Use Redact for sensitive information.")
                } else {
                    tl!("Fields leave original content underneath. Use Redact for sensitive information.")
                })
                .small()
                .color(t.text_muted),
            );
            ui.add_space(12.0);
            ui.add_enabled_ui(flow.selected.is_none(), |ui| {
                ui.horizontal_wrapped(|ui| {
                    done = widgets::pill_button(ui, tl!("Done"), false).clicked();
                    save = widgets::pill_button(ui, tl!("Save as…"), true).clicked();
                });
            });
            if flow.rx.is_none() && flow.selected.is_none() {
                ui.horizontal_wrapped(|ui| {
                    rescan = ui.button(tl!("Rescan page")).clicked();
                    if doc.allows_assembly() && !doc.is_signed() {
                        if ui.button(tl!("Turn left")).on_hover_text(tl!("Rotate page and repeat OCR")).clicked() {
                            turn = -90;
                        }
                        if ui.button(tl!("Turn right")).on_hover_text(tl!("Rotate page and repeat OCR")).clicked() {
                            turn = 90;
                        }
                    }
                });
            }
        });
    });
    if done {
        view.flow = None;
        app.select_mode(Mode::Read);
        return;
    }
    if turn != 0 {
        if app.apply_edit(Edit::RotatePages { pages: vec![page], degrees: turn }) {
            app.views[index].flow = Some(Flow::new(page));
        }
        return;
    }
    if rescan {
        *flow = Flow::new(view.current);
        return;
    }
    if save {
        app.run_command("file.save_as");
        return;
    }
    if apply && let Some(area) = flow.selected.and_then(|i| flow.result.as_ref()?.regions.get(i)) {
        if let Some(line) = flow.layout.native {
            let unchanged = flow.original.as_ref().and_then(|v| v.upgrade()).is_some_and(|v| std::sync::Arc::ptr_eq(&doc.bytes, &v));
            if !unchanged {
                app.notify_tr("Page changed. Cancel and rescan before replacing source text.");
                return;
            }
            let edit = Edit::EditTextLine { page, line, text: flow.draft.clone() };
            if app.apply_edit(edit) {
                app.views[index].flow = Some(Flow::new(page));
            }
            return;
        }
        if flow.scan && !flow.fields && !matches!(area.kind, Kind::Check(_)) {
            if !flow.original.as_ref().and_then(|v| v.upgrade()).is_some_and(|v| std::sync::Arc::ptr_eq(&doc.bytes, &v)) {
                app.notify_tr("Page changed. Cancel and rescan before replacing source text.");
                return;
            }
            let Some(bounds) = flow.layout.grid.as_ref().map(|g| g.bounds).or_else(|| flow.layout.preview.first().map(|v| v.bounds)) else { return };
            let rect = user_rect(info, bounds);
            let layer = match book::scan_layer(&flow.layout, info, rect) {
                Ok(v) => v,
                Err(e) => {
                    app.notify_error(e);
                    return;
                }
            };
            let edit =
                Edit::ReplaceScanText { page, rect, paper: flow.layout.colors.0, ink: flow.layout.colors.1, grid: flow.layout.grid.is_some(), layer };
            if app.apply_edit(edit) {
                app.views[index].flow = Some(Flow::new(page));
            }
            return;
        }
        let mut edits = Vec::new();
        let mut number = doc.form.len();
        let names: std::collections::HashSet<_> = doc.form.iter().map(|f| f.name.as_str()).collect();
        let mut next_name = || loop {
            number = number.saturating_add(1);
            let key = format!("DreamFlow_{page}_{number}");
            if !names.contains(key.as_str()) {
                break key;
            }
        };
        if let Kind::Check(on) = area.kind {
            let name = next_name();
            edits.push(Edit::AddField { page, rect: user_rect(info, area.bounds), kind: NewField::CheckBox, name: Some(name.clone()) });
            edits.push(Edit::SetFieldValue { name, value: FieldValue::Check(!on) });
        } else {
            let table = flow.layout.grid.is_some();
            for item in &flow.layout.preview {
                let name = next_name();
                let rect = user_rect(info, item.bounds);
                let (paper, ink) = if table { ([255; 3], [0; 3]) } else { flow.layout.colors };
                let look = FieldLook {
                    border: table.then_some([0.15; 3]),
                    fill: Some(paper.map(|c| f64::from(c) / 255.)),
                    width: if table { 0.6 } else { 0. },
                    style: BorderStyle::Solid,
                    text: ink.map(|c| f64::from(c) / 255.),
                    font: flow.layout.font,
                };
                edits.push(Edit::AddField { page, rect, kind: NewField::Text { multiline: item.multi }, name: Some(name.clone()) });
                edits.push(Edit::SetFieldProps {
                    name: name.clone(),
                    props: Box::new(FieldProps { look: Some(look), font_size: Some(item.size), ..Default::default() }),
                });
                edits.push(Edit::SetFieldValue { name, value: FieldValue::Text(item.text.clone()) });
            }
        }
        if edits.is_empty() {
            return;
        }
        let edit = Edit::Batch { label: "DreamFlow".into(), edits };
        if app.apply_edit(edit)
            && let Some(f) = app.views[index].flow.as_mut()
        {
            f.selected = None;
            f.original = app.session.get(id).map(|d| std::sync::Arc::downgrade(&d.bytes));
            f.caret = None;
            if let Some(result) = &mut f.result {
                result.native.clear();
            }
            f.layout = Layout::default();
            f.draft.clear();
        }
    }
}
