//! Replace pixels at source resolution. Never edit a shared image in place.
use super::{EditError, open_source};
use dreamlab_pdf_cos::{Dict, Document, Object, Stream};
use std::sync::Arc;

// Isolate lettering by its color relative to the paper, then interpolate
// across strokes along the shorter of the horizontal and vertical spans.
fn repair(pixels: &mut image::RgbImage, cols: std::ops::Range<u32>, rows: std::ops::Range<u32>, paper: [u8; 3], ink: [u8; 3], grid: bool) {
    let (w, h) = (cols.len(), rows.len());
    let (x0, y0) = (cols.start, rows.start);
    let get = |i: usize| pixels.get_pixel(x0 + (i % w) as u32, y0 + (i / w) as u32).0;
    let delta = |v: [u8; 3]| std::array::from_fn::<_, 3, _>(|k| v[k] as f32 - paper[k] as f32);
    let dot = |a: [f32; 3], b: [f32; 3]| a[0] * b[0] + a[1] * b[1] + a[2] * b[2];
    // Follow broad changes in illumination using the two margins of the
    // line. Ignore samples polluted by letter strokes or another graphic.
    let local_paper = |i: usize| {
        let (u, v) = (i % w, i / w);
        let (lo, hi, t) = if w >= h { (u, (h - 1) * w + u, v as f32 / h as f32) } else { (v * w, v * w + w - 1, u as f32 / w as f32) };
        let (a, b) = (get(lo), get(hi));
        let clean = |c| if dot(delta(c), delta(c)) < 7200. { c } else { paper };
        let (a, b) = (clean(a), clean(b));
        std::array::from_fn::<_, 3, _>(|k| a[k] as f32 * (1. - t) + b[k] as f32 * t)
    };
    let mut mask = vec![false; w * h];
    for (i, flag) in mask.iter_mut().enumerate() {
        let bg = local_paper(i);
        let c = get(i);
        let dir = std::array::from_fn(|k| ink[k] as f32 - bg[k]);
        let len = dot(dir, dir).max(1.);
        let d = std::array::from_fn(|k| c[k] as f32 - bg[k]);
        let fraction = dot(d, dir) / len;
        let err = dot(d, d) - fraction * fraction * len;
        *flag = grid || (fraction > 0.065 && err < 2400. + 0.035 * dot(d, d));
    }
    // Preserve continuous rules running through a line of type, even in
    // the same ink. A table rebuild deliberately replaces its own grid.
    if !grid {
        for (count, n, stride, step) in [(h, w, w, 1), (w, h, 1, w)] {
            if n < 12 {
                continue;
            }
            for j in 0..count {
                let row = (0..n).map(|i| j * stride + i * step);
                if row.clone().filter(|&i| mask[i]).count() * 100 > n * 93 {
                    for i in row {
                        mask[i] = false;
                    }
                }
            }
        }
    }
    let mut best = vec![u32::MAX; w * h];
    let mut fill = vec![paper; w * h];
    if !grid {
        for (count, n, stride, step) in [(h, w, w, 1), (w, h, 1, w)] {
            for j in 0..count {
                let at = |i: usize| j * stride + i * step;
                let mut end = 0;
                while end < n {
                    if !mask[at(end)] {
                        end += 1;
                        continue;
                    }
                    let start = end;
                    while end < n && mask[at(end)] {
                        end += 1;
                    }
                    if start == 0 && end == n {
                        continue;
                    }
                    let sample = |i| {
                        let color = get(at(i));
                        let diff = delta(color);
                        (dot(diff, diff) < 7200.).then_some(color)
                    };
                    let a = start.checked_sub(1).and_then(sample);
                    let b = if end == n { None } else { sample(end) };
                    let left = a.or(b).unwrap_or(paper);
                    let right = b.or(a).unwrap_or(paper);
                    let span = (end - start + 1) as u32;
                    let cost = span * if a.is_none() || b.is_none() { 3 } else { 1 };
                    for k in start..end {
                        let i = at(k);
                        if cost >= best[i] {
                            continue;
                        }
                        best[i] = cost;
                        let t = (k - start + 1) as f32 / span as f32;
                        fill[i] = std::array::from_fn(|c| (left[c] as f32 * (1. - t) + right[c] as f32 * t).round() as u8);
                    }
                }
            }
        }
    }
    for (i, marked) in mask.into_iter().enumerate() {
        if marked {
            pixels.put_pixel(x0 + (i % w) as u32, y0 + (i / w) as u32, image::Rgb(fill[i]));
        }
    }
}

/// Remove lettering inside a validated RGB region while retaining rules and paper texture.
pub fn repair_scan_region(data: Vec<u8>, width: u32, height: u32, [l, t, r, b]: [u32; 4], paper: [u8; 3], ink: [u8; 3]) -> Option<Vec<u8>> {
    if l >= r
        || t >= b
        || r > width
        || b > height
        || u64::from(width) * u64::from(height) > 32_000_000
        || u64::from(r - l) * u64::from(b - t) > 4_000_000
    {
        return None;
    }
    let mut pixels = image::RgbImage::from_raw(width, height, data)?;
    repair(&mut pixels, l..r, t..b, paper, ink, false);
    Some(pixels.into_raw())
}

pub(super) fn apply(
    doc: &mut Document,
    page: usize,
    rect: [f64; 4],
    paper: [u8; 3],
    ink: [u8; 3],
    grid: bool,
    layer: &Arc<Vec<u8>>,
) -> Result<(), EditError> {
    let bad = || EditError::Source("this scan safely. Select a single opaque scan or choose an interactive field".into());
    let [l, b, r, t] = rect;
    if !rect.iter().all(|v| v.is_finite()) || r <= l || t <= b {
        return Err(bad());
    }
    dreamlab_pdf_edit::text::clear_scan_ocr(doc, page, rect)?;
    let p = dreamlab_pdf_model::pages(doc).into_iter().nth(page).ok_or_else(bad)?;
    let dict = |d: &Dict, key: &[u8]| d.get(key).and_then(|o| doc.resolve(o).as_dict().cloned()).unwrap_or_default();
    let mut res = dict(&p.dict, b"Resources");
    let mut xo = dict(&res, b"XObject");
    let images = dreamlab_pdf_edit::page_images(doc, page)?;
    let mut candidates =
        images.iter().filter(|im| !im.is_form && im.rect[0] <= l + 0.1 && im.rect[1] <= b + 0.1 && im.rect[2] >= r - 0.1 && im.rect[3] >= t - 0.1);
    let im = candidates.next().ok_or_else(bad)?;
    if candidates.next().is_some()
        || images.iter().filter(|v| v.name == im.name).count() != 1
        || u64::from(im.width) * u64::from(im.height) > 32_000_000
    {
        return Err(bad());
    }
    let obj = im.object.ok_or_else(bad)?;
    if xo.get(im.name.as_bytes()).and_then(Object::as_ref) != Some(obj) {
        return Err(bad());
    }
    let [a, y, x, d, e, f] = im.matrix;
    let det = a * d - x * y;
    if det.abs() < 0.0001 || !det.is_finite() || !((x.abs() < 0.0001 && y.abs() < 0.0001) || (a.abs() < 0.0001 && d.abs() < 0.0001)) {
        return Err(bad());
    }
    let source = doc.get(obj);
    let Object::Stream(s) = &*source else { return Err(bad()) };
    if [b"SMask".as_slice(), b"Mask", b"ImageMask"].iter().any(|k| s.dict.contains(k)) {
        return Err(bad());
    }
    let (_, file) = dreamlab_pdf_create::image_file(doc, obj).map_err(EditError::Source)?;
    let mut reader = image::ImageReader::new(std::io::Cursor::new(file)).with_guessed_format().map_err(|_| bad())?;
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(im.width);
    limits.max_image_height = Some(im.height);
    limits.max_alloc = Some(192 << 20);
    reader.limits(limits);
    let mut pixels = reader.decode().map_err(|_| bad())?.into_rgb8();
    let (w, h) = pixels.dimensions();
    if (w, h) != (im.width, im.height) {
        return Err(bad());
    }
    let range = |v: f64, z: f64, n: u32| ((v.min(z) * n as f64).floor() as u32).min(n)..((v.max(z) * n as f64).ceil() as u32).min(n);
    let inverse = |u: f64, v: f64| ((d * (u - e) - x * (v - f)) / det, 1. - (a * (v - f) - y * (u - e)) / det);
    let (u0, v0) = inverse(l, b);
    let (u1, v1) = inverse(r, t);
    let cols = range(u0, u1, w);
    let rows = range(v0, v1, h);
    if cols.is_empty() || rows.is_empty() || cols.len() * rows.len() > 12_000_000 {
        return Err(bad());
    }
    repair(&mut pixels, cols, rows, paper, ink, grid);
    let mut id = Dict::new();
    for (key, val) in [("Type", "XObject"), ("Subtype", "Image"), ("ColorSpace", "DeviceRGB")] {
        id.set(key.as_bytes().to_vec(), Object::name(val));
    }
    id.set(b"Width".to_vec(), Object::Int(w.into()));
    id.set(b"Height".to_vec(), Object::Int(h.into()));
    id.set(b"BitsPerComponent".to_vec(), Object::Int(8));
    if let Some(interp) = s.dict.get(b"Interpolate") {
        id.set(b"Interpolate".to_vec(), interp.clone());
    }
    let clean = doc.add(Stream::flate(id, pixels.as_raw()));
    xo.set(im.name.as_bytes().to_vec(), Object::Ref(clean));
    let src = open_source("DreamFlow text", layer)?;
    let (form, _) = dreamlab_pdf_organize::page_as_form(doc, &src, 0)?;
    // Make embedded faces discoverable through page resources too. Reuse an
    // identical program across edits instead of storing one copy per line.
    let form_obj = doc.get(form);
    let Object::Stream(st) = &*form_obj else { return Err(bad()) };
    let sub = |d: &Dict, key: &[u8]| d.get(key).and_then(|o| doc.resolve(o).as_dict().cloned()).unwrap_or_default();
    let mut local = sub(&st.dict, b"Resources");
    let mut fonts = sub(&local, b"Font");
    let mut page_fonts = sub(&res, b"Font");
    let program = |font: &Object| {
        let d = doc.resolve(font).as_dict()?.clone();
        let descriptor = sub(&d, b"FontDescriptor");
        let obj = doc.resolve(descriptor.get(b"FontFile2")?);
        let Object::Stream(file) = &*obj else { return None };
        Some(file.raw.clone())
    };
    for (k, entry) in fonts.clone().iter().filter(|(k, _)| k.starts_with(b"DL")) {
        if let Some(prior) = page_fonts.get(k) {
            if let Some(data) = program(entry)
                && Some(data) == program(prior)
            {
                fonts.set(k.to_vec(), prior.clone());
            }
        } else {
            page_fonts.set(k.to_vec(), entry.clone());
        }
    }
    local.set(b"Font".to_vec(), Object::Dict(fonts));
    let mut revised = st.clone();
    revised.dict.set(b"Resources".to_vec(), Object::Dict(local));
    doc.set(form, revised);
    res.set(b"Font".to_vec(), Object::Dict(page_fonts));
    let mut list = match p.dict.get(b"Contents").map(|o| doc.resolve(o)).as_deref() {
        Some(Object::Array(v)) => v.clone(),
        Some(Object::Stream(_)) => vec![p.dict.get(b"Contents").ok_or_else(bad)?.clone()],
        _ => return Err(bad()),
    };
    // Prior DreamFlow runs are separate streams. Remove a replaced run and its resource.
    let mut partial = false;
    list.retain(|o| {
        let resolved = doc.resolve(o);
        let Object::Stream(st) = &*resolved else { return true };
        let Some(key) = st.dict.name(b"DreamFlowRun").filter(|k| k.starts_with(b"DFRun")) else { return true };
        let Some(boxes) = st.dict.get(b"DFBox").and_then(Object::as_array) else { return true };
        let coords: Vec<_> = boxes.iter().filter_map(Object::as_f64).collect();
        if let [u, v, z, q] = coords.as_slice()
            && l < *z
            && r > *u
            && b < *q
            && t > *v
            && (r.min(*z) - l.max(*u)) > 0.5 * (z - u).min(r - l)
            && (t.min(*q) - b.max(*v)) > 0.5 * (q - v).min(t - b)
        {
            if (r - l) < 0.8 * (z - u) || (t - b) < 0.8 * (q - v) {
                partial = true;
                return true;
            }
            xo.remove(key);
            return false;
        }
        true
    });
    if partial {
        return Err(EditError::Source("only part of an earlier edit. Select the entire paragraph or table".into()));
    }
    let key = (0..100000).map(|i| format!("DFRun{i}")).find(|k| !xo.contains(k.as_bytes())).ok_or_else(bad)?;
    xo.set(key.as_bytes().to_vec(), Object::Ref(form));
    res.set(b"XObject".to_vec(), Object::Dict(xo));
    let mut meta = Dict::new();
    meta.set(b"DreamFlowRun".to_vec(), Object::name(key.as_str()));
    meta.set(b"DFBox".to_vec(), Object::Array(rect.into_iter().map(Object::Real).collect()));
    let draw = format!("\nq 1 0 0 1 {l:.5} {b:.5} cm /{key} Do Q\n");
    list.insert(0, Object::Ref(doc.add(Stream::flate(Dict::new(), b"q\n"))));
    list.push(Object::Ref(doc.add(Stream::flate(Dict::new(), b"\nQ\n"))));
    list.push(Object::Ref(doc.add(Stream::flate(meta, draw.as_bytes()))));
    doc.update_dict(p.obj, |p| {
        p.set(b"Contents".to_vec(), Object::Array(list));
        p.set(b"Resources".to_vec(), Object::Dict(res));
        p.remove(b"Thumb");
    })
    .map_err(|e| EditError::Write(e.to_string()))?;
    doc.require_full_save();
    Ok(())
}
