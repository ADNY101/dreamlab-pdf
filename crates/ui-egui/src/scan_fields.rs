//! Find isolated outlines and blank rules in a bounded page preview. No OCR or file changes.
use dreamlab_pdf_engine::detect::{Candidate, Kind};
use dreamlab_pdf_render::PageInfo;

#[derive(Default)]
pub(crate) struct Scan {
    pub page: Option<usize>,
    pub ready: bool,
    pub hits: Vec<([f32; 4], bool)>,
    pub marked: Vec<[f32; 4]>,
}

impl Scan {
    pub fn candidates(&mut self, page: &PageInfo) -> Vec<Candidate> {
        self.hits
            .drain(..)
            .filter_map(|([l, t, r, b], check)| {
                let a = page.view_to_user(l * page.width, t * page.height);
                let z = page.view_to_user(r * page.width, b * page.height);
                let rect = [a[0].min(z[0]), a[1].min(z[1]), a[0].max(z[0]), a[1].max(z[1])].map(f64::from);
                if !rect.iter().all(|v| v.is_finite()) || rect[2] - rect[0] < 4.0 || rect[3] - rect[1] < 4.0 {
                    return None;
                }
                Some(Candidate { rect, kind: if check { Kind::CheckBox } else { Kind::Text }, name: String::new() })
            })
            .collect()
    }

    pub fn read(&mut self, rgba: &[u8], w: usize, h: usize, scale: f32) {
        self.ready = true;
        self.hits.clear();
        self.marked.clear();
        if !(8..=1800).contains(&w) || !(8..=1800).contains(&h) || rgba.len() != w * h * 4 || !(0.25..=3.0).contains(&scale) {
            return;
        }
        // Estimate the paper tone, including off-white scans. Ignore transparent background.
        let luminance = |p: &[u8]| ((u32::from(p[0]) * 3 + u32::from(p[1]) * 6 + u32::from(p[2])) / 10 + 255 - u32::from(p[3])).min(255) as u8;
        let mut tones = [0usize; 256];
        for p in rgba.chunks_exact(4).step_by(13) {
            tones[usize::from(luminance(p))] += 1;
        }
        let mut total = 0;
        let paper = tones
            .iter()
            .position(|n| {
                total += n;
                total > w * h / 16
            })
            .unwrap_or(255);
        let cutoff = paper.saturating_sub(55).clamp(85, 195) as u8;
        let mut mask: Vec<u8> = rgba.chunks_exact(4).map(|p| u8::from(luminance(p) < cutoff)).collect();
        let mut stack = Vec::new();
        let mut budget = w * h * 3;
        for start in 0..mask.len() {
            if mask[start] != 1 {
                continue;
            }
            let (mut l, mut t, mut r, mut b) = (start % w, start / w, start % w, start / w);
            mask[start] = 2;
            stack.push(start);
            while let Some(i) = stack.pop() {
                let (x, y) = (i % w, i / w);
                l = l.min(x);
                r = r.max(x);
                t = t.min(y);
                b = b.max(y);
                for yy in y.saturating_sub(1)..=(y + 1).min(h - 1) {
                    for xx in x.saturating_sub(1)..=(x + 1).min(w - 1) {
                        let j = yy * w + xx;
                        if mask[j] == 1 {
                            mask[j] = 2;
                            stack.push(j);
                        }
                    }
                }
            }
            let (dx, dy) = (r - l + 1, b - t + 1);
            let (width, height) = (dx as f32 / scale, dy as f32 / scale);
            if width < 6.0 || dx < 5 || height > 58.0 || dx * 10 > w * 9 {
                continue;
            }
            let rule = width >= 42.0 && height <= 3.0 + width * 0.018 && dx > dy * 10;
            let check = (6.0..=27.0).contains(&width) && (0.78..=1.28).contains(&(width / height));
            if !rule && !check && !(width >= 40.0 && height >= 11.0) {
                continue;
            }
            if rule {
                let rise = (16.0 * scale).round() as usize;
                if t <= rise + 1 {
                    continue;
                }
                b = t - 1;
                t -= rise;
            }
            let area = dx * (b - t + 1);
            if area > budget {
                break;
            }
            budget -= area;
            let ink = |x: usize, y: usize| mask[y * w + x] != 0;
            if !rule {
                // Reject letters and decorative marks unless all four sides are present.
                if check {
                    let reach = (dy.min(dx) / 7).max(1);
                    let corners = [(l, t), (l, b), (r, t), (r, b)];
                    if !corners.iter().all(|&(x, y)| {
                        (x.saturating_sub(reach).max(l)..=(x + reach).min(r))
                            .any(|xx| (y.saturating_sub(reach).max(t)..=(y + reach).min(b)).any(|yy| ink(xx, yy)))
                    }) {
                        continue;
                    }
                }
                let band = (dy.min(dx) / 4).max(1);
                let rows = (t..=b).filter(|&y| (0..band).any(|d| ink(l + d, y)) && (0..band).any(|d| ink(r - d, y))).count();
                let cols = (l..=r).filter(|&x| (0..band).any(|d| ink(x, t + d)) && (0..band).any(|d| ink(x, b - d))).count();
                if rows * 10 < dy * 8 || cols * 10 < dx * 8 {
                    continue;
                }
            }
            let pad = if rule { 1 } else { (dy.min(dx) / 5).max(2) };
            let mut dark = 0;
            for y in t + pad..=b.saturating_sub(pad) {
                dark += (l + pad..=r.saturating_sub(pad)).filter(|&x| ink(x, y)).count();
            }
            if dark > area / 100 {
                if check && dark < area / 3 && self.marked.len() < 256 {
                    self.marked.push([l as f32 / w as f32, t as f32 / h as f32, (r + 1) as f32 / w as f32, (b + 1) as f32 / h as f32]);
                }
                continue;
            }
            self.hits.push(([l as f32 / w as f32, t as f32 / h as f32, (r + 1) as f32 / w as f32, (b + 1) as f32 / h as f32], check));
            if self.hits.len() >= 256 {
                break;
            }
        }
    }
}
