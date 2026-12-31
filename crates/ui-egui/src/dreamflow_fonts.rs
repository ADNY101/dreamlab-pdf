//! Local font catalog. Only standalone TrueType faces permitting editable
//! embedding can enter a saved PDF. Paths never enter document metadata.
use super::{Bounds, PageInfo, ResultPage, hit};
use std::sync::OnceLock;
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Match {
    pub id: usize,
    pub size: f32,
    pub family: usize,
    pub bold: bool,
    pub italic: bool,
}
struct Face {
    widths: Vec<i32>,
    bbox: [i32; 4],
    ascent: i32,
    descent: i32,
    cap: i32,
    angle: f32,
    name: String,
    post: String,
    path: std::path::PathBuf,
    index: u32,
    glyphs: Vec<[f32; 5]>,
    family: usize,
    bold: bool,
    italic: bool,
}
static FACES: OnceLock<Vec<Face>> = OnceLock::new();
#[cfg(windows)]
fn profile(data: &[u8], path: &std::path::Path, index: u32) -> Option<Face> {
    use skrifa::{
        FontRef, MetadataProvider,
        instance::{LocationRef, Size},
        string::StringId,
    };
    let font = FontRef::from_index(data, index).ok()?;
    use skrifa::raw::TableProvider;
    // Embedding a complete face also honors the no-subsetting bit.
    if index != 0
        || !data.starts_with(&[0, 1, 0, 0])
        || font.glyf().is_err()
        || font.fvar().is_ok()
        || !matches!(font.os2().ok()?.fs_type() & !0x100, 0 | 8)
    {
        return None;
    }
    let read = |key| font.localized_strings(key).english_or_first().map(|s| s.to_string());
    let name = read(StringId::FULL_NAME)?;
    let post = read(StringId::POSTSCRIPT_NAME).unwrap_or_default();
    if post.is_empty() || post.len() > 100 || !post.bytes().all(|b| b.is_ascii_alphanumeric() || b"-_.".contains(&b)) {
        return None;
    }
    if name.len() > 100 || name.chars().any(char::is_control) {
        return None;
    }
    let low = name.to_ascii_lowercase();
    if ["symbol", "wingding", "dingbat", "webding", "emoji", "icon", "dingbats", "barcode", "marlett", "adobe"].iter().any(|s| low.contains(s)) {
        return None;
    }
    let attr = font.attributes();
    let size = Size::new(1.);
    let metrics = font.metrics(size, LocationRef::default());
    let glyphs = font.glyph_metrics(size, LocationRef::default());
    let cmap = font.charmap();
    let mut widths = vec![0; 256];
    for c in (' '..='~').chain('\u{a0}'..='\u{ff}').chain("€‚ƒ„…†‡ˆ‰Š‹ŒŽ‘’“”•–—˜™š›œžŸ".chars()) {
        if let Some(code) = dreamlab_pdf_fonts::win_ansi_byte(c)
            && let Some(g) = cmap.map(c)
            && let Some(a) = glyphs.advance_width(g)
        {
            widths[code as usize] = (a * 1000.).round() as i32;
        }
    }
    let bbox = metrics.bounds?;
    let mut boxes = Vec::with_capacity(95);
    for c in ' '..='~' {
        let g = cmap.map(c)?;
        let advance = glyphs.advance_width(g)?;
        let b = glyphs.bounds(g);
        boxes.push(b.map_or([advance, 0., 0., advance, 0.], |r| [advance, r.x_min, r.y_min, r.x_max, r.y_max]));
    }
    if boxes.get(33)?[4] < 0.35 {
        return None;
    }
    let family = if metrics.is_monospace {
        2
    } else if [
        "times",
        "georgia",
        "garamond",
        "cambria",
        "baskerville",
        "serif",
        "palatino",
        "bookman",
        "antiqua",
        "constantia",
        "rockwell",
        "century schoolbook",
        "bodoni",
        "sylfaen",
    ]
    .iter()
    .any(|f| low.contains(f))
    {
        1
    } else {
        0
    };
    Some(Face {
        widths,
        bbox: [bbox.x_min, bbox.y_min, bbox.x_max, bbox.y_max].map(|v| (v * 1000.).round() as i32),
        ascent: (metrics.ascent * 1000.).round() as i32,
        descent: (metrics.descent * 1000.).round() as i32,
        cap: (metrics.cap_height.unwrap_or(0.7) * 1000.).round() as i32,
        angle: metrics.italic_angle,
        name,
        post,
        path: path.to_owned(),
        index,
        glyphs: boxes,
        family,
        bold: attr.weight.value() >= 600.,
        italic: attr.style != skrifa::attribute::Style::Normal,
    })
}
#[cfg(windows)]
fn catalog() -> Vec<Face> {
    use std::path::PathBuf;
    if std::env::var_os("DREAMLAB_PDF_SYSTEM_FONTS").is_some_and(|v| v == "0") {
        return vec![];
    }
    let mut out = Vec::new();
    let mut budget = 512u64 << 20;
    for (var, sub) in [("WINDIR", "Fonts"), ("LOCALAPPDATA", r"Microsoft\Windows\Fonts")] {
        let Some(root) = std::env::var_os(var) else { continue };
        let dir = PathBuf::from(root).join(sub);
        let Ok(iter) = std::fs::read_dir(dir) else { continue };
        let mut paths: Vec<_> = iter.flatten().take(4096).map(|e| e.path()).collect();
        paths.sort();
        for path in paths {
            if !path.extension().and_then(|s| s.to_str()).is_some_and(|s| matches!(s.to_ascii_lowercase().as_str(), "ttf" | "otf" | "ttc")) {
                continue;
            }
            let Ok(meta) = path.symlink_metadata() else { continue };
            if !meta.is_file() || meta.len() > budget.min(12 << 20) || out.len() >= 1024 {
                continue;
            }
            budget -= meta.len();
            let Ok(data) = std::fs::read(&path) else { continue };
            for index in 0..if data.starts_with(b"ttcf") { 16 } else { 1 } {
                if let Some(face) = profile(&data, &path, index) {
                    out.push(face);
                }
            }
        }
    }
    out.sort_by(|a, b| a.name.cmp(&b.name));
    out.dedup_by(|a, b| a.name == b.name);
    out
}
#[cfg(not(windows))]
fn catalog() -> Vec<Face> {
    Vec::new()
}
pub(super) fn load() {
    FACES.get_or_init(catalog);
}
fn faces() -> &'static [Face] {
    FACES.get().map_or(&[], Vec::as_slice)
}
fn normal(s: &str) -> String {
    s.rsplit('+').next().unwrap_or_default().chars().filter(char::is_ascii_alphanumeric).map(|c| c.to_ascii_lowercase()).collect()
}
impl Face {
    fn selection(&self, id: usize, size: f32) -> Match {
        Match { id, size, family: self.family, bold: self.bold, italic: self.italic }
    }
    fn measure(&self, text: &str) -> Option<(f32, f32)> {
        let (mut x, mut l, mut t, mut r, mut b) = (0f32, 100f32, 100f32, -100f32, -100f32);
        for c in text.bytes() {
            let &[a, x0, y0, x1, y1] = self.glyphs.get(c.checked_sub(32)? as usize)?;
            l = l.min(x + x0);
            r = r.max(x + x1);
            t = t.min(y0);
            b = b.max(y1);
            x += a;
        }
        (r > l && b > t).then_some((r - l, b - t))
    }
}
pub(super) fn named(name: &str, size: f32) -> Option<Match> {
    let key = normal(name);
    if key.is_empty() {
        return None;
    }
    faces().iter().enumerate().find(|(_, v)| normal(&v.post) == key || normal(&v.name) == key).map(|(i, v)| v.selection(i, size))
}
pub(super) fn estimate(result: &ResultPage, area: Bounds, p: &PageInfo, nominal: f32, bold: bool, italic: bool) -> Option<Match> {
    let mut words = Vec::new();
    for word in &result.samples {
        let [l, t, r, b] = word.rect;
        if hit(area, (l + r) * 0.5, (t + b) * 0.5) && (3..=28).contains(&word.text.len()) && word.text.bytes().all(|c| c.is_ascii_graphic()) {
            words.push((word.text.as_str(), (r - l) * p.width, (b - t) * p.height));
            if words.len() >= 10 {
                break;
            }
        }
    }
    if words.is_empty() {
        return None;
    }
    let mut best = None;
    let mut limit = 0.13;
    for (i, face) in faces().iter().enumerate() {
        let mut pairs = [(0f32, 0f32); 10];
        let mut total = 0.;
        let mut count = 0;
        for ((word, w, h), pair) in words.iter().zip(&mut pairs) {
            if let Some((dx, dy)) = face.measure(word) {
                *pair = (w / dx, h / dy);
                total += pair.0;
                count += 1;
            }
        }
        if count != words.len() {
            continue;
        }
        let size = total / count as f32;
        if !(5.0..=72.).contains(&size) || !(0.74..1.26).contains(&(size / nominal)) {
            continue;
        }
        let mut cost = pairs.iter().take(count).map(|(x, y)| (x / size - 1.).abs() + 0.55 * (y / size - 1.).abs()).sum::<f32>() / count as f32;
        cost += (size / nominal - 1.).abs() * 0.16;
        if face.bold != bold {
            cost += 0.065
        }
        if face.italic != italic {
            cost += 0.06
        }
        if cost < limit {
            limit = cost;
            best = Some(face.selection(i, (size * 2.).round() / 2.));
        }
    }
    best
}
pub(super) fn label(id: usize) -> &'static str {
    faces().get(id).map_or("", |f| &f.name)
}
pub(super) fn resource(id: usize) -> String {
    format!("DL{}", faces().get(id).map_or("", |f| f.post.as_str()))
}
pub(super) fn width(id: usize, text: &str, size: f64) -> Option<f64> {
    let face = faces().get(id)?;
    let mut total = 0.;
    for c in text.chars() {
        let code = dreamlab_pdf_fonts::win_ansi_byte(if c == '\t' { ' ' } else { c })?;
        let w = face.widths[code as usize];
        if w <= 0 {
            return None;
        }
        total += f64::from(w);
    }
    Some(total * size / 1000.)
}
pub(super) fn serialize<S: serde::Serializer>(id: &Option<usize>, s: S) -> Result<S::Ok, S::Error> {
    use serde::Serialize;
    id.and_then(|i| faces().get(i)).map(|f| &f.post).serialize(s)
}
pub(super) fn deserialize<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Option<usize>, D::Error> {
    use serde::Deserialize;
    let name = String::deserialize(d)?;
    faces().iter().position(|f| f.post == name).map(Some).ok_or_else(|| serde::de::Error::custom("Local font unavailable"))
}
pub(super) fn embedded(id: usize, base: usize) -> Option<(String, String, Vec<u8>)> {
    let face = faces().get(id)?;
    let meta = face.path.symlink_metadata().ok()?;
    if !meta.is_file() || meta.len() > 12 << 20 {
        return None;
    }
    let data = std::fs::read(&face.path).ok()?;
    #[cfg(windows)]
    {
        let fresh = profile(&data, &face.path, 0)?;
        if fresh.post != face.post || fresh.widths != face.widths {
            return None;
        }
    }
    let name = &face.post;
    let widths = face.widths[32..].iter().map(i32::to_string).collect::<Vec<_>>().join(" ");
    let font = format!(
        "<< /Type /Font /Subtype /TrueType /BaseFont /{name} /Encoding /WinAnsiEncoding /FirstChar 32 /LastChar 255 /Widths [{widths}] /FontDescriptor {} 0 R >>",
        base + 1
    );
    let flags = 32
        + if face.italic { 64 } else { 0 }
        + match face.family {
            1 => 2,
            2 => 1,
            _ => 0,
        };
    let [l, b, r, t] = face.bbox;
    let desc = format!(
        "<< /Type /FontDescriptor /FontName /{name} /Flags {flags} /FontBBox [{l} {b} {r} {t}] /ItalicAngle {:.2} /Ascent {} /Descent {} /CapHeight {} /StemV {} /FontFile2 {} 0 R >>",
        face.angle,
        face.ascent,
        face.descent,
        face.cap,
        if face.bold { 120 } else { 80 },
        base + 2
    );
    Some((font, desc, data))
}
pub(super) fn picker(ui: &mut egui::Ui, chosen: &mut Option<usize>) -> Option<Match> {
    if faces().is_empty() {
        return None;
    }
    let mut picked = None;
    ui.horizontal_wrapped(|ui| {
        ui.small(tl!("Save font"));
        egui::ComboBox::from_id_salt("installed-face").width(145.).selected_text(chosen.map_or("PDF", label)).show_ui(ui, |ui| {
            ui.selectable_value(chosen, None, "PDF");
            let key = ui.id().with("search");
            let mut filter = ui.data_mut(|d| d.get_temp::<String>(key)).unwrap_or_default();
            ui.add(egui::TextEdit::singleline(&mut filter).desired_width(170.).hint_text(tl!("Find installed font")));
            let query = filter.to_lowercase();
            ui.data_mut(|d| d.insert_temp(key, filter));
            for (i, face) in faces().iter().enumerate() {
                if (query.is_empty() || face.name.to_lowercase().contains(&query)) && ui.selectable_value(chosen, Some(i), &face.name).clicked() {
                    picked = Some(face.selection(i, 0.));
                }
            }
        });
    });
    picked
}
pub(super) fn preview(ctx: &egui::Context, id: usize, size: f32) -> Option<egui::FontId> {
    use egui::epaint::text::{FontInsert, FontPriority, InsertFontFamily};
    let face = faces().get(id)?;
    let name = format!("DreamFlowLocal{id}");
    let family = egui::FontFamily::Name(name.clone().into());
    if ctx.fonts(|f| f.definitions().families.contains_key(&family)) {
        return Some(egui::FontId::new(size, family));
    }
    let key = egui::Id::new("flow-font-budget");
    let used = ctx.data_mut(|d| d.get_temp::<usize>(key)).unwrap_or_default();
    let len = face.path.symlink_metadata().ok()?.len() as usize;
    if len > 12 << 20 || used.saturating_add(len) > 48 << 20 {
        return None;
    }
    let mut data = egui::FontData::from_owned(std::fs::read(&face.path).ok()?);
    data.index = face.index;
    ctx.add_font(FontInsert::new(&name, data, vec![InsertFontFamily { family, priority: FontPriority::Highest }]));
    ctx.data_mut(|d| d.insert_temp(key, used + len));
    ctx.request_repaint();
    None
}
