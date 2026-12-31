//! Lossless page backing and position-matched text. Never store an unedited
//! backup of replaced pixels in the layout metadata.
use super::*;
use flate2::{Compression, read::ZlibDecoder, write::ZlibEncoder};
use std::io::Read;
pub(super) const MAX_SCAN: usize = 128 << 20;
fn safe_size(w: usize, h: usize) -> bool {
    (8..=8192).contains(&w) && (8..=8192).contains(&h) && w * h <= 32_000_000
}
fn bounded_scale(width: f32, height: f32, requested: f32) -> f32 {
    let cap = (8192. / width.max(height)).min((31_980_000. / (width * height)).sqrt());
    requested.min(cap)
}
// Match the sampling density of the dominant image, accounting for rotation
// and placement. Small stamps must not cause a huge full-page raster.
pub(super) fn backing_scale(page: &PageInfo, images: &[dreamlab_pdf_engine::PageImage], base: f32) -> f32 {
    let mut requested = base;
    for im in images.iter().filter(|v| !v.is_form) {
        let [a, b, c, d, _, _] = im.matrix;
        let area = (a * d - b * c).abs();
        if area < 0.40 * f64::from(page.width * page.height) {
            continue;
        }
        let density = (f64::from(im.width) / a.hypot(b)).max(f64::from(im.height) / c.hypot(d));
        if density.is_finite() {
            requested = requested.max(density as f32);
        }
    }
    bounded_scale(page.width, page.height, requested)
}
type CellId = Option<(usize, usize)>;
#[derive(Clone, Serialize, Deserialize, PartialEq)]
pub(super) struct Scan {
    pub width: f32,
    pub height: f32,
    pub w: usize,
    pub h: usize,
    #[serde(skip)]
    pub data: Arc<Vec<u8>>,
    drawn: Vec<(usize, CellId, [u8; 3])>,
}
fn compress(rgb: &[u8]) -> Res<Arc<Vec<u8>>> {
    let mut z = ZlibEncoder::new(Vec::new(), Compression::fast());
    z.write_all(rgb).map_err(|e| e.to_string())?;
    z.finish().map(Arc::new).map_err(|e| e.to_string())
}
pub(super) fn capture(p: &PageInfo, w: usize, h: usize, rgba: &[u8]) -> Res<Scan> {
    if !safe_size(w, h) || rgba.len() != w * h * 4 {
        return Err("Unsupported scan dimensions.".into());
    }
    let mut encoder = ZlibEncoder::new(Vec::new(), Compression::fast());
    let mut rgb = Vec::with_capacity(w * 3);
    for row in rgba.chunks_exact(w * 4) {
        rgb.clear();
        for px in row.chunks_exact(4) {
            rgb.extend_from_slice(&px[..3]);
        }
        encoder.write_all(&rgb).map_err(|e| e.to_string())?;
    }
    Ok(Scan { width: p.width, height: p.height, w, h, data: Arc::new(encoder.finish().map_err(|e| e.to_string())?), drawn: vec![] })
}
impl Scan {
    fn decode(&self) -> Option<Vec<u8>> {
        let len = self.w * self.h * 3;
        let mut rgb = Vec::with_capacity(len);
        ZlibDecoder::new(self.data.as_slice()).take(len as u64 + 1).read_to_end(&mut rgb).ok()?;
        (rgb.len() == len).then_some(rgb)
    }
}
pub(super) fn restore(book: &mut Book, mut tail: &[u8]) -> Option<()> {
    if book.scans.len() > 120 {
        return None;
    }
    let mut budget = MAX_SCAN;
    for s in &mut book.scans {
        if !valid_size(s.width) || !valid_size(s.height) || !safe_size(s.w, s.h) || s.drawn.len() > 45000 {
            return None;
        }
        let (payload, next) = read_stream(tail, budget)?;
        budget -= payload.len();
        s.data = Arc::new(payload.to_vec());
        s.decode()?;
        tail = next;
    }
    book.baseline = Arc::new(book.blocks.clone());
    compatible(book).then_some(())
}
pub(super) fn order(book: &Book, page: usize) -> Vec<usize> {
    book.blocks
        .iter()
        .enumerate()
        .filter(|(_, b)| b.style.anchor.is_some_and(|(n, _)| n == page) && !matches!(b.body, Body::Picture { .. } | Body::Break))
        .map(|(i, _)| i)
        .collect()
}
pub(super) fn swap(book: &mut Book, a: usize, b: usize) {
    book.blocks.swap(a, b);
    Arc::make_mut(&mut book.baseline).swap(a, b);
    for s in &mut book.scans {
        for (id, _, _) in &mut s.drawn {
            if *id == a {
                *id = b;
            } else if *id == b {
                *id = a;
            }
        }
    }
}
pub(super) fn compatible(book: &Book) -> bool {
    book.baseline.len() == book.blocks.len()
        && book.blocks.iter().zip(book.baseline.iter()).all(|(a, b)| {
            a.style.anchor == b.style.anchor
                && a.style.anchor.is_some_and(|(n, _)| n < book.scans.len())
                && match (&a.body, &b.body) {
                    (Body::Table(t), Body::Table(u)) => {
                        t.weights == u.weights
                            && t.header == u.header
                            && t.lines == u.lines
                            && t.rows.len() == u.rows.len()
                            && t.rows
                                .iter()
                                .zip(&u.rows)
                                .all(|(x, y)| x.len() == y.len() && x.iter().zip(y).all(|(c, d)| c.joined == d.joined && c.above == d.above))
                    }
                    (Body::Text(_), Body::Text(_)) | (Body::Check(..), Body::Check(..)) => true,
                    _ => a == b,
                }
        })
}
// Estimate local paper and ink from dominant quantized colors. Include
// colored and reversed text, where a grayscale threshold is unreliable.
fn clear(scan: &Scan, raw: &mut Vec<u8>, rect: Bounds, cell: bool) -> Res<[u8; 3]> {
    let [x, y, r, b] = rect;
    let [mut l, mut t, mut right, mut bottom] = pixels([x / scan.width, y / scan.height, r / scan.width, b / scan.height], scan.w, scan.h);
    if cell && right > l + 6 && bottom > t + 6 {
        l += 2;
        t += 2;
        right -= 2;
        bottom -= 2;
    } else if !cell {
        l = l.saturating_sub(2);
        t = t.saturating_sub(2);
        right = (right + 2).min(scan.w);
        bottom = (bottom + 2).min(scan.h);
    }
    if l >= right || t >= bottom {
        return Err("This region has no editable area.".into());
    }
    if (right - l) * (bottom - t) > 4_000_000 {
        return Err("Edit a smaller region or turn off Keep source positions for this large edit.".into());
    }
    let mut bins = vec![[0u32; 4]; 4096];
    for yy in t..bottom {
        for xx in l..right {
            let i = (yy * scan.w + xx) * 3;
            let bin = ((raw[i] as usize >> 4) << 8) | ((raw[i + 1] as usize >> 4) << 4) | (raw[i + 2] as usize >> 4);
            bins[bin][3] += 1;
            for c in 0..3 {
                bins[bin][c] += raw[i + c] as u32;
            }
        }
    }
    let color = |a: &[u32; 4]| std::array::from_fn::<_, 3, _>(|i| (a[i] / a[3].max(1)) as u8);
    let paper = color(bins.iter().max_by_key(|a| a[3]).ok_or("Empty region")?);
    let ink = color(
        bins.iter()
            .filter(|a| a[3] > 0)
            .max_by_key(|a| {
                let c = color(a);
                (0..3).map(|k| u64::from(c[k].abs_diff(paper[k])).pow(2)).sum::<u64>() * u64::from(a[3].min(200))
            })
            .ok_or("No color samples")?,
    );
    *raw = dreamlab_pdf_engine::repair_scan_region(
        std::mem::take(raw),
        scan.w as u32,
        scan.h as u32,
        [l as u32, t as u32, right as u32, bottom as u32],
        paper,
        ink,
    )
    .ok_or("Cannot repair scan region.")?;
    Ok(if ink == paper { [0; 3] } else { ink })
}
pub(super) fn layout(book: &Book) -> Res<Pages> {
    let mut p = Pages { scans: book.scans.clone(), ..Default::default() };
    let mut total = 0;
    for (page, source) in book.scans.iter().enumerate() {
        let (w, h) = (source.width, source.height);
        p.cursor = page;
        p.w = w;
        p.h = h;
        p.list.push(format!("q {w} 0 0 {h} 0 0 cm /S{page} Do Q\n").into_bytes());
        let mut rgb = None;
        let mut drawn = Vec::new();
        for (i, (block, old)) in book.blocks.iter().zip(book.baseline.iter()).enumerate() {
            let Some((n, [x, y, r, b])) = block.style.anchor else { return Err("Missing scan position.".into()) };
            if n != page {
                continue;
            }
            if p.locations.len() != i {
                return Err("Check page order in continuous flow.".into());
            }
            let rect = [w * x, h * y, w * r, h * b];
            let mut put = |area: Bounds, cell: CellId, text: &str, changed: bool, check: Option<bool>| -> Res<()> {
                p.target(area, cell);
                let prev = source.drawn.iter().find(|(j, c, _)| *j == i && *c == cell);
                let edited = prev.is_some() || changed || block.style != old.style;
                let mut s = block.style;
                let [mut left, mut top, mut right, mut bottom] = area;
                p.draw("q\n".into());
                if edited {
                    let ink = if let Some((_, _, c)) = prev {
                        *c
                    } else {
                        if rgb.is_none() {
                            rgb = Some(source.decode().ok_or("Cannot decode original page.")?);
                        }
                        clear(source, rgb.as_mut().ok_or("No page data")?, area, cell.is_some())?
                    };
                    drawn.push((i, cell, ink));
                    let [red, g, blue] = ink.map(|v| f32::from(v) / 255.);
                    p.draw(format!("{red} {g} {blue} rg {red} {g} {blue} RG\n"));
                } else {
                    p.draw("BT 3 Tr ET\n".into());
                }
                if cell.is_some() {
                    left += 2.;
                    right -= 2.;
                    top += 1.;
                    bottom -= 1.;
                }
                if let Some(on) = check {
                    let z = (bottom - top).min(right - left).max(1.);
                    if edited {
                        let yy = h - top - z;
                        p.draw(format!("0.8 w {left} {yy} {z} {z} re S\n"));
                        if on {
                            p.draw(format!(
                                "1.4 w {} {} m {} {} l {} {} l S\n",
                                left + z * 0.15,
                                yy + z * 0.5,
                                left + z * 0.4,
                                yy + z * 0.2,
                                left + z * 0.88,
                                yy + z * 0.8
                            ));
                        }
                    }
                    left += z + 2.;
                }
                if !text.is_empty() {
                    let unicode = text.chars().any(|c| !matches!(c, '\n' | '\r' | '\t') && win_ansi_byte(c).is_none());
                    if unicode && edited {
                        return Err("This edit needs characters outside the current PDF font encoding. Undo to preserve the original text.".into());
                    }
                    if unicode {
                        s.local = None;
                    }
                    let width = (right - left).max(1.);
                    let height = (bottom - top).max(1.);
                    let mut lines: Vec<String> = text.split('\n').map(|s| s.replace('\t', "    ")).collect();
                    if edited && width >= s.size && height > 1.7 * s.size {
                        let wrapped = s.wrap(text, width)?;
                        if wrapped.len() as f32 * s.size * 0.9 <= height {
                            lines = wrapped;
                        }
                    }
                    let step = height / lines.len().max(1) as f32;
                    s.size = s.size.min(step * 1.18);
                    let mut y = top;
                    let align = s.align;
                    for line in lines {
                        let len = s.width(&line, s.size as f64) as f32;
                        let scale = if len > 0. { (width / len).min(if edited { 1. } else { 2. }) } else { 1. };
                        if edited && (scale < 0.55 || s.size < 3.) {
                            return Err("Text exceeds the original space. Clear Keep source positions to reflow it.".into());
                        }
                        let x = left + (width - len * scale).max(0.) * align as f32 * 0.5;
                        s.align = 0;
                        let yy = y + (step - s.size) * 0.5 - s.size * 0.12;
                        p.draw(format!("q {scale} 0 0 1 {x} 0 cm\n"));
                        if unicode {
                            use std::fmt::Write as _;
                            let mut actual = String::from("/Span << /ActualText <FEFF");
                            for code in line.encode_utf16() {
                                let _ = write!(actual, "{code:04X}");
                            }
                            actual.push_str("> >> BDC\n");
                            p.draw(actual);
                        }
                        p.text(s, 0., yy, width, &line)?;
                        if unicode {
                            p.draw("EMC\n".into());
                        }
                        p.draw("Q\n".into());
                        y += step;
                    }
                }
                p.draw("Q\n".into());
                Ok(())
            };
            match (&block.body, &old.body) {
                (Body::Text(v), Body::Text(o)) => put(rect, None, v, v != o, None)?,
                (Body::Check(on, v), Body::Check(..)) => put(rect, None, v, block.body != old.body, Some(*on))?,
                (Body::Table(table), Body::Table(orig)) => {
                    let sum = table.weights.iter().sum::<f32>();
                    let col = |j: usize| rect[0] + (rect[2] - rect[0]) * table.weights[..j].iter().sum::<f32>() / sum;
                    let row = |j: usize| rect[1] + (rect[3] - rect[1]) * j as f32 / table.rows.len() as f32;
                    for (a, cells) in table.rows.iter().enumerate() {
                        for (j, end) in table.spans(a) {
                            if cells[j].above {
                                continue;
                            }
                            let bounds = if let Some([x, y, r, b]) = cells[j].source {
                                if !(0. <= x && x < r && r <= 1. && 0. <= y && y < b && b <= 1.) {
                                    return Err("Invalid source cell.".into());
                                }
                                [x * w, y * h, r * w, b * h]
                            } else {
                                [col(j), row(a), col(end), row(a + table.down(a, j))]
                            };
                            put(bounds, Some((a, j)), &cells[j].text, cells[j] != orig.rows[a][j], None)?;
                        }
                    }
                }
                _ => {}
            }
            p.locations.push(page);
        }
        if let Some(buf) = rgb {
            p.scans[page].data = compress(&buf)?;
        }
        p.scans[page].drawn = drawn;
        total += p.scans[page].data.len();
        if total > MAX_SCAN {
            return Err("Compressed scans exceed 128 MiB.".into());
        }
    }
    if p.locations.len() != book.blocks.len() {
        return Err("Incomplete scan layout.".into());
    }
    p.w = book.w;
    p.h = book.h;
    Ok(p)
}

#[cfg(test)]
mod scan_tests16 {
    use super::*;
    #[test]
    fn high_resolution_limits() {
        assert!(safe_size(2550, 3300));
        assert!(safe_size(4800, 6400));
        assert!(!safe_size(8192, 8192));
        assert!(!safe_size(usize::MAX, 6400));
        for (w, h) in [(612., 792.), (144., 1800.), (1800., 1800.)] {
            let s = bounded_scale(w, h, 100.);
            assert!(safe_size((w * s).ceil() as usize, (h * s).ceil() as usize));
        }
    }
    fn sample() -> Book {
        let mut pixels = [230, 240, 250].repeat(300 * 400);
        for y in 42..55 {
            for x in 33..37 {
                pixels[(y * 300 + x) * 3..(y * 300 + x) * 3 + 3].fill(0);
            }
        }
        let scan = Scan { width: 300., height: 400., w: 300, h: 400, data: compress(&pixels).unwrap(), drawn: vec![] };
        let blocks =
            vec![Block { style: Style { anchor: Some((0, [0.1, 0.1, 0.4, 0.15])), ..Default::default() }, body: Body::Text("Earlier".into()) }];
        Book { scans: vec![scan], baseline: Arc::new(blocks.clone()), blocks, w: 300., h: 400., keep_positions: true, margin: 18. }
    }
    #[test]
    fn reading_order_changes_without_moving_the_ink() {
        let mut b = sample();
        let mut next = b.blocks[0].clone();
        next.style.anchor = Some((0, [0.5, 0.2, 0.9, 0.3]));
        next.body = Body::Text("Later".into());
        b.blocks.push(next);
        b.baseline = Arc::new(b.blocks.clone());
        swap(&mut b, 0, 1);
        let p = paginate(&b).unwrap();
        assert_eq!(p.scans[0].data, b.scans[0].data);
        let ops = String::from_utf8_lossy(&p.list[0]);
        assert!(ops.find("(Later)").unwrap() < ops.find("(Earlier)").unwrap());
        assert!(super::super::restore(&pdf(&b, &p).unwrap()).is_some());
    }
    #[test]
    fn edit_replaces_pixels_and_resume_does_not_duplicate() {
        let mut b = sample();
        let original = paginate(&b).unwrap();
        assert_eq!(original.scans[0].data, b.scans[0].data);
        let untouched = pdf(&b, &original).unwrap();
        assert!(super::super::restore(&untouched).is_some());
        b.blocks[0].body = Body::Text("Revised".into());
        let p = paginate(&b).unwrap();
        let pixels = p.scans[0].decode().unwrap();
        assert!(pixels.chunks_exact(3).all(|rgb| rgb == [230, 240, 250]));
        let data = pdf(&b, &p).unwrap();
        assert!(!data.windows(7).any(|s| s == b"Earlier"));
        let reopened = super::super::restore(&data).unwrap();
        let saved = pdf(&reopened, &paginate(&reopened).unwrap()).unwrap();
        assert_eq!(data.len(), saved.len());
        assert!(data == saved);
        assert_eq!(data.windows(12).filter(|s| *s == b"(Revised) Tj").count(), 1);
    }
    #[test]
    fn preserves_mixed_page_dimensions_and_rejects_overflow() {
        let mut b = sample();
        let mut second = b.scans[0].clone();
        second.width = 400.;
        second.height = 300.;
        second.w = 400;
        second.h = 300;
        b.scans.push(second);
        let p = paginate(&b).unwrap();
        assert_eq!(p.size(1), (400., 300.));
        assert!(super::super::restore(&pdf(&b, &p).unwrap()).is_some());
        b.blocks[0].body = Body::Text("Long text ".repeat(100));
        assert!(paginate(&b).is_err());
    }
}
