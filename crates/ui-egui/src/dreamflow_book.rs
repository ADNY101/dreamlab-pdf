//! Offline, editable reconstruction. The original PDF is never modified.
//! Generated pages contain ordinary PDF text, vector rules and cropped image regions.
//! Only reopen the layout if its complete regenerated PDF matches the current bytes.
use super::{Bounds, FieldFont, Grid, Kind, Layout, PageInfo, paragraph, widgets};
use dreamlab_pdf_fonts::{helvetica_width, literal, win_ansi, win_ansi_byte, wrap_with};
use dreamlab_pdf_render::{PageRenderer, RenderRequest};
use serde::{Deserialize, Serialize};
use std::{
    io::Write,
    sync::{
        Arc,
        mpsc::{self, Receiver},
    },
};

type Res<T> = Result<T, String>;
#[path = "dreamflow_scan.rs"]
mod scan;
const FACES: [&str; 12] = [
    "Helvetica",
    "Helvetica-Bold",
    "Helvetica-Oblique",
    "Helvetica-BoldOblique",
    "Times-Roman",
    "Times-Bold",
    "Times-Italic",
    "Times-BoldItalic",
    "Courier",
    "Courier-Bold",
    "Courier-Oblique",
    "Courier-BoldOblique",
];
const FAMILIES: [&str; 3] = ["Helvetica", "Times", "Courier"];
const LIMIT: usize = 32 * 1024 * 1024;
#[derive(Clone, Serialize, Deserialize, PartialEq)]
struct Book {
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    scans: Vec<scan::Scan>,
    #[serde(skip)]
    baseline: Arc<Vec<Block>>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    keep_positions: bool,
    w: f32,
    h: f32,
    margin: f32,
    blocks: Vec<Block>,
}
#[derive(Clone, Serialize, Deserialize, PartialEq)]
struct Block {
    style: Style,
    body: Body,
}
#[derive(Clone, Copy, Serialize, Deserialize, PartialEq)]
struct Style {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    anchor: Option<(usize, Bounds)>,
    #[serde(default, skip_serializing_if = "Option::is_none", with = "super::local")]
    local: Option<usize>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    lane: Option<Lane>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    source_face: bool,
    family: usize,
    bold: bool,
    italic: bool,
    size: f32,
    align: usize,
    leading: f32,
}
impl Default for Style {
    fn default() -> Self {
        Self { anchor: None, local: None, lane: None, source_face: false, family: 0, bold: false, italic: false, size: 11., align: 0, leading: 1.3 }
    }
}
#[derive(Clone, Serialize, Deserialize, PartialEq)]
enum Body {
    Text(String),
    Check(bool, String),
    Table(Table),
    Break,
    Picture {
        w: usize,
        h: usize,
        points: f32,
        #[serde(skip)]
        rgb: Arc<Vec<u8>>,
    },
}
#[derive(Clone, Serialize, Deserialize, PartialEq)]
struct Table {
    rows: Vec<Vec<Cell>>,
    weights: Vec<f32>,
    header: bool,
    lines: bool,
}
#[derive(Default, Clone, Serialize, Deserialize, PartialEq)]
struct Cell {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    source: Option<Bounds>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    above: bool,
    text: String,
    joined: bool,
}
impl Table {
    fn from_rows(rows: Vec<Vec<String>>, weights: Vec<f32>) -> Self {
        Self {
            rows: rows.into_iter().map(|r| r.into_iter().map(|text| Cell { text, ..Default::default() }).collect()).collect(),
            weights,
            header: true,
            lines: true,
        }
    }
    fn spans(&self, row: usize) -> Vec<(usize, usize)> {
        let Some(r) = self.rows.get(row) else { return Vec::new() };
        let mut starts: Vec<_> = r.iter().enumerate().filter_map(|(i, c)| (!c.joined).then_some(i)).collect();
        starts.push(r.len());
        starts.windows(2).filter_map(|p| Some((*p.first()?, *p.get(1)?))).collect()
    }
    fn down(&self, i: usize, j: usize) -> usize {
        self.rows.iter().skip(i + 1).take_while(|r| r.get(j).is_some_and(|c| c.above)).count() + 1
    }
    fn merge_below(&mut self, i: usize, j: usize) {
        let next = i + self.down(i, j);
        let Some(c) = self.rows.get_mut(next).and_then(|r| r.get_mut(j)) else { return };
        c.above = true;
        let extra = std::mem::take(&mut c.text);
        if let Some(first) = self.rows.get_mut(i).and_then(|r| r.get_mut(j))
            && !extra.is_empty()
        {
            if !first.text.is_empty() {
                first.text.push(' ');
            }
            first.text.push_str(&extra);
        }
    }
}
fn valid_size(n: f32) -> bool {
    (144.0..=1800.).contains(&n)
}
impl Book {
    fn check(&self) -> Res<()> {
        if !valid_size(self.w)
            || !valid_size(self.h)
            || !(8.0..=self.w.min(self.h) * 0.3).contains(&self.margin)
            || self.blocks.is_empty()
            || self.blocks.len() > 1800
        {
            return Err("Unsupported page size or block count.".into());
        }
        let mut chars = 0usize;
        let mut pictures = 0usize;
        for block in &self.blocks {
            let s = block.style;
            if s.anchor.is_some_and(|(page, b)| page >= 120 || b.iter().any(|v| !(0.0..=1.).contains(v)) || b[2] < b[0] || b[3] < b[1]) {
                return Err("Invalid source position.".into());
            }
            if s.lane.is_some_and(|l| l.index >= 3 || !(0.0..=0.85).contains(&l.left) || !(0.15..=1.).contains(&l.width) || l.left + l.width > 1.001)
            {
                return Err("Invalid column dimensions.".into());
            }
            if s.family > 2 || s.align > 2 || !(5.0..=72.).contains(&s.size) || !(1.05..=2.).contains(&s.leading) {
                return Err("Invalid text style.".into());
            }
            let mut test = |v: &str| -> Res<()> {
                chars = chars.saturating_add(v.len());
                if chars > 650_000 || v.len() > 50000 {
                    return Err("Split this document into smaller sections.".into());
                }
                if (!self.keep_positions || self.scans.is_empty())
                    && let Some(c) = v.chars().find(|c| !matches!(c, '\n' | '\r' | '\t') && win_ansi_byte(*c).is_none())
                {
                    return Err(format!("The selected PDF fonts cannot print ‘{c}’. Replace this character to continue."));
                }
                Ok(())
            };
            match &block.body {
                Body::Text(v) | Body::Check(_, v) => test(v)?,
                Body::Break => (),
                Body::Picture { w, h, points, .. } => {
                    if !(1..=1800).contains(w) || !(1..=1800).contains(h) || !(1.0..=1800.).contains(points) {
                        return Err("Invalid picture size.".into());
                    }
                    pictures += w * h * 3;
                    if pictures > LIMIT {
                        return Err("Image budget reached. Rebuild in smaller sections.".into());
                    }
                }
                Body::Table(t) => {
                    if t.rows.is_empty()
                        || t.rows.len() > 500
                        || t.weights.is_empty()
                        || t.weights.len() > 32
                        || t.weights.iter().any(|w| !(0.05..=1000.).contains(w))
                    {
                        return Err("Use up to 500 rows and 32 columns.".into());
                    }
                    for (i, r) in t.rows.iter().enumerate() {
                        if r.len() != t.weights.len() || r.first().is_none_or(|c| c.joined) {
                            return Err("Invalid table layout.".into());
                        }
                        for (j, c) in r.iter().enumerate() {
                            if c.above
                                && (i == 0 || (i == 1 && t.header) || c.joined || !t.spans(i).iter().any(|v| v.0 == j && t.spans(i - 1).contains(v)))
                            {
                                return Err("Split the vertical merge before changing this row.".into());
                            }
                            if (c.above || c.joined) && !c.text.is_empty() {
                                return Err("Split the merged cell before editing it.".into());
                            }
                            test(&c.text)?;
                        }
                    }
                }
            }
        }
        Ok(())
    }
}
impl Style {
    fn font(self) -> usize {
        self.family * 4 + usize::from(self.bold) + 2 * usize::from(self.italic)
    }
    fn width(self, text: &str, size: f64) -> f64 {
        if let Some(w) = self.local.and_then(|i| super::local::width(i, text, size)) {
            return w;
        }
        if self.family == 2 {
            return text.chars().count() as f64 * size * 0.6;
        }
        let mut width = 0.;
        for c in text.chars() {
            let u = match (self.family, c) {
                (1, 'i' | 'l' | 't' | 'j') => 0.278,
                (1, 'm') => 0.778,
                (1, 'a' | 'e' | 'c' | 'z') => 0.444,
                (1, 's') => 0.389,
                (1, ' ') => 0.25,
                (1, '0'..='9') => 0.5,
                (1, 'a'..='z') => 0.5,
                (0, 'i' | 'l' | 'j') => 0.222,
                (0, 't' | 'f' | 'I' | ' ') => 0.278,
                (0, 's') => 0.5,
                (_, 'W') => 0.944,
                (_, 'M') => 0.86,
                (_, 'A'..='Z') => 0.70,
                (_, 'w') => 0.722,
                _ => helvetica_width(&c.to_string(), 1.),
            };
            width += u;
        }
        width * size * if self.bold { 1.085 } else { 1.018 }
    }
    fn wrap(self, text: &str, width: f32) -> Res<Vec<String>> {
        if width < self.size * 0.9 {
            return Err("Widen the column or reduce the font size.".into());
        }
        Ok(wrap_with(&text.replace('\t', "    "), self.size as f64, width as f64, |s, z| self.width(s, z)))
    }
}
fn pixels([l, t, r, b]: Bounds, w: usize, h: usize) -> [usize; 4] {
    [(l * w as f32) as usize, (t * h as f32) as usize, ((r * w as f32).ceil() as usize).min(w), ((b * h as f32).ceil() as usize).min(h)]
}
// Stroke coverage and the drift of ink across the top and bottom of each word
// complement the word-width fit. These are estimates and remain user-adjustable.
fn style(result: &super::ResultPage, p: &PageInfo, bounds: Bounds, rgba: &[u8], w: usize, h: usize) -> Style {
    let matched = Layout::matched(result, bounds, p);
    let family = match matched.font {
        FieldFont::Helvetica => 0,
        FieldFont::Times => 1,
        FieldFont::Courier => 2,
    };
    let mut densities = Vec::new();
    let mut slopes = Vec::new();
    for word in result.samples.iter().filter(|v| super::overlaps(v.rect, bounds)).take(40) {
        let [l, t, r, b] = pixels(word.rect, w, h);
        if b <= t + 5 || r <= l + 3 {
            continue;
        }
        let mut counts = [0usize; 2];
        let mut sums = [0usize; 2];
        for y in t..b {
            let k = usize::from(y >= (b + t) / 2);
            for x in l..r {
                if rgba.get((y * w + x) * 4 + 1).is_some_and(|v| *v < 140) {
                    counts[k] += 1;
                    sums[k] += x - l;
                }
            }
        }
        if counts.contains(&0) {
            continue;
        }
        densities.push((counts[0] + counts[1]) as f32 / ((b - t) * (r - l)) as f32);
        slopes.push((sums[0] as f32 / counts[0] as f32 - sums[1] as f32 / counts[1] as f32) / (b - t) as f32);
    }
    densities.sort_by(f32::total_cmp);
    slopes.sort_by(f32::total_cmp);
    let bold = densities.get(densities.len() / 2).is_some_and(|v| *v > 0.41);
    let italic = slopes.len() >= 3 && slopes.get(slopes.len() / 2).is_some_and(|v| *v > 0.092);
    Style { family, bold, italic, size: (matched.size as f32).clamp(6., 48.), ..Default::default() }
}
#[derive(Clone, Copy, Serialize, Deserialize, PartialEq)]
struct Lane {
    section: usize,
    index: usize,
    left: f32,
    width: f32,
}

// Detect a gutter through repeated runs, not the midpoint of the page.
// A small vertical tolerance absorbs baseline jitter from skewed scans.
fn columns(groups: &mut [(Bounds, Block)], page: usize) {
    let aligned = |a: Bounds, b: Bounds| {
        let tolerance = ((a[3] - a[1]).min(b[3] - b[1]) * 0.45).min(0.009);
        a[1] < b[3] + tolerance && b[1] < a[3] + tolerance
    };
    let mut headers = Vec::<(f32, usize)>::new();
    for (b, item) in groups.iter() {
        if !matches!(item.body, Body::Text(_)) || b[2] - b[0] < 0.095 {
            continue;
        }
        if let Some(h) = headers.iter_mut().find(|h| (h.0 - b[0]).abs() < 0.028) {
            h.1 += 1;
            h.0 += (b[0] - h.0) / h.1 as f32;
        } else {
            headers.push((b[0], 1));
        }
    }
    headers.sort_by(|a, b| b.1.cmp(&a.1));
    let mut splits = Vec::<f32>::new();
    for (x, _) in headers {
        if !(0.25..=0.80).contains(&x) || splits.iter().any(|s| (*s - x).abs() < 0.2) {
            continue;
        }
        let mut votes = 0;
        for (r, right) in groups.iter() {
            if (r[0] - x).abs() > 0.032 || !matches!(right.body, Body::Text(_)) || r[2] - r[0] < 0.085 {
                continue;
            }
            for (l, left) in groups.iter() {
                if !matches!(left.body, Body::Text(_))
                    || l[0] + 0.165 >= x
                    || l[2] > r[0] - 0.012
                    || l[2] < r[0] - 0.26
                    || l[2] - l[0] < 0.10
                    || !aligned(*l, *r)
                {
                    continue;
                }
                let multiline = |b: Bounds, item: &Block| b[3] - b[1] > 0.040 || item.body_chars() > 38;
                votes += if multiline(*l, left) && multiline(*r, right) { 2 } else { 1 };
                break;
            }
            if votes >= 2 {
                break;
            }
        }
        if votes >= 2 {
            splits.push(x);
            if splits.len() == 2 {
                break;
            }
        }
    }
    if splits.is_empty() {
        return;
    }
    splits.sort_by(f32::total_cmp);
    let lane = |b: Bounds| -> Option<usize> {
        if splits.iter().any(|x| b[0] < *x - 0.035 && b[2] > *x - 0.008) {
            return None;
        }
        Some(splits.iter().filter(|x| b[0] >= **x - 0.035).count())
    };
    let mut dims = Vec::new();
    let mut left = 0.0;
    for x in &splits {
        let next = ((*x - 0.075) / 0.85).clamp(left + 0.17, 0.85);
        dims.push((left, (next - left - 0.035).max(0.15)));
        left = next;
    }
    dims.push((left, (1. - left).max(0.15)));
    let picture = |v: &Block| matches!(v.body, Body::Picture { .. });
    let mut section = page * 4096;
    let mut start = 0;
    while start < groups.len() {
        // A picture strip (a watermark, rule or scan noise) is not a heading.
        // Keep it with the section so it cannot interleave the columns.
        let count = groups[start..].iter().take_while(|(b, item)| picture(item) || lane(*b).is_some()).count();
        let slice = &mut groups[start..start + count];
        start += count + 1;
        if count < 2 {
            continue;
        }
        let mut end = count;
        let mut bottom = 0f32;
        for (i, (b, item)) in slice.iter().enumerate() {
            if picture(item) {
                continue;
            }
            // Isolate the complete footer, including multiple lines and page numbers.
            if bottom > 0. && b[1] > 0.85 && b[1] > bottom + 0.032 {
                end = i;
                break;
            }
            bottom = bottom.max(b[3]);
        }
        let slice = &mut slice[..end];
        let paired =
            |(b, item): &(Bounds, Block)| !picture(item) && slice.iter().any(|(a, other)| !picture(other) && lane(*a) != lane(*b) && aligned(*a, *b));
        let Some(mut first) = slice.iter().position(paired) else { continue };
        // Include a staggered column start, but leave a detached title alone.
        let mut top = slice[first].0[1];
        for i in (0..first).rev() {
            let (b, item) = &slice[i];
            if picture(item) {
                continue;
            }
            if top > b[3] + 0.027 {
                break;
            }
            first = i;
            top = b[1];
        }
        let segment = &mut slice[first..];
        for (b, item) in segment.iter_mut() {
            if picture(item) && lane(*b).is_none() {
                continue;
            }
            if let Some(index) = lane(*b) {
                let (left, width) = dims[index];
                item.style.lane = Some(Lane { section, index, left, width });
            }
        }
        // Stable within a lane. Full-width artwork is painted behind the text.
        segment.sort_by_key(|(_, item)| item.style.lane.map_or(3, |l| l.index));
        section += 1;
    }
}
impl Block {
    fn body_chars(&self) -> usize {
        if let Body::Text(v) = &self.body { v.len() } else { 0 }
    }
}
fn source_style(p: &PageInfo, b: Bounds, body: &Body, native: &[dreamlab_pdf_engine::TextLine]) -> Option<Style> {
    let Body::Text(text) = body else { return None };
    let normalize = |v: &str| v.chars().filter(|c| !c.is_whitespace()).collect::<String>().to_lowercase();
    let mut expected = String::new();
    let mut face = None;
    for line in native.iter().take(4000) {
        if line.invisible || !line.decodable {
            continue;
        }
        let [l, t, r, d] = line.rect;
        let [x, y] = p.user_to_view(((l + r) * 0.5) as f32, ((t + d) * 0.5) as f32);
        if !super::hit(b, x / p.width, y / p.height) {
            continue;
        }
        let id = FACES.iter().position(|name| *name == line.base_font)?;
        if !(5.0..=72.).contains(&line.size) || face.is_some_and(|f| f != (id, line.size)) {
            return None;
        }
        face = Some((id, line.size));
        expected.push_str(&line.text);
        if expected.len() > 50000 {
            return None;
        }
    }
    let (id, size) = face?;
    if normalize(&expected) != normalize(text) {
        return None;
    }
    Some(Style { family: id / 4, bold: id & 1 != 0, italic: id & 2 != 0, size: size as f32, source_face: true, ..Default::default() })
}
// Compare ink on the actual scan with the same word drawn by each PDF face.
// A visual match never establishes the identity of the original font file.
fn ink_sample(rgba: &[u8], stride: usize, [l, t, r, b]: [usize; 4]) -> Option<(Vec<f32>, f32, f32)> {
    let (mut x0, mut y0, mut x1, mut y1) = (r, b, 0, 0);
    let pixel = |x, y| rgba.get((y * stride + x) * 4 + 1).copied().unwrap_or(255);
    for y in t..b {
        for x in l..r {
            if pixel(x, y) < 150 {
                x0 = x0.min(x);
                x1 = x1.max(x + 1);
                y0 = y0.min(y);
                y1 = y1.max(y + 1);
            }
        }
    }
    if x1 <= x0 + 6 || y1 <= y0 + 6 {
        return None;
    }
    let (dx, dy) = (x1 - x0, y1 - y0);
    let mut bins = vec![0f32; 64 * 16];
    for y in 0..32 {
        for x in 0..128 {
            let ink = 255 - pixel(x0 + (2 * x + 1) * dx / 256, y0 + (2 * y + 1) * dy / 64);
            if let Some(bin) = bins.get_mut(y / 2 * 64 + x / 2) {
                *bin += ink as f32 / 1020.;
            }
        }
    }
    Some((bins, dx as f32 / dy as f32, dx as f32))
}
fn visual_face(word: &super::ScanWord, rgba: &[u8], w: usize, h: usize) -> Option<(usize, f32)> {
    let (reference, aspect, pixels_w) = ink_sample(rgba, w, pixels(word.rect, w, h))?;
    let mut sheet = Book { scans: vec![], baseline: Arc::default(), keep_positions: false, w: 350., h: 520., margin: 12., blocks: Vec::new() };
    for id in 0..12 {
        sheet.blocks.push(Block {
            style: Style { family: id / 4, bold: id & 1 != 0, italic: id & 2 != 0, size: 21., ..Default::default() },
            body: Body::Text(word.text.clone()),
        });
    }
    let pages = paginate(&sheet).ok()?;
    let mut renderer = PageRenderer::new(Arc::new(pdf(&sheet, &pages).ok()?), Default::default());
    let image = renderer.render(RenderRequest { page: 0, scale: 1.5, ..Default::default() });
    if image.error.is_some() || pages.targets.len() != 12 {
        return None;
    }
    let mut scores = Vec::new();
    for target in pages.targets {
        let [l, t, _, b] = target.rect;
        let (mask, ratio, sample_w) =
            ink_sample(&image.rgba, image.width as usize, [(l * 1.5) as usize, (t * 1.5) as usize, image.width as usize, ((b + 1.) * 1.5) as usize])?;
        let diff = reference.iter().zip(mask).map(|(a, b)| (a - b).abs()).sum::<f32>() / 1024.;
        scores.push((diff + 0.28 * (ratio / aspect).ln().abs(), target.block, pixels_w * 31.5 / sample_w));
    }
    scores.sort_by(|a, b| a.0.total_cmp(&b.0));
    let (best, id, em_pixels) = *scores.first()?;
    (best < 0.235 && scores.get(1)?.0 - best > 0.008).then_some((id, em_pixels))
}
// Native text is in PDF paint order. Recover its displayed coordinates,
// retain OCR for image-only material, and never promote a hidden search layer.
fn reconcile_text(result: &mut super::ResultPage, p: &PageInfo, native: &[dreamlab_pdf_engine::TextLine], rgba: &[u8], w: usize, h: usize) {
    use super::Region;
    let inside = |a: Bounds, b: Bounds| super::hit(a, (b[0] + b[2]) * 0.5, (b[1] + b[3]) * 0.5);
    let same_row = |a: Bounds, b: Bounds| a[3].min(b[3]) - a[1].max(b[1]) >= 0.5 * (a[3] - a[1]).min(b[3] - b[1]);
    let duplicate = |a: Bounds, b: Bounds| same_row(a, b) && a[2].min(b[2]) - a[0].max(b[0]) >= 0.75 * (a[2] - a[0]).max(b[2] - b[0]);
    let mut lines = Vec::<super::Region>::new();
    for line in native.iter().take(4000) {
        if line.invisible || !line.decodable || line.text.trim().is_empty() || line.text.len() > 50000 || line.text.chars().any(|c| c.is_control()) {
            continue;
        }
        let [l, b, r, t] = line.rect;
        let [x, y] = p.user_to_view(l as f32, t as f32);
        let [u, v] = p.user_to_view(r as f32, b as f32);
        let bounds = [x.min(u) / p.width, y.min(v) / p.height, x.max(u) / p.width, y.max(v) / p.height];
        if !bounds.iter().all(|v| (0.0..=1.0).contains(v)) {
            continue;
        }
        let [left, top, right, bottom] = pixels(bounds, w, h);
        if right <= left || bottom <= top || bottom - top > h / 4 {
            continue;
        }
        // Ignore clipped or painted-over runs with no remaining glyph contrast.
        let mut lo = [u8::MAX; 3];
        let mut hi = [0; 3];
        for yy in (top..bottom).step_by(((bottom - top) / 40).max(1)) {
            for xx in (left..right).step_by(((right - left) / 128).max(1)) {
                let pos = (yy * w + xx) * 4;
                for c in 0..3 {
                    lo[c] = lo[c].min(rgba[pos + c]);
                    hi[c] = hi[c].max(rgba[pos + c]);
                }
            }
        }
        if (0..3).all(|c| hi[c] - lo[c] < 30) || lines.iter().any(|r| duplicate(r.bounds, bounds) && r.text == line.text) {
            continue;
        }
        lines.push(super::Region { bounds, kind: Kind::Text, text: line.text.clone() });
    }
    // A PDF text run may span an entire table row. Keep the individual OCR
    // cell values when assigning the run to a single cell would duplicate them.
    lines.retain(|line| {
        let [x, t, r, b] = line.bounds;
        let y = (t + b) * 0.5;
        result
            .regions
            .iter()
            .filter(|cell| {
                let [l, top, right, bottom] = cell.bounds;
                cell.kind == Kind::Cell && !cell.text.is_empty() && top <= y && y < bottom && right.min(r) - l.max(x) > (r - x) * 0.10
            })
            .take(2)
            .count()
            < 2
    });
    // Assign each run once. A word on a shared border belongs to the smallest
    // containing cell, never to both neighboring cells or to an overlaid field.
    let owner = |b: Bounds| {
        result
            .regions
            .iter()
            .enumerate()
            .filter(|(_, r)| !matches!(r.kind, Kind::Check(_)) && inside(r.bounds, b))
            .min_by(|(_, a), (_, b)| {
                let size = |x: Bounds| (x[2] - x[0]) * (x[3] - x[1]);
                (a.kind != Kind::Cell).cmp(&(b.kind != Kind::Cell)).then_with(|| size(a.bounds).total_cmp(&size(b.bounds)))
            })
            .map(|(i, _)| i)
    };
    let mut parts = vec![Vec::<Region>::new(); result.regions.len()];
    let mut native_present = vec![false; parts.len()];
    let mut extra = Vec::new();
    for line in &lines {
        if let Some(i) = owner(line.bounds) {
            parts[i].push(line.clone());
            native_present[i] = true;
        } else {
            extra.push(line.clone())
        }
    }
    let mut covered = vec![false; parts.len()];
    for word in result.samples.iter().take(8000) {
        let b = word.rect.map(|v| v.clamp(0., 1.));
        if word.text.trim().is_empty() || b[0] >= b[2] || b[1] >= b[3] {
            continue;
        }
        let Some(i) = owner(b) else {
            continue;
        };
        if lines.iter().any(|line| inside(line.bounds, b) && same_row(line.bounds, b)) {
            covered[i] = true;
            continue;
        }
        if !parts[i].iter().rev().take(24).any(|r| r.text == word.text && duplicate(r.bounds, b)) {
            parts[i].push(Region { bounds: b, kind: Kind::Text, text: word.text.clone() });
        }
    }
    for (i, area) in result.regions.iter_mut().enumerate() {
        if matches!(area.kind, Kind::Check(_)) {
            continue;
        }
        let fragments = &mut parts[i];
        if fragments.is_empty() {
            if covered[i] {
                area.text.clear();
            }
            continue;
        }
        // samples is capped by the analyzer. Never replace a complete line
        // with a shorter partial sample just because a page was very dense.
        if result.samples.len() >= 8000
            && !covered[i]
            && !native_present[i]
            && fragments.iter().map(|r| r.text.len() + 1).sum::<usize>() < area.text.len()
        {
            continue;
        }
        fragments.sort_by(|a, b| a.bounds[1].total_cmp(&b.bounds[1]));
        let mut rows = Vec::<Region>::new();
        let mut rest = fragments.as_mut_slice();
        while let Some(first) = rest.first() {
            let start = first.bounds;
            let n = rest.iter().take_while(|r| same_row(start, r.bounds)).count().max(1);
            let (row, tail) = rest.split_at_mut(n);
            rest = tail;
            row.sort_by(|a, b| a.bounds[0].total_cmp(&b.bounds[0]));
            let mut line = row[0].clone();
            for next in &row[1..] {
                if !line.text.ends_with(char::is_whitespace) && !next.text.starts_with(char::is_whitespace) {
                    line.text.push(' ');
                }
                line.text.push_str(&next.text);
                line.bounds = super::union(line.bounds, next.bounds);
            }
            rows.push(line);
        }
        if area.kind == Kind::Cell {
            area.text = rows.into_iter().map(|r| r.text).collect::<Vec<_>>().join("\n");
        } else {
            if native_present[i] || covered[i] || rows.len() > 1 {
                area.bounds = rows[0].bounds;
            }
            area.text = rows[0].text.clone();
            extra.extend(rows.into_iter().skip(1));
        }
    }
    result.regions.extend(extra);
    result.regions.retain(|r| r.kind != Kind::Text || !r.text.trim().is_empty());
}
fn page_blocks(
    p: &PageInfo,
    rgba: &[u8],
    w: usize,
    h: usize,
    scale: f32,
    page: usize,
    native: &[dreamlab_pdf_engine::TextLine],
    detail: Option<(&[u8], usize, usize)>,
) -> Res<Vec<Block>> {
    if !(8..=1800).contains(&w) || !(8..=1800).contains(&h) || rgba.len() != w * h * 4 {
        return Err("Cannot read this page at a safe resolution.".into());
    }
    let mut result = super::analyze_scan(rgba, w, h, scale, detail);
    reconcile_text(&mut result, p, native, rgba, w, h);
    if result.ocr_failed && !result.regions.iter().any(|r| !r.text.is_empty()) {
        return Err("Local OCR is unavailable. Check your Windows OCR language pack.".into());
    }
    let mut groups: Vec<(Bounds, Block)> = Vec::new();
    let mut comparisons = 0;
    let mut used = vec![false; result.regions.len()];
    let mut mask = vec![false; w * h];
    let mut mark = |bounds| {
        let [l, t, r, b] = pixels(bounds, w, h);
        for y in t.saturating_sub(2)..(b + 2).min(h) {
            if let Some(slice) = mask.get_mut(y * w + l.saturating_sub(2)..y * w + (r + 2).min(w)) {
                slice.fill(true)
            }
        }
    };
    let mut order: Vec<_> = result.regions.iter().enumerate().collect();
    order.sort_by_key(|(_, r)| match r.kind {
        Kind::Cell => 0,
        Kind::Check(_) => 1,
        _ => 2,
    });
    for (i, area) in order {
        if used.get(i) != Some(&false) {
            continue;
        }
        let mut bounds = area.bounds;
        let body = match area.kind {
            Kind::Cell => {
                if let Some(grid) = Grid::detect(&result, area, p) {
                    bounds = grid.bounds;
                    let mut table = Table::from_rows(grid.rows, grid.widths.iter().map(|v| (v * 100.).max(0.1)).collect());
                    let mut areas: Vec<_> = result
                        .regions
                        .iter()
                        .filter(|c| c.kind == Kind::Cell && super::hit(bounds, (c.bounds[0] + c.bounds[2]) * 0.5, (c.bounds[1] + c.bounds[3]) * 0.5))
                        .map(|c| c.bounds)
                        .collect();
                    areas.sort_by(|a, b| a[1].total_cmp(&b[1]).then(a[0].total_cmp(&b[0])));
                    if areas.len() == table.rows.len() * table.weights.len() {
                        for (cell, rect) in table.rows.iter_mut().flatten().zip(areas) {
                            cell.source = Some(rect);
                        }
                    }
                    Body::Table(table)
                } else if !area.text.is_empty() {
                    // Irregular grids still have useful text even when they
                    // cannot be represented as a rectangular table.
                    Body::Text(area.text.clone())
                } else {
                    continue;
                }
            }
            Kind::Check(on) => {
                let mut label = String::new();
                if let Some((j, r)) = result.regions.iter().enumerate().find(|(j, r)| {
                    r.kind == Kind::Text
                        && !r.text.is_empty()
                        && used.get(*j) == Some(&false)
                        && (0.0..22.).contains(&((r.bounds[0] - bounds[2]) * p.width))
                        && (r.bounds[1] - bounds[1]).abs() * p.height < 7.
                }) {
                    label = r.text.clone();
                    bounds = super::union(bounds, r.bounds);
                    if let Some(v) = used.get_mut(j) {
                        *v = true
                    }
                }
                Body::Check(on, label)
            }
            Kind::Text => {
                if area.text.is_empty() {
                    continue;
                }
                let (bb, text) = if native.iter().take(4000).any(|line| !line.invisible && line.decodable && line.text == area.text) {
                    (area.bounds, area.text.clone())
                } else {
                    let (bb, mut text) = paragraph(&result, area, p);
                    if bb != area.bounds {
                        let mut lines: Vec<_> = result
                            .regions
                            .iter()
                            .filter(|r| {
                                r.kind == Kind::Text && r.bounds[0] >= bb[0] && r.bounds[1] >= bb[1] && r.bounds[2] <= bb[2] && r.bounds[3] <= bb[3]
                            })
                            .collect();
                        lines.sort_by(|a, b| a.bounds[1].total_cmp(&b.bounds[1]));
                        let fragments: Vec<_> = lines.iter().map(|r| r.text.as_str()).collect();
                        if fragments.join(" ") == text {
                            text = fragments.join("\n");
                        }
                    }
                    (bb, text)
                };
                if result.regions.iter().enumerate().any(|(j, r)| used.get(j) == Some(&true) && super::overlaps(bb, r.bounds)) {
                    Body::Text(area.text.clone())
                } else {
                    bounds = bb;
                    Body::Text(text)
                }
            }
        };
        for (j, r) in result.regions.iter().enumerate() {
            if r.kind == area.kind
                && (i == j
                    || (bounds != area.bounds
                        && r.bounds[0] >= bounds[0]
                        && r.bounds[1] >= bounds[1]
                        && r.bounds[2] <= bounds[2]
                        && r.bounds[3] <= bounds[3]))
                && let Some(v) = used.get_mut(j)
            {
                *v = true
            }
        }
        mark(bounds);
        let mut style = source_style(p, bounds, &body, native).unwrap_or_else(|| style(&result, p, bounds, rgba, w, h));
        if !style.source_face
            && comparisons < 12
            && matches!(body, Body::Text(_) | Body::Check(..))
            && let Some(sample) = result
                .samples
                .iter()
                .filter(|v| super::overlaps(v.rect, bounds) && (4..=12).contains(&v.text.len()) && v.text.bytes().all(|c| c.is_ascii_alphabetic()))
                .max_by_key(|v| v.text.len())
        {
            comparisons += 1;
            if let Some((id, em_pixels)) = visual_face(sample, rgba, w, h) {
                let size = (em_pixels / scale * 2.).round() / 2.;
                if (5.0..=72.).contains(&size) && (0.80..1.25).contains(&(size / style.size)) {
                    style.size = size;
                }
                style.family = id / 4;
                style.bold = id & 1 != 0;
                style.italic = id & 2 != 0;
            }
        }
        if !style.source_face && groups.len() < 150 && matches!(body, Body::Text(_) | Body::Check(..)) {
            let native_match = native.iter().take(4000).find_map(|line| {
                if line.invisible || !line.decodable {
                    return None;
                }
                let [l, b, r, t] = line.rect;
                let [x, y] = p.user_to_view(((l + r) * 0.5) as f32, ((b + t) * 0.5) as f32);
                if !super::hit(bounds, x / p.width, y / p.height) || !(5.0..=72.).contains(&line.size) {
                    return None;
                }
                super::local::named(&line.base_font, line.size as f32)
            });
            if let Some(face) = native_match.or_else(|| super::local::estimate(&result, bounds, p, style.size, style.bold, style.italic)) {
                style.local = Some(face.id);
                if native_match.is_some() || comparisons >= 12 {
                    style.family = face.family;
                    style.size = face.size;
                    style.bold = face.bold;
                    style.italic = face.italic;
                }
            }
        }
        groups.push((bounds, Block { body, style }));
    }
    // Preserve unrecognised graphics as independent, movable RGB strips.
    let mut band = None;
    for y in 0..=h + 4 {
        let mut left = w;
        let mut right = 0;
        if y < h {
            for x in 0..w {
                let at = y * w + x;
                if !mask.get(at).copied().unwrap_or(true) && rgba.get(at * 4..at * 4 + 3).is_some_and(|rgb| rgb.iter().any(|v| *v < 175)) {
                    left = left.min(x);
                    right = x + 1;
                }
            }
        }
        if right > left + 1 {
            let (a, t, b, _) = band.unwrap_or((left, y, right, y));
            band = Some((a.min(left), t, b.max(right), y));
        }
        if let Some((l, t, r, b)) = band
            && y > b + 3
        {
            band = None;
            if b < t + 3 || r < l + 6 {
                continue;
            }
            let mut rgb = Vec::new();
            for yy in t..=b {
                for xx in l..r {
                    let pos = yy * w + xx;
                    if !mask.get(pos).copied().unwrap_or(true)
                        && let Some(c) = rgba.get(pos * 4..pos * 4 + 3)
                    {
                        rgb.extend(c)
                    } else {
                        rgb.extend([255u8; 3])
                    }
                }
            }
            groups.push((
                [l as f32 / w as f32, t as f32 / h as f32, r as f32 / w as f32, (b + 1) as f32 / h as f32],
                Block {
                    style: Style::default(),
                    body: Body::Picture { w: r - l, h: b - t + 1, points: ((r - l) as f32 / scale).clamp(1., 1800.), rgb: Arc::new(rgb) },
                },
            ));
        }
    }
    groups.sort_by(|(a, _), (b, _)| a[1].total_cmp(&b[1]).then(a[0].total_cmp(&b[0])));
    columns(&mut groups, page);
    Ok(groups
        .into_iter()
        .map(|(bounds, mut v)| {
            v.style.anchor = Some((page, bounds.map(|x| x.clamp(0., 1.))));
            v
        })
        .collect())
}

#[derive(Default)]
struct Pages {
    scans: Vec<scan::Scan>,
    fonts: std::collections::BTreeMap<String, usize>,
    cursor: usize,
    left: f32,
    width: f32,
    targets: Vec<Target>,
    w: f32,
    h: f32,
    m: f32,
    y: f32,
    list: Vec<Vec<u8>>,
    locations: Vec<usize>,
    lines: usize,
}
struct Target {
    page: usize,
    block: usize,
    cell: Option<(usize, usize)>,
    rect: Bounds,
}
impl Pages {
    fn size(&self, index: usize) -> (f32, f32) {
        self.scans.get(index).map(|s| (s.width, s.height)).unwrap_or((self.w, self.h))
    }
    fn target(&mut self, rect: Bounds, cell: Option<(usize, usize)>) {
        self.targets.push(Target { page: self.cursor, block: self.locations.len(), cell, rect });
    }
    fn next(&mut self) -> Res<()> {
        if self.cursor >= 499 {
            return Err("Output exceeds 500 pages. Split the document first.".into());
        }
        self.cursor += 1;
        if self.cursor >= self.list.len() {
            self.list.push(Vec::new());
        }
        self.y = self.m;
        Ok(())
    }
    fn room(&mut self, height: f32) -> Res<()> {
        if height > self.h - 2. * self.m + 0.01 {
            return Err("An item is taller than a page. Reduce the size or split the row.".into());
        }
        if self.y + height > self.h - self.m + 0.01 {
            self.next()?
        }
        Ok(())
    }
    fn draw(&mut self, s: String) {
        if let Some(page) = self.list.get_mut(self.cursor) {
            page.extend(s.as_bytes())
        }
    }
    fn text(&mut self, s: Style, x: f32, y: f32, width: f32, line: &str) -> Res<()> {
        self.lines += 1;
        if self.lines > 45000 {
            return Err("Too many lines for one document.".into());
        }
        let tw = s.width(line, s.size as f64) as f32;
        let x = x + ((width - tw).max(0.) * s.align as f32 / 2.);
        let key = if let Some(id) = s.local {
            if super::local::width(id, line, 1.).is_none() {
                return Err("This font lacks a character. Choose another font.".into());
            }
            let k = super::local::resource(id);
            self.fonts.insert(k.clone(), id);
            k
        } else {
            format!("F{}", s.font())
        };
        self.draw(format!("BT /{key} {:.2} Tf {:.3} {:.3} Td ", s.size, x, self.h - y - s.size));
        if let Some(page) = self.list.get_mut(self.cursor) {
            page.extend(literal(&win_ansi(line)));
            page.extend(b" Tj ET\n")
        }
        Ok(())
    }
    fn table(&mut self, t: &Table, style: Style) -> Res<usize> {
        let lh = style.size * style.leading;
        let total: f32 = t.weights.iter().sum();
        let mut heights = vec![lh + 8.; t.rows.len()];
        let mut rows = Vec::new();
        for (i, row) in t.rows.iter().enumerate() {
            let mut face = style;
            if i == 0 && t.header {
                face.bold = true
            }
            let mut x = self.left;
            let mut cells = Vec::new();
            for (j, end) in t.spans(i) {
                let width = self.width * t.weights.get(j..end).ok_or("Invalid span")?.iter().sum::<f32>() / total;
                let cell = row.get(j).ok_or("Invalid cell")?;
                if !cell.above {
                    let lines = face.wrap(&cell.text, width - 9.)?;
                    let end_row = i + t.down(i, j);
                    let slots = heights.get_mut(i..end_row).ok_or("Invalid row span")?;
                    let extra = (lines.len() as f32 * lh + 8. - slots.iter().sum::<f32>()).max(0.);
                    if let Some(last) = slots.last_mut() {
                        *last += extra;
                    }
                    cells.push((x, width, lines, j, end_row));
                }
                x += width;
            }
            rows.push((face, cells));
        }
        let draw = |p: &mut Self, i: usize| -> Res<()> {
            let (face, cells) = rows.get(i).ok_or("Missing row")?;
            for (x, width, lines, col, end_row) in cells {
                let height = heights.get(i..*end_row).ok_or("Invalid vertical span")?.iter().sum::<f32>();
                p.target([*x, p.y, x + width, p.y + height], Some((i, *col)));
                if t.lines {
                    let rect = format!("{x:.3} {:.3} {width:.3} {height:.3} re", p.h - p.y - height);
                    if t.header && i == 0 {
                        p.draw(format!("q 0.93 0.94 0.99 rg {rect} f Q\n"))
                    }
                    p.draw(format!("q 0.36 G 0.65 w {rect} S Q\n"));
                }
                for (k, line) in lines.iter().enumerate() {
                    p.text(*face, x + 4., p.y + 3. + k as f32 * lh, width - 9., line)?;
                }
            }
            p.y += heights.get(i).ok_or("Missing height")?;
            Ok(())
        };
        let mut first = self.cursor;
        let mut i = 0;
        while i < rows.len() {
            let mut end = i + 1;
            while end < rows.len() && t.rows.get(end).is_some_and(|r| r.iter().any(|c| c.above)) {
                end += 1
            }
            let group = heights.get(i..end).ok_or("Invalid group")?.iter().sum::<f32>();
            let was = self.cursor;
            self.room(group)?;
            if i == 0 {
                first = self.cursor;
            }
            if was != self.cursor && i > 0 && t.header {
                if self.y + group + heights.first().copied().unwrap_or(0.) > self.h - self.m + 0.01 {
                    return Err("Merged rows and header must fit together. Split the cell or disable Repeat header.".into());
                }
                draw(self, 0)?;
            }
            for j in i..end {
                draw(self, j)?;
            }
            i = end;
        }
        Ok(first)
    }
}
fn paginate(book: &Book) -> Res<Pages> {
    book.check()?;
    if book.keep_positions && !book.scans.is_empty() && scan::compatible(book) {
        return scan::layout(book);
    }
    let mut p = Pages {
        scans: vec![],
        fonts: Default::default(),
        cursor: 0,
        left: book.margin,
        width: book.w - 2. * book.margin,
        targets: Vec::new(),
        w: book.w,
        h: book.h,
        m: book.margin,
        y: book.margin,
        list: vec![Vec::new()],
        locations: Vec::new(),
        lines: 0,
    };
    let full = p.width;
    let mut section = None;
    let mut ends = [(0usize, p.y); 3];
    let mut img = 0;
    let mut source_page = None;
    let mut base_page = 0;
    let mut backgrounds = std::collections::BTreeMap::<usize, Vec<u8>>::new();
    if book.keep_positions {
        p.m = 0.;
        p.y = 0.;
        ends.fill((0, 0.));
    }
    for block in &book.blocks {
        let s = block.style;
        let anchor = s.anchor.filter(|_| book.keep_positions);
        if let Some((page, _)) = anchor
            && source_page != Some(page)
        {
            if source_page.is_some() {
                p.cursor = p.list.len() - 1;
                p.next()?;
            }
            source_page = Some(page);
            base_page = p.cursor;
            section = None;
            ends.fill((p.cursor, p.y));
        }
        // Keep graphics behind the text. A logo or a full-height border must
        // never consume the vertical space reserved for editable paragraphs.
        if let Some((_, [l, t, _, _])) = anchor
            && let Body::Picture { w, h, points, .. } = &block.body
        {
            let dx = points.min((1. - l) * p.w).min((1. - t) * p.h * (*w as f32) / (*h as f32));
            let dy = dx * (*h as f32) / (*w as f32);
            let (x, y) = (l * p.w, t * p.h);
            backgrounds
                .entry(base_page)
                .or_default()
                .extend(format!("q {dx:.3} 0 0 {dy:.3} {x:.3} {:.3} cm /I{img} Do Q\n", p.h - y - dy).as_bytes());
            let old = p.cursor;
            p.cursor = base_page;
            p.target([x, y, x + dx, y + dy], None);
            p.cursor = old;
            p.locations.push(base_page);
            img += 1;
            continue;
        }
        let lh = s.size * s.leading;
        let key = s.lane.map(|v| v.section);
        if key != section {
            if section.is_some() {
                let bottom = ends.iter().copied().max_by(|a, b| a.0.cmp(&b.0).then(a.1.total_cmp(&b.1))).ok_or("Missing column")?;
                (p.cursor, p.y) = bottom;
            }
            ends.fill((p.cursor, p.y));
            section = key;
        }
        if let Some(l) = s.lane {
            (p.cursor, p.y) = *ends.get(l.index).ok_or("Invalid column")?;
            p.left = p.m + l.left * full;
            p.width = full * l.width;
        } else {
            p.left = p.m;
            p.width = full;
        }
        if let Some((_, [l, t, r, _])) = anchor {
            let x = (l * p.w).min((p.w - s.size * 3.).max(0.));
            let right = s.lane.map_or(p.w, |lane| ((0.075 + 0.85 * (lane.left + lane.width)) * p.w).max(r * p.w));
            p.left = x;
            p.width = (right - x).max(s.size * 3.).min(p.w - x);
            if matches!(block.body, Body::Table(_)) {
                p.width = p.width.min(((r - l) * p.w).max(48.));
            }
            if p.cursor == base_page {
                p.y = p.y.max(t * p.h);
            }
        } else if book.keep_positions && s.lane.is_none() {
            p.left = book.margin;
        }
        let width = p.width;
        let mut start = p.cursor;
        match &block.body {
            Body::Break => {
                if anchor.is_none() {
                    p.next()?;
                    start += 1;
                }
            }
            Body::Text(v) | Body::Check(_, v) => {
                let check = if let Body::Check(on, _) = block.body { Some(on) } else { None };
                let inset = if check.is_some() { 1.55 * s.size } else { 0. };
                let lines = s.wrap(v, width - inset)?;
                if lines.len() > 1 && 2. * lh <= p.h - 2. * p.m {
                    p.room(2. * lh)?
                }
                for (j, line) in lines.iter().enumerate() {
                    if j >= 2 && j + 2 == lines.len() && lh * 2. <= p.h - 2. * p.m {
                        p.room(2. * lh)?
                    }
                    p.room(lh)?;
                    if j == 0 {
                        start = p.cursor;
                        if let Some(on) = check {
                            let (x, y, z) = (p.left, p.h - p.y - s.size, s.size);
                            p.draw(format!("q 0.8 w {x} {y} {z} {z} re S Q\n"));
                            if on {
                                p.draw(format!(
                                    "q 1.4 w {} {} m {} {} l {} {} l S Q\n",
                                    x + z * 0.15,
                                    y + z * 0.5,
                                    x + z * 0.4,
                                    y + z * 0.2,
                                    x + z * 0.87,
                                    y + z * 0.83
                                ))
                            }
                        }
                    }
                    p.target([p.left, p.y, p.left + width, p.y + lh], None);
                    p.text(s, p.left + inset, p.y, width - inset, line)?;
                    p.y += lh;
                }
                if anchor.is_none() {
                    p.y += s.size * 0.55;
                }
            }
            Body::Table(t) => {
                if t.header && t.rows.len() > 1 && 2. * (lh + 8.) <= p.h - 2. * p.m {
                    p.room(2. * (lh + 8.))?;
                }
                start = p.table(t, s)?;
                p.y += 8.;
            }
            Body::Picture { w, h, points, .. } => {
                let dx = points.min(width).min((p.h - 2. * p.m) * (*w as f32) / (*h as f32));
                let dy = dx * (*h as f32) / (*w as f32);
                p.room(dy)?;
                p.target([p.left, p.y, p.left + dx, p.y + dy], None);
                start = p.cursor;
                p.draw(format!("q {dx:.3} 0 0 {dy:.3} {:.3} {:.3} cm /I{img} Do Q\n", p.left, p.h - p.y - dy));
                img += 1;
                p.y += dy + 7.;
            }
        }
        if let Some(slot) = s.lane.and_then(|v| ends.get_mut(v.index)) {
            *slot = (p.cursor, p.y);
        }
        p.locations.push(start);
    }
    for (index, mut layer) in backgrounds {
        layer.append(&mut p.list[index]);
        p.list[index] = layer;
    }
    Ok(p)
}
const PREFIX: &[u8] = b"%PDF-1.7\n%DreamLabFlow9\n1 0 obj\n<< /Type /DreamFlow /Length ";
fn stream(out: &mut Vec<u8>, dict: &str, data: &[u8]) {
    out.extend(format!("<< {dict} /Length {} >>\nstream\n", data.len()).as_bytes());
    out.extend(data);
    out.extend(b"\nendstream\nendobj\n");
}
/// A self-contained text layer sized to the edited rectangle. The engine
/// imports only its drawing commands and resources into the destination.
pub(super) fn scan_layer(layout: &Layout, page: &PageInfo, rect: [f64; 4]) -> Res<Arc<Vec<u8>>> {
    let [left, bottom, right, top] = rect;
    let w = (right - left) as f32;
    let h = (top - bottom) as f32;
    let book = Book { scans: vec![], baseline: Arc::default(), keep_positions: false, w, h, margin: 0., blocks: vec![] };
    let (vw, vh) = if page.rotation % 180 == 90 { (h, w) } else { (w, h) };
    let mut p = Pages { w, h, list: vec![Vec::new()], ..Default::default() };
    let transform = match page.rotation {
        90 => format!("0 1 -1 0 {w:.5} 0"),
        180 => format!("-1 0 0 -1 {w:.5} {h:.5}"),
        270 => format!("0 -1 1 0 0 {h:.5}"),
        _ => "1 0 0 1 0 0".to_owned(),
    };
    p.draw(format!("q {transform} cm\n"));
    p.h = vh;
    p.w = vw;
    let table = layout.grid.is_some();
    let [r, g, b] = layout.colors.1.map(|x| x as f32 / 255.);
    p.draw(format!("{r:.4} {g:.4} {b:.4} rg\n"));
    for item in &layout.preview {
        let [x, y, x1, y1] = super::user_rect(page, item.bounds);
        let (a, b, c, d) = ((x - left) as f32, (y - bottom) as f32, (x1 - left) as f32, (y1 - bottom) as f32);
        let (x, y, w, h) = match page.rotation {
            90 => (b, w - c, d - b, c - a),
            180 => (w - c, h - d, c - a, d - b),
            270 => (h - d, a, d - b, c - a),
            _ => (a, b, c - a, d - b),
        };
        if table {
            p.draw(format!("0.15 G 0.6 w {x:.3} {y:.3} {w:.3} {h:.3} re S\n"));
        }
        let style = Style {
            local: layout.local,
            size: item.size as f32,
            family: match layout.font {
                FieldFont::Times => 1,
                FieldFont::Courier => 2,
                _ => 0,
            },
            ..Style::default()
        };
        let lines = if item.multi { layout.lines(&item.text, item.size, f64::from(w) - 4.) } else { vec![item.text.clone()] };
        let mut pos = if item.multi { p.h - y - h + 1. } else { p.h - y - h + (h - style.size) * 0.5 - style.size * 0.12 };
        for line in lines {
            if dreamlab_pdf_fonts::first_non_win_ansi(&line).is_some() {
                return Err("This character is unavailable in the PDF encoding.".into());
            }
            p.text(style, x + 2., pos, w - 4., &line)?;
            pos += style.size * 1.15;
        }
    }
    p.draw("Q\n".into());
    p.w = w;
    p.h = h;
    pdf(&book, &p).map(Arc::new)
}
fn pdf(book: &Book, p: &Pages) -> Res<Vec<u8>> {
    let mut out = b"%PDF-1.7\n%DreamLabFlow9\n".to_vec();
    let mut offsets = Vec::new();
    let mut obj = |out: &mut Vec<u8>| {
        offsets.push(out.len());
        out.extend(format!("{} 0 obj\n", offsets.len()).as_bytes())
    };
    let mut exported = book.clone();
    exported.scans = p.scans.clone();
    let data = serde_json::to_vec(&exported).map_err(|e| e.to_string())?;
    if data.len() > 4_000_000 {
        return Err("Layout data exceeds 4 MB.".into());
    }
    obj(&mut out);
    stream(&mut out, "/Type /DreamFlow", &data);
    obj(&mut out);
    out.extend(b"<< /Type /Catalog /Pages 3 0 R /DreamFlow 1 0 R >>\nendobj\n");
    let pictures = book.blocks.iter().filter(|b| matches!(b.body, Body::Picture { .. })).count();
    let first = 17 + pictures + p.scans.len();
    obj(&mut out);
    out.extend(format!("<< /Type /Pages /Count {} /Kids [", p.list.len()).as_bytes());
    for j in 0..p.list.len() {
        out.extend(format!("{} 0 R ", first + j * 2).as_bytes())
    }
    out.extend(b"] >>\nendobj\n");
    for face in FACES {
        obj(&mut out);
        out.extend(format!("<< /Type /Font /Subtype /Type1 /Encoding /WinAnsiEncoding /BaseFont /{face} >>\nendobj\n").as_bytes());
    }
    let mut resources = String::from("<< /Font << ");
    for j in 0..12 {
        resources.push_str(&format!("/F{j} {} 0 R ", 4 + j))
    }
    let font_start = first + 2 * p.list.len();
    for (i, key) in p.fonts.keys().enumerate() {
        resources.push_str(&format!("/{key} {} 0 R ", font_start + 3 * i));
    }
    resources.push_str(">> /XObject << ");
    let mut image = 0;
    for block in &book.blocks {
        if let Body::Picture { w, h, rgb, .. } = &block.body {
            if rgb.len() != w * h * 3 {
                return Err("Incomplete image.".into());
            }
            obj(&mut out);
            stream(&mut out, &format!("/Type /XObject /Subtype /Image /Width {w} /Height {h} /ColorSpace /DeviceRGB /BitsPerComponent 8"), rgb);
            resources.push_str(&format!("/I{image} {} 0 R ", 16 + image));
            image += 1;
        }
    }
    for (i, scan) in p.scans.iter().enumerate() {
        obj(&mut out);
        stream(
            &mut out,
            &format!(
                "/Type /XObject /Subtype /Image /Width {} /Height {} /ColorSpace /DeviceRGB /BitsPerComponent 8 /Filter /FlateDecode",
                scan.w, scan.h
            ),
            &scan.data,
        );
        resources.push_str(&format!("/S{i} {} 0 R ", 16 + image + i));
    }
    resources.push_str(">> >>");
    obj(&mut out);
    out.extend(format!("{resources}\nendobj\n").as_bytes());
    for (j, page) in p.list.iter().enumerate() {
        obj(&mut out);
        out.extend(
            format!(
                "<< /Type /Page /Parent 3 0 R /MediaBox [0 0 {} {}] /Resources {} 0 R /Contents {} 0 R >>\nendobj\n",
                p.size(j).0,
                p.size(j).1,
                first - 1,
                first + j * 2 + 1
            )
            .as_bytes(),
        );
        obj(&mut out);
        stream(&mut out, "", page);
    }
    let mut budget = 48usize << 20;
    for (i, &id) in p.fonts.values().enumerate() {
        let (font, desc, bytes) = super::local::embedded(id, font_start + 3 * i).ok_or("Font changed or unavailable. Select another face.")?;
        budget = budget.checked_sub(bytes.len()).ok_or("Embedded fonts exceed 48 MB. Use fewer fonts.")?;
        for item in [font, desc] {
            obj(&mut out);
            out.extend(item.as_bytes());
            out.extend(b"\nendobj\n");
        }
        obj(&mut out);
        stream(&mut out, &format!("/Length1 {}", bytes.len()), &bytes);
    }
    let xref = out.len();
    let count = offsets.len() + 1;
    out.extend(format!("xref\n0 {count}\n0000000000 65535 f \n").as_bytes());
    for offset in offsets {
        writeln!(out, "{offset:010} 00000 n ").map_err(|e| e.to_string())?;
    }
    out.extend(format!("trailer\n<< /Root 2 0 R /Size {count} >>\nstartxref\n{xref}\n%%EOF\n").as_bytes());
    Ok(out)
}
fn read_stream(bytes: &[u8], max: usize) -> Option<(&[u8], &[u8])> {
    let marker = b"\nstream\n";
    let i = bytes.windows(marker.len()).take(256).position(|w| w == marker)?;
    let header = std::str::from_utf8(bytes.get(..i)?).ok()?;
    let len = header.split("/Length ").nth(1)?.split_whitespace().next()?.parse::<usize>().ok()?;
    if len > max {
        return None;
    }
    let payload = bytes.get(i + marker.len()..)?;
    Some((payload.get(..len)?, payload.get(len..)?.strip_prefix(b"\nendstream\nendobj\n")?))
}
fn restore(bytes: &[u8]) -> Option<Book> {
    if !bytes.starts_with(PREFIX) {
        return None;
    }
    let (json, rest) = read_stream(bytes, 4_000_000)?;
    let mut book: Book = serde_json::from_slice(json).ok()?;
    book.check().ok()?;
    let mut tail = rest;
    for block in &mut book.blocks {
        if let Body::Picture { rgb, w, h, .. } = &mut block.body {
            if std::ptr::eq(tail, rest) {
                let key = b"\n16 0 obj\n";
                let i = rest.windows(key.len()).take(40000).position(|s| s == key)?;
                tail = rest.get(i + 1..)?;
            }
            let (data, next) = read_stream(tail, *w * *h * 3)?;
            *rgb = Arc::new(data.to_vec());
            tail = next;
        }
    }
    if !book.scans.is_empty() {
        if std::ptr::eq(tail, rest) {
            let key = b"\n16 0 obj\n";
            let i = rest.windows(key.len()).take(40000).position(|s| s == key)?;
            tail = rest.get(i + 1..)?;
        }
        scan::restore(&mut book, tail)?;
    }
    let pages = paginate(&book).ok()?;
    (pdf(&book, &pages).ok()? == bytes).then_some(book)
}

fn table_editor(ui: &mut egui::Ui, t: &mut Table, at: &mut (usize, usize), mut focus: bool) {
    let m = t.rows.len();
    let n = t.weights.len();
    at.0 = at.0.min(m.saturating_sub(1));
    at.1 = at.1.min(n.saturating_sub(1));
    if let Some(row) = t.rows.get(at.0) {
        while at.1 > 0 && row.get(at.1).is_some_and(|c| c.joined) {
            at.1 -= 1;
        }
    }
    while at.0 > 0 && t.rows.get(at.0).and_then(|r| r.get(at.1)).is_some_and(|c| c.above) {
        at.0 -= 1;
    }
    let origin = ui.id();
    let active_id = origin.with(("dreamflow-cell", at.0, at.1));
    if ui.memory(|m| m.has_focus(active_id)) && ui.input(|input| input.key_pressed(egui::Key::Tab)) {
        let reverse = ui.input(|input| input.modifiers.shift);
        ui.input_mut(|input| input.consume_key(if reverse { egui::Modifiers::SHIFT } else { egui::Modifiers::NONE }, egui::Key::Tab));
        let cells: Vec<_> = (0..m)
            .flat_map(|r| t.spans(r).into_iter().map(move |(c, _)| (r, c)))
            .filter(|&(r, c)| t.rows.get(r).and_then(|row| row.get(c)).is_some_and(|v| !v.above))
            .collect();
        if let Some(current) = cells.iter().position(|p| p == at) {
            let next = if reverse { (current + cells.len() - 1) % cells.len() } else { (current + 1) % cells.len() };
            if let Some(v) = cells.get(next) {
                *at = *v;
                focus = true;
            }
        }
    }
    let (i, j) = *at;
    ui.horizontal_wrapped(|ui| {
        ui.add_enabled_ui(!t.rows.get(1).is_some_and(|r| r.iter().any(|c| c.above)), |ui| {
            ui.checkbox(&mut t.header, tl!("Repeat header"));
        });
        ui.checkbox(&mut t.lines, tl!("Borders"));
        ui.label(format!("{} × {}   ·   R{} C{}", m, n, i + 1, j + 1));
    });
    let merged = t.rows.iter().flatten().any(|c| c.above);
    ui.add_enabled_ui(!merged, |ui| {
        ui.horizontal_wrapped(|ui| {
            if ui.add_enabled(m < 500, egui::Button::new(tl!("Add row"))).clicked() {
                t.rows.insert(i + 1, vec![Cell::default(); n]);
                at.0 += 1;
            } else if ui.add_enabled(m > 1, egui::Button::new(tl!("Remove row"))).clicked() {
                t.rows.remove(i);
            } else if ui.add_enabled(i > 0, egui::Button::new(tl!("Row up"))).clicked() {
                t.rows.swap(i, i - 1);
                at.0 -= 1;
            } else if ui.add_enabled(i + 1 < m, egui::Button::new(tl!("Row down"))).clicked() {
                t.rows.swap(i, i + 1);
                at.0 += 1;
            }
        });
        ui.horizontal_wrapped(|ui| {
            if ui.add_enabled(n < 32, egui::Button::new(tl!("Add column"))).clicked() {
                t.weights.insert(j + 1, t.weights.get(j).copied().unwrap_or(1.));
                for r in &mut t.rows {
                    r.insert(j + 1, Cell::default());
                }
                at.1 += 1;
            } else if ui.add_enabled(n > 1, egui::Button::new(tl!("Remove column"))).clicked() {
                t.weights.remove(j);
                for r in &mut t.rows {
                    let old = r.remove(j);
                    if !old.joined
                        && let Some(c) = r.get_mut(j)
                    {
                        c.joined = false
                    }
                }
            } else if ui.button(tl!("Equal widths")).clicked() {
                t.weights.fill(1.);
            }
        });
    });
    let span = t.down(i, j);
    let next = i + span;
    let active = t.spans(i).into_iter().find(|p| p.0 == j);
    let can_join = active.is_some_and(|v| t.spans(next).contains(&v)) && t.rows.get(next).and_then(|r| r.get(j)).is_some_and(|c| !c.above);
    ui.horizontal_wrapped(|ui| {
        if ui.add_enabled(can_join, egui::Button::new(tl!("Merge down"))).clicked() {
            if i == 0 {
                t.header = false
            }
            t.merge_below(i, j);
        }
        if ui.add_enabled(span > 1, egui::Button::new(tl!("Split rows"))).clicked() {
            for row in t.rows.iter_mut().skip(i + 1).take(span - 1) {
                if let Some(c) = row.get_mut(j) {
                    c.above = false;
                }
            }
        }
        if merged {
            ui.small(tl!("Split vertical merges before moving or resizing the grid."));
        }
    });
    if let Some(weight) = t.weights.get_mut(j) {
        ui.horizontal_wrapped(|ui| {
            ui.label(tl!("Column weight"));
            ui.add(egui::DragValue::new(weight).range(0.1..=100.).speed(0.15));
            if let Some(row) = t.rows.get_mut(i) {
                let k = row.iter().enumerate().skip(j + 1).find(|(_, c)| !c.joined).map(|(k, _)| k);
                if ui.add_enabled(!merged && k.is_some(), egui::Button::new(tl!("Merge right"))).clicked()
                    && let Some(next) = k.and_then(|k| row.get_mut(k))
                {
                    next.joined = true;
                    let text = std::mem::take(&mut next.text);
                    if let Some(c) = row.get_mut(j) {
                        c.joined = false;
                        if !text.is_empty() {
                            if !c.text.is_empty() {
                                c.text.push(' ')
                            }
                            c.text.push_str(&text);
                        }
                    }
                }
                if ui.add_enabled(!merged && row.get(j + 1).is_some_and(|c| c.joined), egui::Button::new(tl!("Split cell"))).clicked() {
                    for c in row.iter_mut().skip(j + 1).take_while(|v| v.joined) {
                        c.joined = false;
                    }
                }
            }
        });
    }
    let width = ui.available_width();
    let sum: f32 = t.weights.iter().sum();
    egui::ScrollArea::horizontal().id_salt("matrix").show(ui, |ui| {
        for r in 0..t.rows.len() {
            let spans = t.spans(r);
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 2.;
                for (a, b) in spans {
                    let w = t.weights.get(a..b).unwrap_or_default().iter().map(|v| (width * v / sum - 3.).max(78.)).sum::<f32>();
                    if let Some(c) = t.rows.get_mut(r).and_then(|row| row.get_mut(a)) {
                        if c.above {
                            ui.add_sized([w - 2., 20.], egui::Label::new(tl!("↑ Merged")));
                            continue;
                        }
                        let resp = ui.add(
                            egui::TextEdit::singleline(&mut c.text)
                                .id(origin.with(("dreamflow-cell", r, a)))
                                .desired_width((w - 12.).max(40.))
                                .char_limit(8000),
                        );
                        if focus && *at == (r, a) {
                            resp.request_focus();
                            resp.scroll_to_me(None);
                        }
                        if !focus && (resp.has_focus() || resp.clicked()) {
                            *at = (r, a)
                        }
                        if *at == (r, a) {
                            ui.painter().rect_stroke(
                                resp.rect,
                                3,
                                egui::Stroke::new(1.5, egui::Color32::from_rgb(122, 98, 242)),
                                egui::StrokeKind::Inside,
                            );
                        }
                    }
                }
            });
        }
    });
}
fn label(block: &Block) -> String {
    match &block.body {
        Body::Text(s) => s.chars().take(43).collect::<String>().replace('\n', " "),
        Body::Table(t) => format!("Table   {} × {}", t.rows.len(), t.weights.len()),
        Body::Break => tl!("Page break").to_string(),
        Body::Check(_, v) => format!("□  {v}").chars().take(44).collect(),
        Body::Picture { .. } => tl!("Image").to_string(),
    }
}
struct Editor {
    show_order: bool,
    inline: Option<(usize, Option<(usize, usize)>, usize)>,
    caret: Option<egui::Pos2>,
    focus: bool,
    cached: Option<Res<Pages>>,
    book: Book,
    at: usize,
    cell: (usize, usize),
    history: Vec<Book>,
    redo: Vec<Book>,
    page: usize,
    texture: Option<egui::TextureHandle>,
    pending: Option<Receiver<Res<egui::ColorImage>>>,
    revision: usize,
    in_flight: usize,
    dirty: bool,
    last: f64,
    discard: bool,
    error: String,
}
impl Editor {
    fn new(book: Book) -> Self {
        Self {
            show_order: false,
            inline: None,
            caret: None,
            focus: false,
            cached: None,
            book,
            at: 0,
            cell: (0, 0),
            history: Vec::new(),
            redo: Vec::new(),
            page: 0,
            texture: None,
            pending: None,
            revision: 1,
            in_flight: 0,
            dirty: true,
            last: -1.,
            discard: false,
            error: String::new(),
        }
    }
    fn content(&mut self, ui: &mut egui::Ui) {
        let book = &mut self.book;
        let count = book.blocks.len();
        self.at = self.at.min(count.saturating_sub(1));
        let i = self.at;
        ui.horizontal_wrapped(|ui| {
            if ui.add_enabled(i > 0, egui::Button::new("‹")).clicked() {
                self.at -= 1;
            }
            egui::ComboBox::from_id_salt("blocks")
                .width((ui.available_width() - 96.).clamp(90., 370.))
                .selected_text(format!("{} / {}    {}", i + 1, count, book.blocks.get(i).map(label).unwrap_or_default()))
                .show_ui(ui, |ui| {
                    for (j, b) in book.blocks.iter().enumerate() {
                        ui.selectable_value(&mut self.at, j, format!("{}   {}", j + 1, label(b)));
                    }
                });
            if ui.add_enabled(i + 1 < count, egui::Button::new("›")).clicked() {
                self.at += 1;
            }
        });
        let mut add = None;
        ui.horizontal_wrapped(|ui| {
            if ui.button(tl!("Add paragraph")).clicked() {
                add = Some(Body::Text(String::new()));
            }
            if ui.button(tl!("Add table")).clicked() {
                add = Some(Body::Table(Table::from_rows(vec![vec![String::new(); 3]; 3], vec![1.; 3])));
            }
            if ui.button(tl!("Page break")).clicked() {
                add = Some(Body::Break);
            }
            if ui.button(tl!("Checkbox")).clicked() {
                add = Some(Body::Check(false, String::new()));
            }
        });
        if let Some(body) = add
            && count < 1800
        {
            let lane = book.blocks.get(i).and_then(|b| b.style.lane);
            book.blocks.insert(i + 1, Block { style: Style { lane, ..Default::default() }, body });
            self.at = i + 1;
            self.focus = true;
            return;
        }
        ui.separator();
        let nearby = book
            .blocks
            .get(i)
            .and_then(|b| b.style.lane)
            .or_else(|| i.checked_sub(1).and_then(|j| book.blocks.get(j)?.style.lane))
            .or_else(|| book.blocks.get(i + 1)?.style.lane);
        let mut options = Vec::new();
        if let Some(neighbor) = nearby {
            for lane in book.blocks.iter().filter_map(|b| b.style.lane).filter(|l| l.section == neighbor.section) {
                if !options.iter().any(|v: &Lane| v.index == lane.index) {
                    options.push(lane);
                }
            }
            options.sort_by_key(|l| l.index);
        }
        let Some(block) = book.blocks.get_mut(i) else { return };
        let s = &mut block.style;
        let previous_lane = s.lane;
        ui.horizontal_wrapped(|ui| {
            let title = s.lane.map_or_else(|| tl!("Full width").to_string(), |l| format!("{} {}", tl!("Column"), l.index + 1));
            egui::ComboBox::from_id_salt("column-layout").selected_text(title).show_ui(ui, |ui| {
                ui.selectable_value(&mut s.lane, None, tl!("Full width"));
                if options.is_empty() {
                    for n in [2, 3] {
                        for k in 0..n {
                            let lane = Lane { section: 1_000_000 + i, index: k, left: k as f32 / n as f32, width: 1. / n as f32 - 0.03 };
                            if ui.button(format!("{} {} / {n}", tl!("Column"), k + 1)).clicked() {
                                s.lane = Some(lane);
                                ui.close();
                            }
                        }
                    }
                } else {
                    let n = if options.first().is_some_and(|l| l.section >= 1_000_000 && l.width < 0.4) { 3 } else { 2 };
                    if let Some(first) = options.first().copied()
                        && first.section >= 1_000_000
                    {
                        options = (0..n)
                            .map(|k| Lane { section: first.section, index: k, left: k as f32 / n as f32, width: 1. / n as f32 - 0.03 })
                            .collect();
                    }
                    for lane in options {
                        ui.selectable_value(&mut s.lane, Some(lane), format!("{} {}", tl!("Column"), lane.index + 1));
                    }
                }
            });
            ui.small(tl!("Click text on the page to type"));
        });
        if s.lane != previous_lane {
            s.anchor = None;
        }
        if !matches!(block.body, Body::Break | Body::Picture { .. }) {
            let prior = (s.font(), s.size);
            if let Some(face) = super::local::picker(ui, &mut s.local) {
                s.family = face.family;
                s.bold = face.bold;
                s.italic = face.italic;
                s.source_face = false;
            }
            let chosen = s.font();
            if s.local.is_some() {
                ui.small(tl!("Embedded in the saved PDF"));
            }
            ui.horizontal_wrapped(|ui| {
                egui::ComboBox::from_id_salt("family").width(108.).selected_text(FAMILIES.get(s.family).copied().unwrap_or_default()).show_ui(
                    ui,
                    |ui| {
                        for (k, name) in FAMILIES.iter().enumerate() {
                            ui.selectable_value(&mut s.family, k, *name);
                        }
                    },
                );
                ui.add(egui::DragValue::new(&mut s.size).range(5.0..=72.).speed(0.5).suffix(" pt"));
                ui.toggle_value(&mut s.bold, egui::RichText::new("B").strong()).on_hover_text(tl!("Bold"));
                ui.toggle_value(&mut s.italic, egui::RichText::new("I").italics()).on_hover_text(tl!("Italic"));
                ui.add(egui::DragValue::new(&mut s.leading).range(1.05..=2.).speed(0.025).suffix(" ×")).on_hover_text(tl!("Line spacing"));
            });
            ui.horizontal(|ui| {
                ui.selectable_value(&mut s.align, 0, tl!("Left"));
                ui.selectable_value(&mut s.align, 1, tl!("Center"));
                ui.selectable_value(&mut s.align, 2, tl!("Right"));
                if chosen != s.font() {
                    s.local = None;
                }
                if prior != (s.font(), s.size) {
                    s.source_face = false;
                }
                ui.small(if s.source_face { tl!("Source PDF font") } else { tl!("Estimated or custom font") });
            });
        }
        ui.add_space(6.);
        let focus = std::mem::take(&mut self.focus);
        ui.push_id((i, count), |ui| match &mut block.body {
            Body::Text(v) => {
                let resp = ui.add(egui::TextEdit::multiline(v).desired_width(ui.available_width()).desired_rows(9).char_limit(50000));
                if focus {
                    resp.request_focus();
                }
                if ui.button(tl!("Text to table")).on_hover_text(tl!("Separate columns with tabs or | and rows with new lines.")).clicked() {
                    let mut rows: Vec<Vec<String>> = v.lines().map(|line| line.split(['\t', '|']).map(|v| v.trim().to_owned()).collect()).collect();
                    let n = rows.iter().map(Vec::len).max().unwrap_or(0);
                    if (2..=32).contains(&n) && rows.len() <= 500 {
                        for r in &mut rows {
                            r.resize(n, String::new());
                        }
                        block.body = Body::Table(Table::from_rows(rows, vec![1.; n]));
                    } else {
                        self.error = tl!("Use tabs or | between columns and a new line for each row.").to_string();
                    }
                }
            }
            Body::Table(t) => table_editor(ui, t, &mut self.cell, focus),
            Body::Check(on, v) => {
                ui.horizontal(|ui| {
                    ui.checkbox(on, "");
                    ui.text_edit_singleline(v);
                });
            }
            Body::Break => {
                ui.label(tl!("The next block starts on a new page."));
            }
            Body::Picture { points, .. } => {
                ui.label(tl!("Image width"));
                ui.add(egui::Slider::new(points, 1.0..=book.w));
            }
        });
        ui.add_space(8.);
        ui.horizontal_wrapped(|ui| {
            if ui.add_enabled(i > 0, egui::Button::new(tl!("Move up"))).clicked() {
                book.blocks.swap(i, i - 1);
                book.keep_positions = false;
                self.at = i - 1;
            } else if ui.add_enabled(i + 1 < count, egui::Button::new(tl!("Move down"))).clicked() {
                book.blocks.swap(i, i + 1);
                book.keep_positions = false;
                self.at = i + 1;
            } else if ui.add_enabled(count > 1, egui::Button::new(tl!("Delete block"))).clicked() {
                book.blocks.remove(i);
                self.at = i.min(count - 2);
            } else if i + 1 < count
                && matches!(book.blocks.get(i).map(|b| &b.body), Some(Body::Text(_)))
                && matches!(book.blocks.get(i + 1).map(|b| &b.body), Some(Body::Text(_)))
                && ui.button(tl!("Join next")).clicked()
            {
                let other = book.blocks.remove(i + 1);
                if let Body::Text(v) = other.body
                    && let Some(Block { body: Body::Text(s), .. }) = book.blocks.get_mut(i)
                {
                    s.push(' ');
                    s.push_str(&v);
                }
            }
        });
        ui.separator();
        ui.horizontal(|ui| {
            ui.label(tl!("Margins"));
            ui.add(egui::Slider::new(&mut book.margin, 8.0..=book.w.min(book.h) * 0.3).suffix(" pt"));
        });
        ui.small("Use Reading order to change the sequence without moving text. Adding or moving blocks and restructuring tables switches to reflow. Signatures, links and form behavior are not copied.");
    }

    fn on_page(&mut self, ui: &mut egui::Ui, p: &Pages, rect: egui::Rect) {
        let Some((block, cell, page)) = self.inline else { return };
        if block != self.at || page != self.page || cell.is_some_and(|c| c != self.cell) {
            self.inline = None;
            return;
        }
        let mut area = egui::Rect::NOTHING;
        let (pw, ph) = p.size(page);
        let pt = |x: f32, y: f32| rect.min + egui::vec2(x * rect.width() / pw, y * rect.height() / ph);
        let mut prior = 0;
        for target in p.targets.iter().filter(|v| v.block == block && v.cell == cell) {
            if target.page < page {
                prior += 1;
            }
            if target.page == page {
                let [l, t, r, b] = target.rect;
                area = area.union(egui::Rect::from_min_max(pt(l, t), pt(r, b)));
            }
        }
        if !area.is_positive() {
            self.inline = None;
            return;
        }
        let Some(b) = self.book.blocks.get_mut(block) else { return };
        let s = b.style;
        let id = ui.make_persistent_id(("page-input", block, page));
        let mut tab = false;
        if let (Some(active), Body::Table(t)) = (cell, &b.body)
            && ui.memory(|m| m.has_focus(id))
            && ui.input(|i| i.key_pressed(egui::Key::Tab))
        {
            let reverse = ui.input(|i| i.modifiers.shift);
            ui.input_mut(|i| i.consume_key(if reverse { egui::Modifiers::SHIFT } else { egui::Modifiers::NONE }, egui::Key::Tab));
            let cells: Vec<_> = p.targets.iter().filter(|v| v.block == block && v.cell.is_some()).collect();
            if let Some(i) = cells.iter().position(|v| v.cell == Some(active) && v.page == page) {
                let k = if reverse { (i + cells.len() - 1) % cells.len() } else { (i + 1) % cells.len() };
                if let Some(target) = cells.get(k)
                    && let Some(next) = target.cell
                    && next.0 < t.rows.len()
                {
                    self.cell = next;
                    self.inline = Some((block, Some(next), target.page));
                    self.caret = Some(pt(target.rect[0], target.rect[1]));
                    if self.page != target.page {
                        self.page = target.page;
                        self.revision += 1;
                        self.dirty = true;
                        self.last = -1.;
                    }
                    tab = true;
                }
            }
        }
        if tab {
            ui.ctx().request_repaint();
            return;
        }
        let value = match (&mut b.body, cell) {
            (Body::Text(v), _) => v,
            (Body::Check(_, v), _) => {
                area.min.x += s.size * 1.55 * rect.width() / pw;
                v
            }
            (Body::Table(t), Some((r, c))) => {
                let Some(v) = t.rows.get_mut(r).and_then(|row| row.get_mut(c)) else { return };
                &mut v.text
            }
            _ => {
                self.inline = None;
                return;
            }
        };
        let size = (s.size * rect.width() / pw).clamp(9., 78.);
        let font = s
            .local
            .and_then(|id| super::local::preview(ui.ctx(), id, size))
            .unwrap_or_else(|| if s.family == 2 { egui::FontId::monospace(size) } else { egui::FontId::proportional(size) });
        area = area.intersect(rect);
        if area.width() < 8. || area.height() < 6. {
            return;
        }
        let mut layer = ui.new_child(egui::UiBuilder::new().id_salt(id).max_rect(area).layout(egui::Layout::top_down(egui::Align::Min)));
        layer.set_clip_rect(area);
        layer.painter().rect_filled(area, 0, egui::Color32::WHITE);
        let click = self.caret.take();
        let inset = if cell.is_some() { 4. } else { 0. };
        let mut scroller = egui::ScrollArea::vertical()
            .id_salt(("inline", block, cell))
            .max_height(area.height())
            .auto_shrink([false, false])
            .scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::AlwaysHidden);
        if click.is_some() {
            scroller = scroller.vertical_scroll_offset(prior as f32 * size * 1.15);
        }
        scroller.show(&mut layer, |ui| {
            let mut out = egui::TextEdit::multiline(value)
                .id(id)
                .font(font)
                .text_color(egui::Color32::BLACK)
                .frame(egui::Frame::NONE)
                .margin(inset as i8)
                .desired_width((area.width() - 2. * inset).max(2.))
                .desired_rows(1)
                .min_size(egui::vec2(area.width() - 2. * inset, area.height() - 2. * inset))
                .char_limit(50000)
                .show(ui);
            if let Some(pos) = click {
                out.response.request_focus();
                let cursor = out.galley.cursor_from_pos(pos - out.galley_pos);
                out.state.cursor.set_char_range(Some(egui::text::CCursorRange::one(cursor)));
                out.state.store(ui.ctx(), id);
            } else if !out.response.has_focus() || ui.input(|i| i.key_pressed(egui::Key::Escape)) {
                self.inline = None;
            }
        });
        ui.painter().rect_stroke(area, 2, egui::Stroke::new(1.4, egui::Color32::from_rgb(105, 72, 228)), egui::StrokeKind::Outside);
    }
    fn preview(&mut self, ui: &mut egui::Ui, p: &Pages, now: f64) {
        self.page = self.page.min(p.list.len() - 1);
        let before = self.page;
        ui.horizontal(|ui| {
            if ui.add_enabled(self.page > 0, egui::Button::new(tl!("Previous page"))).clicked() {
                self.page -= 1;
            }
            ui.strong(format!("{} / {}", self.page + 1, p.list.len()));
            if ui.add_enabled(self.page + 1 < p.list.len(), egui::Button::new(tl!("Next page"))).clicked() {
                self.page += 1;
            }
            if !p.scans.is_empty() {
                if ui.toggle_value(&mut self.show_order, "Reading order").changed() {
                    self.inline = None;
                }
                if self.show_order {
                    let order = scan::order(&self.book, self.page);
                    let at = order.iter().position(|&i| i == self.at);
                    for (name, delta) in [("Earlier", -1isize), ("Later", 1)] {
                        let next = at.and_then(|n| n.checked_add_signed(delta)).and_then(|n| order.get(n)).copied();
                        if ui.add_enabled(next.is_some(), egui::Button::new(name)).clicked()
                            && let Some(j) = next
                        {
                            scan::swap(&mut self.book, self.at, j);
                            self.at = j;
                        }
                    }
                }
            } else {
                self.show_order = false;
            }
            if self.pending.is_some() || self.dirty {
                ui.spinner();
            }
        });
        if self.page != before {
            self.dirty = true;
            self.revision += 1;
            self.last = -1.;
        }
        if let Some(rx) = &self.pending {
            match rx.try_recv() {
                Ok(res) => {
                    if self.in_flight == self.revision {
                        match res {
                            Ok(image) => self.texture = Some(ui.ctx().load_texture("flow-proof", image, egui::TextureOptions::LINEAR)),
                            Err(e) => self.error = e,
                        }
                    }
                    self.pending = None;
                }
                Err(mpsc::TryRecvError::Disconnected) => {
                    self.pending = None;
                    self.error = "Preview failed.".into();
                }
                Err(mpsc::TryRecvError::Empty) => (),
            }
        }
        if self.dirty && self.pending.is_none() && now - self.last > 0.16 {
            self.dirty = false;
            self.in_flight = self.revision;
            let (tx, rx) = mpsc::channel();
            self.pending = Some(rx);
            let page = self.page;
            let (pw, ph) = p.size(page);
            let scale = 1200. / pw.max(ph);
            let bytes = pdf(&self.book, p);
            let work = move || {
                let result = bytes.and_then(|data| {
                    let mut render = PageRenderer::new(Arc::new(data), Default::default());
                    let shot = render.render(RenderRequest { page, scale, ..Default::default() });
                    if let Some(e) = shot.error {
                        return Err(e);
                    }
                    let size = [shot.width as usize, shot.height as usize];
                    if size.iter().any(|v| !(1..=1400).contains(v)) || shot.rgba.len() != size[0] * size[1] * 4 {
                        return Err("Invalid preview.".into());
                    }
                    Ok(egui::ColorImage::from_rgba_unmultiplied(size, &shot.rgba))
                });
                let _ = tx.send(result);
            };
            #[cfg(not(target_arch = "wasm32"))]
            let _ = std::thread::Builder::new().name("flow-preview".into()).spawn(work);
            #[cfg(target_arch = "wasm32")]
            work();
        }
        if self.pending.is_some() || self.dirty {
            ui.ctx().request_repaint_after(std::time::Duration::from_millis(50));
        }
        if let Some(tex) = &self.texture {
            let fit = ui.available_size().max(egui::vec2(20., 20.));
            let size = tex.size_vec2();
            let k = (fit.x / size.x).min(fit.y / size.y);
            let (frame, _) = ui.allocate_exact_size(fit, egui::Sense::hover());
            let rect = egui::Rect::from_center_size(frame.center(), size * k);
            ui.painter().rect_filled(frame, 6, ui.visuals().faint_bg_color);
            ui.painter().image(tex.id(), rect, egui::Rect::from_min_max(egui::Pos2::ZERO, egui::pos2(1., 1.)), egui::Color32::WHITE);
            if self.show_order {
                let order = scan::order(&self.book, self.page);
                if order.is_empty() {
                    ui.painter().text(
                        rect.center(),
                        egui::Align2::CENTER_CENTER,
                        "No text recognized on this page",
                        egui::FontId::proportional(14.),
                        egui::Color32::DARK_RED,
                    );
                }
                for (number, i) in order.into_iter().enumerate() {
                    let Some((_, [l, t, r, b])) = self.book.blocks[i].style.anchor else {
                        continue;
                    };
                    let pt = |x: f32, y: f32| rect.min + egui::vec2(x * rect.width(), y * rect.height());
                    let area = egui::Rect::from_min_max(pt(l, t), pt(r, b));
                    let center = egui::pos2((area.left() - 11.).max(rect.left() + 10.), (area.top() + 8.).min(rect.bottom() - 10.));
                    let hit = ui.interact(
                        area.union(egui::Rect::from_center_size(center, egui::vec2(20., 20.))),
                        ui.id().with(("read-order", i)),
                        egui::Sense::click(),
                    );
                    if hit.clicked() {
                        self.at = i;
                        self.cell = (0, 0);
                    }
                    let selected = self.at == i || hit.hovered();
                    let color = if selected { egui::Color32::from_rgb(105, 65, 226) } else { egui::Color32::from_rgb(25, 55, 87) };
                    ui.painter().rect_stroke(area, 2., egui::Stroke::new(if selected { 2. } else { 1. }, color), egui::StrokeKind::Inside);
                    ui.painter().circle_filled(center, 10., color);
                    ui.painter().text(
                        center,
                        egui::Align2::CENTER_CENTER,
                        (number + 1).to_string(),
                        egui::FontId::proportional(11.),
                        egui::Color32::WHITE,
                    );
                }
                return;
            }
            if self.dirty || self.pending.is_some() {
                self.on_page(ui, p, rect);
                return;
            }
            let response = ui.interact(rect, ui.id().with("proof"), egui::Sense::click());
            let targets = p.targets.iter().filter(|t| t.page == self.page);
            let picture = |t: &&Target| matches!(self.book.blocks.get(t.block).map(|b| &b.body), Some(Body::Picture { .. }));
            for target in targets.clone().filter(|t| !picture(t)).chain(targets.filter(picture)) {
                let [l, t, r, b] = target.rect;
                let (pw, ph) = p.size(self.page);
                let pt = |x: f32, y: f32| rect.min + egui::vec2(x * rect.width() / pw, y * rect.height() / ph);
                let area = egui::Rect::from_min_max(pt(l, t), pt(r, b));
                let hover = response.hover_pos().is_some_and(|pos| area.contains(pos));
                let selected = target.block == self.at && target.cell.is_none_or(|c| c == self.cell);
                if selected || hover {
                    ui.painter().rect_filled(area, 0, egui::Color32::from_rgba_unmultiplied(110, 77, 250, if hover { 40 } else { 18 }));
                    ui.painter().line_segment([area.left_top(), area.left_bottom()], egui::Stroke::new(2., egui::Color32::from_rgb(111, 84, 226)));
                }
                if hover {
                    ui.ctx().set_cursor_icon(egui::CursorIcon::Text);
                    if response.clicked() {
                        self.at = target.block;
                        self.cell = target.cell.unwrap_or_default();
                        self.inline = Some((self.at, target.cell, self.page));
                        self.caret = response.interact_pointer_pos();
                        ui.ctx().request_repaint();
                        break;
                    }
                }
            }
            self.on_page(ui, p, rect);
        }
    }
    fn show(&mut self, ui: &mut egui::Ui) -> Action {
        let mut action = Action::None;
        let now = ui.input(|i| i.time);
        let old = self.at;
        let previous_cell = self.cell;
        let before = self.book.clone();
        let mut history = false;
        ui.horizontal_wrapped(|ui| {
            ui.heading(egui::RichText::new("DreamFlow").color(crate::theme::Tokens::get(ui.ctx()).accent_text));
            ui.label(tl!("Document editor  ·  Offline"));
            ui.separator();
            if ui.add_enabled(!self.history.is_empty(), egui::Button::new(tl!("Undo change"))).clicked()
                && let Some(v) = self.history.pop()
            {
                self.redo.push(std::mem::replace(&mut self.book, v));
                history = true;
            }
            if ui.add_enabled(!self.redo.is_empty(), egui::Button::new(tl!("Redo change"))).clicked()
                && let Some(v) = self.redo.pop()
            {
                self.history.push(std::mem::replace(&mut self.book, v));
                history = true;
            }
            if widgets::pill_button(ui, tl!("Create editable PDF"), true).clicked() {
                action = Action::Export
            }
            if ui.button(tl!("Back to scan")).clicked() {
                self.discard = true;
            }
            if self.book.blocks.iter().any(|b| b.style.anchor.is_some()) {
                let available = self.book.scans.is_empty() || scan::compatible(&self.book);
                ui.add_enabled(available, egui::Checkbox::new(&mut self.book.keep_positions, "Keep source positions"))
                    .on_hover_text("Preserve the scanned page and replace edited regions only. Clear for continuous flow.")
                    .on_disabled_hover_text("Undo structural changes to restore the scanned page.");
            }
        });
        if self.discard {
            ui.horizontal_wrapped(|ui| {
                ui.label(tl!("Discard this draft?"));
                if ui.button(tl!("Discard draft")).clicked() {
                    action = Action::Close
                }
                if ui.button(tl!("Keep editing")).clicked() {
                    self.discard = false;
                }
            });
        }
        if !self.error.is_empty() {
            ui.colored_label(ui.visuals().error_fg_color, &self.error);
        }
        ui.separator();
        ui.columns(2, |cols| {
            let [left, right] = cols else { return };
            egui::ScrollArea::vertical().id_salt("rebuild-editor").show(left, |ui| self.content(ui));
            if self.book.keep_positions && !self.book.scans.is_empty() && !scan::compatible(&self.book) {
                self.book.keep_positions = false;
            }
            if self.book != before {
                self.cached = None;
                self.inline = None;
            }
            if old != self.at {
                self.cell = (0, 0);
            }
            let layout = self.cached.take().unwrap_or_else(|| paginate(&self.book));
            match &layout {
                Ok(p) => {
                    let cell_page = if matches!(self.book.blocks.get(self.at).map(|b| &b.body), Some(Body::Table(_))) {
                        p.targets.iter().find(|t| t.block == self.at && t.cell == Some(self.cell)).map(|t| &t.page)
                    } else {
                        None
                    };
                    if (old != self.at || self.cell != previous_cell)
                        && let Some(page) = cell_page.or_else(|| p.locations.get(self.at))
                        && *page != self.page
                    {
                        self.page = *page;
                        self.dirty = true;
                        self.revision += 1;
                        self.last = -1.;
                    }
                    self.preview(right, p, now);
                }
                Err(e) => {
                    right.colored_label(right.visuals().error_fg_color, e.as_str());
                    if matches!(action, Action::Export) {
                        action = Action::None
                    }
                }
            }
            self.cached = Some(layout);
            if self.book != before {
                self.cached = None;
                if !history {
                    if self.history.len() >= 25 {
                        self.history.remove(0);
                    }
                    self.history.push(before);
                    self.redo.clear();
                }
                self.revision += 1;
                self.dirty = true;
                self.last = now;
                self.error.clear();
                right.ctx().request_repaint();
            }
        });
        action
    }
}
enum Action {
    None,
    Close,
    Export,
}
enum Message {
    Progress(usize, usize),
    Ready(Res<Book>),
}
pub(super) struct Studio {
    rx: Receiver<Message>,
    status: String,
    editor: Option<Editor>,
}
impl Studio {
    pub(super) fn start(bytes: Arc<Vec<u8>>, pages: Vec<PageInfo>) -> Self {
        let (tx, rx) = mpsc::channel();
        let work = move || {
            let result = (|| -> Res<Book> {
                super::local::load();
                if let Some(book) = restore(&bytes) {
                    return Ok(book);
                }
                let first = pages.first().ok_or("No pages to reconstruct.")?;
                if pages.len() > 120 {
                    return Err("Rebuild up to 120 source pages at a time.".into());
                }
                let mut book = Book {
                    scans: vec![],
                    baseline: Arc::default(),
                    keep_positions: true,
                    w: first.width,
                    h: first.height,
                    margin: (first.width.min(first.height) * 0.085).clamp(10., 54.),
                    blocks: Vec::new(),
                };
                let mut source = dreamlab_pdf_engine::Session::new();
                let source_id = source.open("source.pdf", None, bytes.clone(), None).ok();
                let mut renderer = PageRenderer::new(bytes, Default::default());
                let mut image_bytes = 0usize;
                let mut scan_bytes = 0usize;
                for (i, p) in pages.iter().enumerate() {
                    if tx.send(Message::Progress(i + 1, pages.len())).is_err() {
                        return Err("Cancelled".into());
                    }
                    if !valid_size(p.width) || !valid_size(p.height) {
                        return Err(format!("Unsupported dimensions on page {}.", i + 1));
                    }
                    let scale = (1728. / p.width.max(p.height)).min(3.);
                    let shot = renderer.render(RenderRequest { page: i, scale, ..Default::default() });
                    if let Some(e) = shot.error {
                        return Err(e);
                    }
                    let doc = source_id.and_then(|id| source.get(id));
                    let lines = doc.map(|d| d.text_lines(i)).unwrap_or_default();
                    let backing = doc.map_or(scale, |d| scan::backing_scale(p, &d.page_images(i), scale));
                    let fine = if backing > scale + 0.0001 {
                        let high = renderer.render(RenderRequest { page: i, scale: backing, ..Default::default() });
                        if let Some(e) = high.error {
                            return Err(e);
                        }
                        Some(high)
                    } else {
                        None
                    };
                    let detail = fine.as_ref().map(|v| (&v.rgba[..], v.width as usize, v.height as usize));
                    let blocks = page_blocks(p, &shot.rgba, shot.width as usize, shot.height as usize, scale, i, &lines, detail)?;
                    let image = fine.as_ref().unwrap_or(&shot);
                    let plate = scan::capture(p, image.width as usize, image.height as usize, &image.rgba)?;
                    scan_bytes += plate.data.len();
                    if scan_bytes > scan::MAX_SCAN {
                        return Err("Compressed scans exceed 128 MiB. Rebuild a smaller section.".into());
                    }
                    book.scans.push(plate);
                    if blocks.is_empty() {
                        book.blocks.push(Block { style: Style { anchor: Some((i, [0.; 4])), ..Default::default() }, body: Body::Break });
                    }
                    for b in blocks {
                        if let Body::Picture { rgb, .. } = &b.body {
                            image_bytes += rgb.len();
                        }
                        if image_bytes > LIMIT || book.blocks.len() >= 1800 {
                            return Err("Document too large. Rebuild smaller sections.".into());
                        }
                        book.blocks.push(b);
                    }
                }
                book.baseline = Arc::new(book.blocks.clone());
                Ok(book)
            })();
            let _ = tx.send(Message::Ready(result));
        };
        #[cfg(not(target_arch = "wasm32"))]
        let _ = std::thread::Builder::new().name("dreamflow-document".into()).spawn(work);
        #[cfg(target_arch = "wasm32")]
        work();
        Self { rx, status: tl!("Preparing document…").to_string(), editor: None }
    }
}
pub(super) fn show(app: &mut crate::DreamLabPdfApp, ctx: &egui::Context, index: usize) {
    let Some(flow) = app.views.get_mut(index).and_then(|v| v.flow.as_mut()) else { return };
    let Some(studio) = flow.studio.as_mut() else { return };
    for message in studio.rx.try_iter() {
        match message {
            Message::Progress(n, total) => studio.status = format!("{} {n} / {total}", tl!("Reading page")),
            Message::Ready(Ok(book)) => studio.editor = Some(Editor::new(book)),
            Message::Ready(Err(e)) => studio.status = e,
        }
    }
    let mut action = Action::None;
    egui::Modal::new(egui::Id::new("dreamflow-document")).show(ctx, |ui| {
        if let Some(editor) = studio.editor.as_mut() {
            let size = (ctx.content_rect().size() - egui::vec2(64., 68.)).min(egui::vec2(1390., 960.)).max(egui::vec2(520., 380.));
            ui.set_width(size.x);
            ui.set_height(size.y);
            action = editor.show(ui);
        } else {
            ui.heading("DreamFlow");
            ui.label(&studio.status);
            if ui.button(tl!("Return to scan")).clicked() {
                action = Action::Close
            }
            ctx.request_repaint_after(std::time::Duration::from_millis(100));
        }
    });
    match action {
        Action::None => (),
        Action::Close => flow.studio = None,
        Action::Export => {
            let Some(editor) = studio.editor.as_mut() else { return };
            let result = paginate(&editor.book)
                .and_then(|p| pdf(&editor.book, &p))
                .and_then(|v| app.session.open_new("DreamFlow rebuilt.pdf", Arc::new(v)).map_err(|e| e.to_string()));
            match result {
                Err(e) => editor.error = e,
                Ok(id) => {
                    let Some(doc) = app.session.get(id) else { return };
                    flow.studio = None;
                    app.views.push(crate::DocView::new(id, &doc.info, app.view_defaults));
                    app.active = Some(app.views.len() - 1);
                    app.select_mode(crate::Mode::Read);
                    app.notify_tr("Rebuilt in a new tab. Save a copy, then use DreamFlow to resume editing.");
                }
            }
        }
    }
}

#[cfg(test)]
mod geometry_tests {
    use super::*;

    fn anchored(page: usize, bounds: Bounds, body: Body) -> Block {
        Block { style: Style { anchor: Some((page, bounds)), ..Style::default() }, body }
    }

    fn layout(blocks: Vec<Block>) -> Pages {
        paginate(&Book { scans: vec![], baseline: Arc::default(), w: 400., h: 600., margin: 32., keep_positions: true, blocks }).unwrap()
    }

    #[test]
    fn source_indents_and_vertical_gaps_survive_background_art() {
        let art = anchored(0, [0., 0., 1., 1.], Body::Picture { w: 2, h: 3, points: 400., rgb: Arc::new(vec![235; 18]) });
        let first = anchored(0, [0.25, 0.125, 0.8, 0.2], Body::Text("Heading".into()));
        let last = anchored(0, [0.125, 0.75, 0.8, 0.8], Body::Text("Footer".into()));
        let pages = layout(vec![first, art, last]);
        assert_eq!(pages.locations, [0, 0, 0]);
        for (block, x, y) in [(0, 100., 75.), (2, 50., 450.)] {
            let target = pages.targets.iter().find(|t| t.block == block).unwrap();
            assert_eq!((target.rect[0], target.rect[1]), (x, y));
        }
        let stream = String::from_utf8_lossy(&pages.list[0]);
        assert!(stream.find("/I0 Do").unwrap() < stream.find("BT ").unwrap());
    }

    #[test]
    fn preserve_blank_source_page_and_reset_vertical_position() {
        let pages = layout(vec![
            anchored(0, [0.25, 0.75, 0.8, 0.8], Body::Text("End".into())),
            anchored(1, [0.; 4], Body::Break),
            anchored(2, [0.125, 0.125, 0.8, 0.2], Body::Text("Start".into())),
        ]);
        assert_eq!(pages.locations, [0, 1, 2]);
        assert_eq!(pages.list.len(), 3);
        assert!(pages.list[1].is_empty());
        let last = pages.targets.iter().find(|t| t.block == 2).unwrap();
        assert_eq!((last.page, last.rect[0], last.rect[1]), (2, 50., 75.));
    }
}
#[cfg(test)]
mod order_tests {
    use super::*;
    fn line(b: Bounds, text: &str) -> (Bounds, Block) {
        (b, Block { style: Style::default(), body: Body::Text(text.into()) })
    }
    fn labels(groups: &[(Bounds, Block)]) -> Vec<&str> {
        groups.iter().filter_map(|(_, item)| if let Body::Text(v) = &item.body { Some(v.as_str()) } else { None }).collect()
    }
    #[test]
    fn scan_columns_cross_art_and_keep_footer() {
        let mut g = vec![
            line([0.10, 0.03, 0.9, 0.06], "Title"),
            line([0.54, 0.15, 0.8, 0.17], "R1"),
            line([0.08, 0.151, 0.46, 0.17], "L1"),
            (
                [0.01, 0.18, 0.98, 0.19],
                Block { style: Style::default(), body: Body::Picture { w: 1, h: 1, points: 1., rgb: Arc::new(vec![1, 1, 1]) } },
            ),
            line([0.08, 0.21, 0.40, 0.24], "L2"),
            line([0.55, 0.211, 0.82, 0.24], "R2"),
            line([0.08, 0.28, 0.42, 0.31], "L3"),
            line([0.08, 0.89, 0.23, 0.91], "Footer"),
            line([0.08, 0.92, 0.28, 0.94], "Reference"),
        ];
        columns(&mut g, 1);
        assert_eq!(labels(&g), ["Title", "L1", "L2", "L3", "R1", "R2", "Footer", "Reference"]);
        assert!(g[0].1.style.lane.is_none() && g[7].1.style.lane.is_none());
        assert_eq!(g[4].1.style.lane.unwrap().index, 1);
    }
    #[test]
    fn one_date_and_an_indented_paragraph_do_not_make_columns() {
        let mut g = vec![
            line([0.04, 0.1, 0.5, 0.13], "Statement"),
            line([0.64, 0.1, 0.9, 0.13], "Date"),
            line([0.04, 0.18, 0.88, 0.22], "Text"),
            line([0.65, 0.3, 0.85, 0.32], "Signature"),
        ];
        columns(&mut g, 0);
        assert!(g.iter().all(|(_, v)| v.style.lane.is_none()));
    }
    #[test]
    fn three_columns_restart_at_spanning_heading() {
        let mut g = Vec::new();
        for offset in [0f32, 0.45] {
            g.push(line([0.08, 0.02 + offset, 0.95, 0.06 + offset], "Heading"));
            for y in [0.11 + offset, 0.18 + offset] {
                for (x, name) in [(0.08, "L"), (0.38, "M"), (0.68, "R")] {
                    g.push(line([x, y, x + 0.22, y + 0.02], name));
                }
            }
        }
        columns(&mut g, 0);
        assert_eq!(labels(&g), ["Heading", "L", "L", "M", "M", "R", "R", "Heading", "L", "L", "M", "M", "R", "R"]);
        assert_ne!(g[1].1.style.lane.unwrap().section, g[8].1.style.lane.unwrap().section);
    }
}

#[cfg(test)]
mod text_tests16 {
    use super::super::{Region, ResultPage, ScanWord};
    use super::*;
    fn reconcile(regions: Vec<Region>, words: &[(&str, Bounds)]) -> Vec<Region> {
        let mut page = ResultPage {
            runs: Vec::new(),
            pixels: Vec::new(),
            native: Vec::new(),
            regions,
            ocr_failed: false,
            samples: words.iter().map(|(text, rect)| ScanWord { text: text.to_string(), rect: *rect }).collect(),
            ink: Vec::new(),
            width: 100,
        };
        let info = PageInfo { width: 100., height: 100., label: "1".into(), rotation: 0, crop: [0., 0., 100., 100.] };
        reconcile_text(&mut page, &info, &[], &[], 100, 100);
        page.regions
    }
    #[test]
    fn table_keeps_repeated_values_but_not_double_ocr() {
        let cells = vec![
            Region { kind: Kind::Cell, bounds: [0., 0., 0.5, 1.], text: "Pay total 42".into() },
            Region { kind: Kind::Cell, bounds: [0.5, 0., 1., 1.], text: "42".into() },
        ];
        let out = reconcile(
            cells,
            &[
                ("total", [0.22, 0.09, 0.45, 0.19]),
                ("Pay", [0.03, 0.10, 0.2, 0.2]),
                ("42", [0.01, 0.3, 0.14, 0.4]),
                ("42", [0.012, 0.302, 0.142, 0.402]),
                ("42", [0.6, 0.3, 0.72, 0.4]),
            ],
        );
        assert_eq!(out[0].text, "Pay total\n42");
        assert_eq!(out[1].text, "42");
    }
    #[test]
    fn missed_field_line_becomes_independently_positioned() {
        let field = Region { kind: Kind::Text, bounds: [0., 0., 1., 0.8], text: "Top".into() };
        let out = reconcile(vec![field], &[("Top", [0.1, 0.1, 0.4, 0.2]), ("Second", [0.25, 0.45, 0.7, 0.55])]);
        assert_eq!(out.len(), 2);
        assert_eq!(out[0].text, "Top");
        assert_eq!(out[1].text, "Second");
        assert_eq!(out[1].bounds, [0.25, 0.45, 0.7, 0.55]);
    }
}
