//! Fill & Sign in the real shell (egui_kittest): text, marks, date and a drawn signature.

use dreamlab_pdf_ui_egui::fill_sign::{FillTool, SavedSig};
use dreamlab_pdf_ui_egui::{Dialog, DreamLabPdfApp, QuickTool};
use egui::{Pos2, pos2};
use egui_kittest::Harness;
use egui_kittest::kittest::Queryable;

const FIXTURE: &[u8] = b"%PDF-1.7
1 0 obj << /Type /Catalog /Pages 2 0 R >> endobj
2 0 obj << /Type /Pages /Kids [3 0 R] /Count 1 /MediaBox [0 0 300 400] >> endobj
3 0 obj << /Type /Page /Parent 2 0 R >> endobj
trailer << /Root 1 0 R >>
%%EOF";

/// Tests that render pixels (`h.render()`) take this first, so only one wgpu device compiles
/// shaders at a time: WARP's ARM64 pixel-shader JIT crashes when two do (see `tests/view.rs`).
/// Declared before the harness, so it is released after the device is dropped.
static GPU: std::sync::Mutex<()> = std::sync::Mutex::new(());

fn gpu() -> std::sync::MutexGuard<'static, ()> {
    // A test that panicked while holding it leaves nothing to clean up.
    GPU.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
}

fn harness() -> Harness<'static, DreamLabPdfApp> {
    harness_bytes(FIXTURE)
}

#[test]
fn studio_tools_round_trip() {
    let mut h = harness_bytes(
        b"%PDF-1.7
1 0 obj << /Type /Catalog /Pages 2 0 R >> endobj
2 0 obj << /Type /Pages /Kids [3 0 R] /Count 1 /MediaBox [0 0 300 400] >> endobj
3 0 obj << /Type /Page /Parent 2 0 R /Resources << /Font << /F1 << /Type /Font /Subtype /Type1 /BaseFont /Helvetica >> >> >> /Contents 4 0 R >> endobj
4 0 obj << /Length 43 >> stream
BT /F1 12 Tf 20 340 Td (45.25 29.00) Tj ET
endstream
endobj
trailer << /Root 1 0 R >>
%%EOF",
    );
    fn press(h: &mut Harness<'static, DreamLabPdfApp>, label: &str) {
        for _ in 0..200 {
            h.run_steps(2);
            if h.query_by_label(label).is_some() {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(15));
        }
        assert!(h.query_by_label(label).is_some(), "missing {label}");
        h.get_by_label(label).click();
        h.run_steps(5);
    }
    let src = h.state().views[0].id;
    for label in ["DreamLab Studio", "Read this page"] {
        press(&mut h, label);
    }
    h.get_by_label("2 amounts   ·   74.25");
    for label in ["DreamCommand", "Duplicate last page", "Preview steps", "Run steps"] {
        press(&mut h, label);
    }
    assert_eq!(h.state().session.get(src).unwrap().info.pages.len(), 2);
    press(&mut h, "Undo command");
    assert_eq!(h.state().session.get(src).unwrap().info.pages.len(), 1);
    press(&mut h, "DreamRead");
    for _ in 0..200 {
        h.run_steps(3);
        if h.query_by_label("Read aloud").is_some() {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    #[cfg(windows)]
    h.get_by_label("Read aloud");
    press(&mut h, "DreamCapture");
    #[cfg(windows)]
    h.get_by_label("Pair phone");
    h.get_by_label("Import photos");
    h.get_by_label("From clipboard");
    h.get_by_label("Straighten a copy");
    for label in [
        "DreamTime",
        #[cfg(windows)]
        "Keep manual snapshots in memory only",
        "Capture snapshot",
        "Open snapshot copy",
        "DreamSpace",
        "Add current page",
        "Open infinite canvas",
        "Fit all",
        "Tidy grid",
        "Order by rows",
        "Close canvas",
        "Create combined copy",
    ] {
        press(&mut h, label);
    }
    assert_eq!(h.state().views.len(), 3);
    for label in ["DreamGuard", "Inspect document", "Create sharing copy", "Open reviewed copy", "DreamErase", "Preview cleanup", "Open cleaned page"]
    {
        press(&mut h, label);
    }
    assert_eq!(h.state().views.len(), 5);
    assert_eq!(h.state().session.get(src).unwrap().info.pages.len(), 1);
    press(&mut h, "Close studio");
}

#[cfg(windows)]
#[test]
#[ignore = "Use only a fresh test profile"]
fn studio_save_versions_across_restart() {
    let dir = std::path::PathBuf::from(std::env::var_os("DREAMLAB_TEST_PROFILE").unwrap());
    assert_eq!(std::env::var_os("LOCALAPPDATA").unwrap(), dir.as_os_str());
    assert!(dir.file_name().unwrap().to_string_lossy().starts_with("dreamfill-test-"));
    let path = dir.join("version-check.pdf");
    assert!(!path.exists());
    let name = path.to_string_lossy().to_string();
    let mut h = harness();
    for label in ["DreamLab Studio", "DreamTime", "Keep a version on each save in this tab"] {
        h.get_by_label(label).click();
        h.run_steps(5);
    }
    let id = h.state().views[0].id;
    h.state_mut().session.apply(id, dreamlab_pdf_engine::Edit::DuplicatePages { pages: vec![0] }).unwrap();
    h.state_mut().save_override = Some(name.clone());
    assert!(h.state_mut().save_active(dreamlab_pdf_ui_egui::SaveTarget::InPlace));
    drop(h);
    let mut h = harness();
    h.state_mut().open_bytes("version-check.pdf", Some(name), std::fs::read(&path).unwrap()).unwrap();
    h.run_steps(5);
    for label in ["DreamLab Studio", "DreamTime", "Open snapshot copy"] {
        h.get_by_label(label).click();
        h.run_steps(5);
    }
    assert_eq!(h.state().views.len(), 3);
    let copy = h.state().session.get(h.state().active_ids().unwrap().1).unwrap();
    assert_eq!(copy.info.pages.len(), 2);
    assert!(copy.dirty && copy.path.is_none());
}

#[test]
fn studio_mirror_requires_approval() {
    let form = |value: &str| {
        format!(
            "%PDF-1.7
1 0 obj << /Type /Catalog /Pages 2 0 R /AcroForm << /Fields [4 0 R] >> >> endobj
2 0 obj << /Type /Pages /Kids [3 0 R] /Count 1 /MediaBox [0 0 300 400] >> endobj
3 0 obj << /Type /Page /Parent 2 0 R /Annots [4 0 R] >> endobj
4 0 obj << /Type /Annot /Subtype /Widget /FT /Tx /T (Email) /V ({value}) /P 3 0 R /Rect [20 330 240 355] >> endobj
trailer << /Root 1 0 R >>
%%EOF"
        )
        .into_bytes()
    };
    let mut h = harness_bytes(&form("old"));
    h.state_mut().open_bytes("source.pdf", None, form("new")).unwrap();
    let value = |h: &Harness<'static, DreamLabPdfApp>| h.state().session.get(h.state().views[0].id).unwrap().form[0].value.clone();
    h.run_steps(5);
    for label in ["DreamLab Studio", "DreamMirror", "Find matches"] {
        h.get_by_label(label).click();
        h.run_steps(5);
    }
    assert_eq!(value(&h), ["old"]);
    h.get_by_label_contains("Email   ·").click();
    h.run_steps(4);
    h.get_by_label("Apply selected (1)").click();
    h.run_steps(5);
    assert_eq!(value(&h), ["new"]);
    h.get_by_label("Undo last sync").click();
    h.run_steps(5);
    assert_eq!(value(&h), ["old"]);
}

fn harness_bytes(fixture: &[u8]) -> Harness<'static, DreamLabPdfApp> {
    let fixture = fixture.to_vec();
    let mut h = Harness::builder().with_size(egui::vec2(1400.0, 900.0)).build_eframe(move |_cc| {
        let mut app = DreamLabPdfApp::new();
        app.set_option("language", "en").unwrap();
        app.open_bytes("form.pdf", None, fixture.clone()).unwrap();
        app.set_option("left", "closed").unwrap();
        app.set_option("zoom", "150").unwrap();
        app.set_option("author", "Ada").unwrap();
        app
    });
    h.run_steps(5);
    h
}

fn at(h: &Harness<'static, DreamLabPdfApp>, x: f32, y: f32) -> Pos2 {
    let s = h.state();
    let page = &s.session.get(s.views[0].id).unwrap().info.pages[0];
    let xf = dreamlab_pdf_ui_egui::canvas::PageXform {
        rect: s.views[0].page_screen_rect(0).expect("on screen"),
        rot: s.views[0].rotation,
        pw: page.width,
        ph: page.height,
    };
    let p = page.user_to_view(x, y);
    xf.norm_to_screen(p[0] / xf.pw, p[1] / xf.ph)
}

/// The screen point `dx` points right and `dy` points up, as displayed, from the user-space point
/// (`x`, `y`): unlike `at`, offsets don't turn with the page's /Rotate.
fn shown(h: &Harness<'static, DreamLabPdfApp>, x: f32, y: f32, dx: f32, dy: f32) -> Pos2 {
    let s = h.state();
    let page = &s.session.get(s.views[0].id).unwrap().info.pages[0];
    let xf = dreamlab_pdf_ui_egui::canvas::PageXform {
        rect: s.views[0].page_screen_rect(0).expect("on screen"),
        rot: s.views[0].rotation,
        pw: page.width,
        ph: page.height,
    };
    let p = page.user_to_view(x, y);
    xf.norm_to_screen((p[0] + dx) / xf.pw, (p[1] - dy) / xf.ph)
}

fn click(h: &mut Harness<'static, DreamLabPdfApp>, x: f32, y: f32) {
    let p = at(h, x, y);
    h.hover_at(p);
    h.run_steps(1);
    h.drag_at(p);
    h.run_steps(1);
    h.drop_at(p);
    h.run_steps(3);
}

fn items(h: &Harness<'static, DreamLabPdfApp>) -> Vec<(String, Option<String>)> {
    let s = h.state();
    let mut v: Vec<_> = s.session.get(s.views[0].id).unwrap().info.annotations.iter().map(|a| (a.subtype.clone(), a.contents.clone())).collect();
    v.sort();
    v
}

/// Page rasters arrive from the render worker independently of kittest's virtual frames.
fn rendered_ink(h: &mut Harness<'static, DreamLabPdfApp>, x: f32, y: f32) -> image::RgbaImage {
    for _ in 0..50 {
        h.run_steps(2);
        let p = at(h, x, y);
        let pixels = h.render().unwrap();
        if pixels.get_pixel(p.x as u32, p.y as u32).0[..3].iter().all(|v| *v < 60) {
            return pixels;
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    panic!("signature ink did not render at ({x}, {y})");
}

fn fixture(resources: &str, stream: &str, last: &[u8], rotation: u16) -> Vec<u8> {
    let dims = if rotation % 180 == 90 { "400 300" } else { "300 400" };
    use std::io::Write;
    let mut out = b"%PDF-1.7\n".to_vec();
    let mut offsets = vec![];
    for (n, body) in [
        b"<< /Type /Catalog /Pages 2 0 R >>".to_vec(),
        b"<< /Type /Pages /Count 1 /Kids [3 0 R] >>".to_vec(),
        format!("<< /Type /Page /Parent 2 0 R /Rotate {rotation} /MediaBox [0 0 {dims}] /Resources << {resources} >> /Contents 4 0 R >>")
            .into_bytes(),
        format!("<< /Length {} >>\nstream\n{stream}\nendstream", stream.len()).into_bytes(),
        last.to_vec(),
    ]
    .iter()
    .enumerate()
    {
        offsets.push(out.len());
        writeln!(out, "{} 0 obj", n + 1).unwrap();
        out.extend(body);
        out.extend(b"\nendobj\n");
    }
    let start = out.len();
    out.extend(b"xref\n0 6\n0000000000 65535 f \n");
    for pos in offsets {
        writeln!(out, "{pos:010} 00000 n ").unwrap();
    }
    write!(out, "trailer\n<< /Size 6 /Root 1 0 R >>\nstartxref\n{start}\n%%EOF").unwrap();
    out
}
#[test]
#[ignore = "Requires a local OCR recognizer such as the Windows English language pack"]
fn dreamflow_complex_scan_preserves_art_and_reading_order() {
    use dreamlab_pdf_render::{PageRenderer, RenderRequest};
    use std::sync::Arc;
    // Flatten the artwork and text into one RGB image. There is no embedded
    // text or object order for the reconstructor to copy from the input.
    let design = fixture(
        "/Font << /F1 5 0 R >>",
        "0.97 0.98 1 rg 0 0 300 400 re f
        0.15 0.27 0.63 rg 0 0 9 400 re f
        0.15 0.60 0.58 rg 25 326 250 3 re f
        0.72 0.78 0.86 rg 149 204 1 102 re f
        0 0 0 rg BT /F1 17 Tf 25 345 Td (Department summary) Tj ET
        BT /F1 10 Tf 25 290 Td (Planning starts here.) Tj 0 -13 Td (Review every report.) Tj 0 -13 Td (Collect the receipts.) Tj ET
        BT /F1 10 Tf 164 290 Td (Next steps for staff.) Tj 0 -13 Td (Record each request.) Tj 0 -13 Td (Submit it by Friday.) Tj ET
        0.84 0.92 0.97 rg 22 18 256 24 re f
        0 0 0 rg BT /F1 11 Tf 32 26 Td (Archive this copy for your records.) Tj ET",
        b"<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>",
        0,
    );
    let raster = |pdf| PageRenderer::new(pdf, Default::default()).render(RenderRequest { page: 0, scale: 6., ..Default::default() });
    let design = raster(Arc::new(design));
    assert!(design.error.is_none());
    let mut photo = format!(
        "<< /Type /XObject /Subtype /Image /Width {} /Height {} /ColorSpace /DeviceRGB /BitsPerComponent 8 /Length {} >>\nstream\n",
        design.width,
        design.height,
        design.rgba.len() / 4 * 3
    )
    .into_bytes();
    for px in design.rgba.chunks_exact(4) {
        photo.extend_from_slice(&px[..3]);
    }
    photo.extend_from_slice(b"\nendstream");
    let scan = fixture("/XObject << /Scan 5 0 R >>", "q 300 0 0 400 0 0 cm /Scan Do Q", &photo, 0);
    let mut h = harness_bytes(&scan);
    let before = raster(Arc::new(scan));
    assert_eq!((before.width, before.height), (1800, 2400));
    h.get_by_label("DreamFlow").click();
    h.run_steps(6);
    h.get_by_label("Rebuild document").click();
    for _ in 0..400 {
        h.run_steps(2);
        if h.query_by_label("Create editable PDF").is_some() {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    // Allow the modal to finish laying out before targeting its toolbar.
    h.run_steps(8);
    h.get_by_label("Reading order").click();
    h.run_steps(5);
    h.get_by_label("Earlier");
    h.get_by_label("Later");
    h.get_by_label("Reading order").click();
    h.run_steps(4);
    h.get_by_label("Create editable PDF").click();
    h.run_steps(10);
    let id = h.state().active_ids().unwrap().1;
    let doc = h.state().session.get(id).unwrap();
    assert!(doc.dirty && doc.info.pages.len() == 1);
    let rebuilt = h.state().session.save_bytes(id).unwrap();
    assert!(rebuilt.windows(b"/Width 1800 /Height 2400".len()).any(|s| s == b"/Width 1800 /Height 2400"));
    if let Some(path) = std::env::var_os("DREAMLAB_RELEASE_FIXTURE") {
        std::fs::write(std::path::PathBuf::from(path).join("Rebuilt-Columns.pdf"), rebuilt.as_slice()).unwrap();
    }
    // Inspect emitted operators, since plain-text extractors often sort by
    // baseline across both columns. Do not count words in editing metadata.
    let mut emitted = String::new();
    for line in rebuilt.split(|b| *b == b'\n').filter(|s| s.windows(3).any(|w| w == b" Tj")) {
        emitted.push_str(&String::from_utf8_lossy(line).to_ascii_lowercase());
        emitted.push('\n');
    }
    let mut next = 0;
    for word in ["department", "planning", "review", "collect", "next", "record each", "submit", "archive"] {
        assert_eq!(emitted.matches(word).count(), 1, "{word} missing or repeated in {emitted}");
        let at = emitted.find(word).unwrap();
        assert!(at >= next, "{word} out of order in {emitted}");
        next = at + word.len();
    }
    let after = raster(rebuilt);
    assert!(before.error.is_none() && after.error.is_none());
    assert_eq!((before.width, before.height), (after.width, after.height));
    let mut total = 0u64;
    let mut changed = 0usize;
    for (a, b) in before.rgba.chunks_exact(4).zip(after.rgba.chunks_exact(4)) {
        let delta = [0, 1, 2].map(|c| a[c].abs_diff(b[c]));
        total += delta.iter().map(|v| u64::from(*v)).sum::<u64>();
        changed += usize::from(delta.iter().any(|x| *x > 20));
    }
    let count = (before.rgba.len() / 4) as f64;
    assert!(total as f64 / (3. * count) < 1.5 && changed as f64 / count < 0.015, "RGB error {total}, changed pixels {changed} / {count}");
    let saved = h.state().session.save_bytes(id).unwrap();
    let mut reopened = harness_bytes(&saved);
    reopened.get_by_label("DreamFlow").click();
    reopened.run_steps(6);
    reopened.get_by_label("Resume document").click();
    for _ in 0..400 {
        reopened.run_steps(2);
        if reopened.query_by_label("Reading order").is_some() {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    reopened.run_steps(8);
    reopened.get_by_label("Create editable PDF").click();
    reopened.run_steps(12);
    let doc = reopened.state().session.get(reopened.state().active_ids().unwrap().1).unwrap();
    assert!(doc.dirty && doc.bytes.as_slice() == saved.as_slice(), "Reopening changed the page backing or text order");
}

#[test]
#[ignore = "Requires a local OCR recognizer such as the Windows English language pack"]
fn dreamflow_image_page_round_trip() {
    use dreamlab_pdf_render::{PageRenderer, RenderRequest};
    fn pdf(resources: &str, stream: &str, last: &[u8]) -> Vec<u8> {
        fixture(resources, stream, last, 0)
    }
    let source = pdf(
        "/Font << /F1 5 0 R >>",
        "BT /F1 18 Tf 25 350 Td (Project report) Tj ET
    BT /F1 10 Tf 25 320 Td (Monthly expenses) Tj ET
    0.9 w 25 204 250 84 re S 25 232 m 275 232 l S 25 260 m 275 260 l S 175 204 m 175 288 l S
    BT /F1 12 Tf 35 270 Td (Item) Tj 150 0 Td (Amount) Tj ET
    BT /F1 12 Tf 35 242 Td (Paper) Tj 150 0 Td (120) Tj ET
    BT /F1 12 Tf 35 214 Td (Supplies) Tj ET
    25 160 14 14 re S BT /F1 11 Tf 48 162 Td (Approved) Tj ET
    155 160 14 14 re S 1 w 158 167 m 161 164 l 166 171 l S BT /F1 11 Tf 178 162 Td (Draft) Tj ET
    BT /F1 10 Tf 25 134 Td (Review the expenses before sending this report.) Tj
    0 -13 Td (Keep the original receipts with your records.) Tj ET
    0.24 0.21 0.78 rg 25 79 m 39 94 l 53 79 l 39 64 l h f",
        b"<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>",
    );
    let mut renderer = PageRenderer::new(std::sync::Arc::new(source), Default::default());
    let shot = renderer.render(RenderRequest { page: 0, scale: 3.0, ..Default::default() });
    let pixels: Vec<_> = shot.rgba.chunks_exact(4).map(|p| p[0]).collect();
    let mut image = format!(
        "<< /Type /XObject /Subtype /Image /Width {} /Height {} /ColorSpace /DeviceGray /BitsPerComponent 8 /Length {} >>\nstream\n",
        shot.width,
        shot.height,
        pixels.len()
    )
    .into_bytes();
    image.extend(pixels);
    image.extend(b"\nendstream");
    let bytes = pdf("/XObject << /Scan 5 0 R >>", "q 300 0 0 400 0 0 cm /Scan Do Q", &image);
    let mut h = harness_bytes(&bytes);
    h.get_by_label("DreamFlow").click();
    for _ in 0..500 {
        h.run_steps(2);
        if h.query_by_label_contains("Table cells").is_some() {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    h.run_steps(3);
    let capture = |h: &mut Harness<'_, DreamLabPdfApp>, name: &str| {
        if let Some(dir) = std::env::var_os("DREAMLAB_LAYOUT_SNAPSHOTS") {
            h.render().unwrap().save(std::path::PathBuf::from(&dir).join(format!("{name}.png"))).unwrap();
            std::fs::write(std::path::PathBuf::from(dir).join("DreamFlow-sample.pdf"), &bytes).unwrap();
        }
    };
    capture(&mut h, "Flow");
    assert!(h.query_by_label_contains("OCR unavailable").is_none());
    h.get_by_label_contains("6   Table cells");
    h.get_by_label("Create form fields").click();
    h.run_steps(3);
    assert!(h.state().session.get(h.state().views[0].id).unwrap().form.is_empty());
    click(&mut h, 65.0, 355.0);
    h.get_by_label("Edit text");
    capture(&mut h, "FlowEdit");
    h.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::A);
    h.event(egui::Event::Text("Annual report".into()));
    h.run_steps(2);
    h.get_by_label("Apply edit").click();
    h.run_steps(6);
    click(&mut h, 213.0, 246.0);
    h.get_by_label("Edit cell");
    capture(&mut h, "FlowCell");
    h.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::A);
    h.event(egui::Event::Text("350".into()));
    h.run_steps(2);
    h.get_by_label("Apply edit").click();
    h.run_steps(5);
    click(&mut h, 32.0, 167.0);
    click(&mut h, 162.0, 167.0);
    let saved = h.state().session.save_bytes(h.state().views[0].id).unwrap();
    if let Some(dir) = std::env::var_os("DREAMLAB_LAYOUT_SNAPSHOTS") {
        std::fs::write(std::path::PathBuf::from(dir).join("DreamFlow-edited.pdf"), saved.as_slice()).unwrap();
    }
    let mut h = harness_bytes(&saved);
    let fields = &h.state().session.get(h.state().views[0].id).unwrap().form;
    assert_eq!(fields.len(), 4);
    assert!(fields.iter().any(|f| f.value == ["Annual report"]));
    assert!(fields.iter().any(|f| f.value == ["350"]));
    assert!(fields.iter().any(|f| f.value == ["Yes"]));
    for _ in 0..18 {
        std::thread::sleep(std::time::Duration::from_millis(15));
        h.run_steps(2);
    }
    capture(&mut h, "FlowReopen");
    click(&mut h, 32.0, 167.0);
    assert!(h.state().session.get(h.state().views[0].id).unwrap().form.iter().all(|f| f.value != ["Yes"]));
    h.get_by_label("DreamFlow").click();
    for _ in 0..500 {
        h.run_steps(2);
        if h.query_by_label("Select missed area").is_some() {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    h.get_by_label("Create form fields").click();
    h.run_steps(3);
    h.get_by_label("Select missed area").click();
    h.run_steps(3);
    click(&mut h, 25.0, 135.0);
    click(&mut h, 170.0, 115.0);
    h.get_by_label("Edit text");
    h.event(egui::Event::Text("Reviewed".into()));
    h.run_steps(2);
    h.get_by_label("Apply edit").click();
    h.run_steps(5);
    assert!(h.state().session.get(h.state().views[0].id).unwrap().form.iter().any(|f| f.value == ["Reviewed"]));
    let mut h = harness_bytes(&bytes);
    h.get_by_label("DreamFlow").click();
    for _ in 0..500 {
        h.run_steps(2);
        if h.query_by_label("Select missed area").is_some() {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    h.run_steps(4);
    h.get_by_label("Create form fields").click();
    h.run_steps(3);
    click(&mut h, 58., 137.);
    h.get_by_label("Reflow paragraph").click();
    h.run_steps(4);
    capture(&mut h, "ParagraphBefore");
    h.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::A);
    let replacement = "Review all expenses with the project lead before sending this report. Keep the original receipts and attach a copy of each one for the accounting team.";
    h.event(egui::Event::Text(replacement.into()));
    h.run_steps(4);
    capture(&mut h, "Paragraph");
    h.get_by_label("Apply edit").click();
    h.run_steps(6);
    click(&mut h, 213., 246.);
    h.get_by_label("Restructure table").click();
    h.run_steps(4);
    for label in ["Insert column", "Delete column", "Insert row", "Delete row", "Insert row", "Insert column", "Equal widths"] {
        h.get_by_label(label).click();
        h.run_steps(4);
    }
    click(&mut h, 235., 236.);
    h.event(egui::Event::Text("Paid".into()));
    h.run_steps(4);
    h.key_press(egui::Key::Tab);
    h.run_steps(3);
    h.event(egui::Event::Text("Mileage".into()));
    h.run_steps(4);
    capture(&mut h, "Grid");
    h.get_by_label("Apply edit").click();
    h.run_steps(6);
    let saved = h.state().session.save_bytes(h.state().views[0].id).unwrap();
    if let Some(dir) = std::env::var_os("DREAMLAB_LAYOUT_SNAPSHOTS") {
        std::fs::write(std::path::PathBuf::from(dir).join("Layout-edited.pdf"), saved.as_slice()).unwrap();
    }
    let h = harness_bytes(&saved);
    let fields = &h.state().session.get(h.state().views[0].id).unwrap().form;
    assert_eq!(fields.len(), 13);
    let para = fields.iter().find(|f| f.value == [replacement]).unwrap();
    assert!(para.da.contains("/Helv") && !para.da.contains(" 0 Tf"), "{}", para.da);
    assert!(para.widgets[0].rect[3] - para.widgets[0].rect[1] > 32.);
    for value in [replacement, "Paid", "120", "Paper", "Mileage"] {
        assert!(fields.iter().any(|f| f.value == [value]), "missing {value}");
    }
    let mut h = harness_bytes(&bytes);
    let id = h.state().views[0].id;
    h.state_mut()
        .session
        .apply(
            id,
            dreamlab_pdf_engine::Edit::InsertPagesFrom { name: "scan.pdf".into(), bytes: std::sync::Arc::new(bytes.clone()), pages: None, at: 1 },
        )
        .unwrap();
    let original = h.state().session.save_bytes(id).unwrap();
    let mut h = harness_bytes(&original);
    let start = |h: &mut Harness<'_, DreamLabPdfApp>, label: &str| {
        h.get_by_label("DreamFlow").click();
        h.run_steps(6);
        h.get_by_label(label).click();
        for _ in 0..300 {
            h.run_steps(2);
            if h.query_by_label("Create editable PDF").is_some() {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        for _ in 0..16 {
            h.run_steps(2);
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
    };
    start(&mut h, "Rebuild document");
    capture(&mut h, "Book");
    h.get_by_label("Keep source positions").click();
    h.run_steps(5);
    h.get_by_label("Add paragraph").click();
    h.run_steps(5);
    h.get_by_role(egui::accesskit::Role::MultilineTextInput).click();
    h.run_steps(3);
    let narrative = "The team reviewed this month's supply costs and confirmed that all receipts were included. Each department will submit its updated estimates before Friday. The figures below reflect purchases already recorded, with additional space for pending items.\n\nThe next review will cover equipment, travel and training. Team leads should add a short explanation for any change to the forecast and list the expected payment date.\n\nFor each purchase, record the item, amount and approval status in the table. Keep a copy of the invoice with the original request. If the order is still open, leave the amount blank until the vendor confirms the total.\n\nThe following schedule includes both approved items and draft estimates. Please check the totals before sending the report to accounting. The final copy should include the review date and the name of the department responsible for each expense.";
    h.event(egui::Event::Text(narrative.into()));
    h.run_steps(6);
    for _ in 0..8 {
        if h.query_by_label("Merge right").is_some() {
            break;
        }
        h.get_by_label("›").click();
        h.run_steps(5);
    }
    capture(&mut h, "BookTable");
    for label in ["Add row", "Add column", "Merge right", "Split cell", "Merge right"] {
        h.get_by_label(label).click();
        h.run_steps(5);
    }
    for _ in 0..22 {
        h.run_steps(2);
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    let target = pos2(855., 325.);
    h.hover_at(target);
    h.run_steps(2);
    h.drag_at(target);
    h.run_steps(2);
    h.drop_at(target);
    h.run_steps(5);
    h.event(egui::Event::Text("Mileage".into()));
    h.run_steps(3);
    h.key_press(egui::Key::Tab);
    h.run_steps(4);
    h.event(egui::Event::Text("Pending review".into()));
    h.run_steps(4);
    for _ in 0..18 {
        h.run_steps(2);
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    capture(&mut h, "Rebuilt");
    h.get_by_label("Create editable PDF").click();
    h.run_steps(8);
    let new = h.state().active_ids().unwrap().1;
    let doc = h.state().session.get(new).unwrap();
    assert!(doc.dirty && doc.info.pages.len() >= 3, "{} dirty {} pages {}", doc.name, doc.dirty, doc.info.pages.len());
    let saved = h.state().session.save_bytes(new).unwrap();
    let mut renderer = PageRenderer::new(saved.clone(), Default::default());
    let mut all = String::new();
    for page in 0..doc.info.pages.len() {
        let text = renderer.render(RenderRequest { page, kind: dreamlab_pdf_render::RequestKind::Text, ..Default::default() });
        all.push_str(&text.text.unwrap().plain_text());
    }
    assert!(all.contains("department") && all.contains("expenses") && all.contains("Paper"));
    assert!(all.contains("Mileage") && all.contains("Pending review"));
    assert!(saved.windows(15).any(|w| w == b"/Subtype /Image"));
    if std::env::var_os("DREAMLAB_FLOW_FIXTURES").is_some() {
        assert!(saved.windows(10).any(|w| w == b"/FontFile2"), "rebuilt output should embed matched fonts");
    }
    if let Some(dir) = std::env::var_os("DREAMLAB_LAYOUT_SNAPSHOTS") {
        std::fs::write(std::path::PathBuf::from(&dir).join("Rebuilt.pdf"), saved.as_slice()).unwrap();
        std::fs::write(std::path::PathBuf::from(dir).join("Source9.pdf"), original.as_slice()).unwrap();
    }
    let mut h = harness_bytes(&saved);
    start(&mut h, "Resume document");
    h.get_by_label("Create editable PDF").click();
    h.run_steps(8);
    let again = h.state().session.save_bytes(h.state().active_ids().unwrap().1).unwrap();
    assert!(again == saved, "layout changed when reopened");
    let mut h = harness_bytes(&again);
    start(&mut h, "Resume document");
    for _ in 0..8 {
        if h.query_by_label("Merge right").is_some() {
            break;
        }
        h.get_by_label("›").click();
        h.run_steps(5);
    }
    for _ in 0..20 {
        h.run_steps(2);
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    let press = |h: &mut Harness<'_, DreamLabPdfApp>, p: Pos2| {
        h.hover_at(p);
        h.run_steps(2);
        h.drag_at(p);
        h.run_steps(2);
        h.drop_at(p);
        h.run_steps(5);
    };
    press(&mut h, pos2(855., 365.));
    for key in ["Merge down", "Split rows", "Merge down"] {
        h.get_by_label(key).click();
        h.run_steps(4);
    }
    for _ in 0..18 {
        h.run_steps(2);
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    capture(&mut h, "Merge10");
    h.get_by_label("Create editable PDF").click();
    h.run_steps(7);
    let merged = h.state().session.save_bytes(h.state().active_ids().unwrap().1).unwrap();
    assert!(merged.windows(12).any(|s| s == br#""above":true"#));
    let mut h = harness_bytes(&merged);
    start(&mut h, "Resume document");
    h.get_by_label("Create editable PDF").click();
    h.run_steps(7);
    assert!(merged == h.state().session.save_bytes(h.state().active_ids().unwrap().1).unwrap());
    let cols = pdf(
        "/Font << /F1 5 0 R >>",
        "BT /F1 10 Tf 25 350 Td (Planning starts here.) Tj 0 -13 Td (Review every report.) Tj 0 -13 Td (Collect the receipts.) Tj ET
    BT /F1 10 Tf 164 350 Td (Next steps for staff.) Tj 0 -13 Td (Record each request.) Tj 0 -13 Td (Submit it by Friday.) Tj ET",
        b"<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>",
    );
    let mut h = harness_bytes(&cols);
    start(&mut h, "Rebuild document");
    capture(&mut h, "Native10");
    h.get_by_label("Source PDF font");
    h.get_by_label("Create editable PDF").click();
    h.run_steps(8);
    let native = h.state().session.save_bytes(h.state().active_ids().unwrap().1).unwrap();
    let mut check = PageRenderer::new(native.clone(), Default::default());
    let reconstructed = check.render(RenderRequest { page: 0, kind: dreamlab_pdf_render::RequestKind::Text, ..Default::default() }).text.unwrap();
    let recovered = reconstructed.plain_text();
    let mut end = 0;
    for word in ["Planning", "Review", "Collect", "Next", "Record", "Submit"] {
        assert_eq!(recovered.matches(word).count(), 1, "{recovered}");
        // Plain-text extraction groups by baseline across columns. Verify
        // logical order separately in the emitted PDF text operators.
        let at = native.windows(word.len() + 1).rposition(|s| s[0] == b'(' && &s[1..] == word.as_bytes()).expect("missing original line");
        assert!(at >= end, "{recovered}");
        end = at + word.len();
    }
    assert!(reconstructed.glyphs.iter().any(|g| g.text == "P" && (g.rect[0] - 25.).abs() < 4. && (g.rect[1] - 42.).abs() < 6.));
    let mut renderer = PageRenderer::new(std::sync::Arc::new(cols), Default::default());
    let shot = renderer.render(RenderRequest { page: 0, scale: 3., ..Default::default() });
    let mut photo = format!(
        "<< /Type /XObject /Subtype /Image /Width {} /Height {} /ColorSpace /DeviceGray /BitsPerComponent 8 /Length {} >>\nstream\n",
        shot.width,
        shot.height,
        shot.rgba.len() / 4
    )
    .into_bytes();
    photo.extend(shot.rgba.chunks_exact(4).map(|p| p[0]));
    photo.extend(b"\nendstream");
    let scan = pdf("/XObject << /Scan 5 0 R >>", "q 300 0 0 400 0 0 cm /Scan Do Q", &photo);
    let mut h = harness_bytes(&scan);
    start(&mut h, "Rebuild document");
    capture(&mut h, "ColumnsBefore");
    h.get_by_label("Keep source positions").click();
    for _ in 0..24 {
        h.run_steps(2);
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    h.get_by_value("Column 1");
    press(&mut h, pos2(857., 172.));
    h.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::A);
    h.event(egui::Event::Text("New project plan. Check all totals and collect every receipt before Friday.".into()));
    h.run_steps(6);
    capture(&mut h, "Typing10");
    for _ in 0..20 {
        h.run_steps(2);
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    capture(&mut h, "Columns10");
    h.get_by_label("Create editable PDF").click();
    h.run_steps(8);
    let edited = h.state().session.save_bytes(h.state().active_ids().unwrap().1).unwrap();
    assert!(edited.windows(16).any(|s| s == b"New project plan"));
    assert!(edited.windows(9).any(|s| s == br#""index":1"#));
    let mut rendered = PageRenderer::new(edited.clone(), Default::default());
    let glyphs = rendered.render(RenderRequest { page: 0, kind: dreamlab_pdf_render::RequestKind::Text, ..Default::default() }).text.unwrap();
    let first: Vec<_> = glyphs.glyphs.iter().filter(|g| g.text == "N" && g.rect[1] < 40.).collect();
    assert!(first.iter().any(|g| g.rect[0] < 50.) && first.iter().any(|g| g.rect[0] > 150.), "both columns must start on the same line");
    let mut h = harness_bytes(&edited);
    start(&mut h, "Resume document");
    h.get_by_value("Column 1");
    h.get_by_label("Create editable PDF").click();
    h.run_steps(7);
    assert!(edited == h.state().session.save_bytes(h.state().active_ids().unwrap().1).unwrap());
    if let Some(dir) = std::env::var_os("DREAMLAB_LAYOUT_SNAPSHOTS") {
        let dir = std::path::PathBuf::from(dir);
        std::fs::write(dir.join("Merged10.pdf"), merged.as_slice()).unwrap();
        std::fs::write(dir.join("Scan10.pdf"), scan.as_slice()).unwrap();
        std::fs::write(dir.join("Columns10.pdf"), edited.as_slice()).unwrap();
    }
    let mut h = harness_bytes(&again);
    start(&mut h, "Resume document");
    for _ in 0..8 {
        if h.query_by_label("Merge right").is_some() {
            break;
        }
        h.get_by_label("›").click();
        h.run_steps(5);
    }
    for _ in 0..16 {
        h.get_by_label("Add row").click();
        h.run_steps(3);
    }
    h.get_by_label("Create editable PDF").click();
    h.run_steps(7);
    let tall = h.state().session.save_bytes(h.state().active_ids().unwrap().1).unwrap();
    let mut renderer = PageRenderer::new(tall, Default::default());
    let mut headers = 0;
    for page in 0..renderer.page_count() {
        let text = renderer.render(RenderRequest { page, kind: dreamlab_pdf_render::RequestKind::Text, ..Default::default() });
        headers += text.text.unwrap().plain_text().matches("Amount").count();
    }
    assert!(headers >= 3, "expected repeat header, found {headers}");
    // An incremental update invalidates the embedded layout. Use the visible
    // pages instead of replaying a potentially out-of-date editing model.
    let mut altered = saved.as_ref().clone();
    altered.extend(b"\n%external change\n");
    let mut h = harness_bytes(&altered);
    start(&mut h, "Resume document");
    h.get_by_label("Create editable PDF").click();
    h.run_steps(8);
    let updated = h.state().session.save_bytes(h.state().active_ids().unwrap().1).unwrap();
    assert!(updated != saved && updated.starts_with(b"%PDF-1.7\n%DreamLabFlow9"));

    // Compare every pixel outside the heading on both native and scanned pages.
    let poster = pdf(
        "/Font << /F1 5 0 R >>",
        "0.82 0.90 1 rg 0 320 300 80 re f
         0.9 0.95 0.94 rg 186 30 100 265 re f
         0.07 0.21 0.37 rg 25 200 120 2 re f 25 90 32 60 re f 65 90 32 88 re f
         0.04 0.52 0.49 rg 105 90 32 72 re f 245 370 m 262 353 l 245 336 l 228 353 l h f
         0 g BT /F1 18 Tf 25 350 Td (Quarterly report) Tj ET
         BT /F1 14 Tf 25 274 Td (Production) Tj /F1 10 Tf 0 -22 Td (Output grew this quarter.) Tj
         0 -14 Td (March beat the forecast.) Tj 0 -167 Td (Jan          Feb          Mar) Tj ET
         BT /F1 12 Tf 198 274 Td (Highlights) Tj /F1 10 Tf 0 -22 Td (New orders) Tj
         0 -14 Td (rose by 21%.) Tj 0 -36 Td (Lead times) Tj 0 -14 Td (fell by 2 days.) Tj ET",
        b"<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>",
    );
    let render = |bytes| PageRenderer::new(bytes, Default::default()).render(RenderRequest { page: 0, scale: 3., ..Default::default() });
    let shot = render(std::sync::Arc::new(poster.clone()));
    let mut photo = format!(
        "<< /Type /XObject /Subtype /Image /Width {} /Height {} /ColorSpace /DeviceRGB /BitsPerComponent 8 /Length {} >>\nstream\n",
        shot.width,
        shot.height,
        shot.rgba.len() / 4 * 3
    )
    .into_bytes();
    photo.extend(shot.rgba.chunks_exact(4).flat_map(|v| [v[0], v[1], v[2]]));
    photo.extend(b"\nendstream");
    let scan = pdf("/XObject << /Scan 5 0 R >>", "q 300 0 0 400 0 0 cm /Scan Do Q", &photo);
    let searchable = pdf(
        "/XObject << /Scan 5 0 R >> /Font << /OCR << /Type /Font /Subtype /Type1 /BaseFont /Helvetica >> >>",
        "q 300 0 0 400 0 0 cm /Scan Do Q BT 3 Tr /OCR 18 Tf 25 350 Td (Quarterly report) Tj /OCR 10 Tf 0 -76 Td (Production) Tj ET",
        &photo,
    );
    let mut textured = photo.clone();
    let first = textured.windows(7).position(|s| s == b"stream\n").unwrap() + 7;
    for y in 65..200 {
        for x in 0..600 {
            let j = first + (y * 900 + x) * 3;
            if textured[j] > 180 {
                textured[j..j + 3].copy_from_slice(&[201 + (x / 25) as u8, 225 + (y % 4) as u8, 250]);
            }
            if y == 160 {
                textured[j..j + 3].copy_from_slice(&[60, 140, 190]);
            }
        }
    }
    let rot = |angle, cm: &str| fixture("/XObject << /Scan 5 0 R >>", &format!("q {cm} cm /Scan Do Q"), &textured, angle);
    for (kind, original) in [
        ("Native", poster),
        ("Scan", scan),
        ("OCR", searchable),
        ("Rot90", rot(90, "0 300 -400 0 400 0")),
        ("Rot180", rot(180, "-300 0 0 -400 300 400")),
        ("Rot270", rot(270, "0 -300 400 0 0 300")),
    ] {
        let mut h = harness_bytes(&original);
        h.get_by_label("DreamFlow").click();
        for _ in 0..500 {
            h.run_steps(2);
            if h.query_by_label("Select missed area").is_some() {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        h.run_steps(4);
        h.get_by_label("Keep layout");
        let [px, py] = h.state().session.get(h.state().views[0].id).unwrap().info.pages[0].view_to_user(65., 45.);
        click(&mut h, px, py);
        h.run_steps(4);
        if kind == "Native" {
            h.get_by_label("Original PDF text");
        }
        if kind == "Scan" && std::env::var_os("DREAMLAB_FLOW_FIXTURES").is_some() {
            h.get_by_label("Save font");
        }
        h.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::A);
        h.event(egui::Event::Text("April report".into()));
        h.run_steps(3);
        h.key_press(egui::Key::Enter);
        h.run_steps(8);
        let id = h.state().views[0].id;
        let bytes = h.state().session.save_bytes(id).unwrap();
        if kind == "Native" {
            assert!(h.state().session.get(id).unwrap().text_lines(0).iter().any(|line| line.text == "April report" && line.base_font == "Helvetica"));
        } else {
            let reopened = harness_bytes(&bytes);
            let doc = reopened.state().session.get(reopened.state().views[0].id).unwrap();
            assert!(doc.form.is_empty());
            assert!(!bytes.windows(6).any(|s| s == b"/Prev "));
            let (_, image) = doc.page_image_file(0, 0).unwrap();
            let pixels = image::load_from_memory(&image).unwrap().into_rgb8();
            assert_eq!(pixels.dimensions(), (900, 1200));
            if kind.starts_with("Rot") {
                for x in 70..460 {
                    let p = pixels.get_pixel(x, 112);
                    assert!(p[0].abs_diff(201 + (x / 25) as u8) < 5 && p[1].abs_diff(225) < 6, "gradient lost at {x}, {p:?}");
                }
            }
            for y in 105..165 {
                for x in 70..460 {
                    if kind.starts_with("Rot") && y == 160 {
                        assert_eq!(pixels.get_pixel(x, y).0, [60, 140, 190]);
                        continue;
                    }
                    assert!(pixels.get_pixel(x, y)[0] > 160, "{kind} old ink at {x},{y} {:?}", pixels.get_pixel(x, y));
                }
            }
            if std::env::var_os("DREAMLAB_FLOW_FIXTURES").is_some() {
                assert!(doc.info.fonts.iter().any(|f| f.embedded && f.kind == "TrueType"), "missing embedded font");
            }
            let mut rd = PageRenderer::new(bytes.clone(), Default::default());
            let txt =
                rd.render(RenderRequest { page: 0, kind: dreamlab_pdf_render::RequestKind::Text, ..Default::default() }).text.unwrap().plain_text();
            assert!(txt.contains("April report") && !txt.contains("Quarterly"), "{txt}");
            if kind == "OCR" {
                assert!(txt.contains("Production"));
            }
            h.state_mut().session.undo(id).unwrap();
            assert!(*h.state().session.save_bytes(id).unwrap() == original);
            h.state_mut().session.redo(id).unwrap();
            // Each save stamps the current ModDate, even when the contents are identical.
            let redone = h.state().session.save_bytes(id).unwrap();
            assert!(render(redone).rgba == render(bytes.clone()).rgba);
            if kind == "Scan" {
                let prior = doc.reading_lines(0).into_iter().find(|line| line.text == "April report").unwrap();
                let mut h = reopened;
                h.get_by_label("DreamFlow").click();
                for _ in 0..500 {
                    h.run_steps(2);
                    if h.query_by_label("Select missed area").is_some() {
                        break;
                    }
                    std::thread::sleep(std::time::Duration::from_millis(20));
                }
                h.run_steps(4);
                click(&mut h, 55., 355.);
                h.run_steps(4);
                h.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::A);
                h.event(egui::Event::Text("May report".into()));
                h.run_steps(3);
                h.key_press(egui::Key::Enter);
                h.run_steps(8);
                let again = h.state().session.save_bytes(h.state().views[0].id).unwrap();
                let check = harness_bytes(&again);
                let after = check
                    .state()
                    .session
                    .get(check.state().views[0].id)
                    .unwrap()
                    .reading_lines(0)
                    .into_iter()
                    .find(|line| line.text == "May report")
                    .unwrap();
                assert_eq!((prior.base_font, prior.size), (after.base_font, after.size));
                let mut rd = PageRenderer::new(again, Default::default());
                let txt = rd
                    .render(RenderRequest { page: 0, kind: dreamlab_pdf_render::RequestKind::Text, ..Default::default() })
                    .text
                    .unwrap()
                    .plain_text();
                assert_eq!(txt.trim(), "May report");
            }
        }
        if let Some(dir) = std::env::var_os("DREAMLAB_FLOW_FIXTURES") {
            let dir = std::path::PathBuf::from(dir);
            std::fs::write(dir.join(format!("Complex-{kind}.pdf")), &original).unwrap();
            std::fs::write(dir.join(format!("Complex-{kind}-edited.pdf")), bytes.as_ref()).unwrap();
        }
        let before = render(std::sync::Arc::new(original));
        let after = render(bytes);
        assert_eq!(before.rgba.len(), after.rgba.len());
        let mut changed = 0;
        for (i, (a, b)) in before.rgba.chunks_exact(4).zip(after.rgba.chunks_exact(4)).enumerate() {
            if a != b {
                changed += 1;
                assert!((40..540).contains(&(i % 900)) && (60..210).contains(&(i / 900)), "{kind} changed outside heading at {i}");
            }
        }
        assert!(changed > 100);
    }
}

#[test]
fn dreamverify_unsigned_survives_review() {
    let mut h = harness_bytes(
        b"%PDF-1.7
1 0 obj << /Type /Catalog /Pages 2 0 R /AcroForm << /Fields [4 0 R] /SigFlags 3 >> >> endobj
2 0 obj << /Type /Pages /Kids [3 0 R] /Count 1 /MediaBox [0 0 300 400] >> endobj
3 0 obj << /Type /Page /Parent 2 0 R /Annots [4 0 R] >> endobj
4 0 obj << /Type /Annot /Subtype /Widget /FT /Sig /T (Applicant) /Rect [20 180 245 225] /P 3 0 R >> endobj
trailer << /Root 1 0 R >>
%%EOF",
    );
    h.get_by_label("Autopilot").click();
    h.run_steps(8);
    h.get_by_label_contains("1 unsigned PDF signature");
    if let Some(dir) = std::env::var_os("DREAMLAB_LAYOUT_SNAPSHOTS") {
        h.render().unwrap().save(std::path::PathBuf::from(dir).join("DreamVerify.png")).unwrap();
    }
    h.get_by_label("Reviewed").click();
    h.run_steps(5);
    h.get_by_label("Find missing signature").click();
    h.run_steps(4);
    h.get_by_label_contains("certificate signing");
    assert!(!h.state().session.get(h.state().views[0].id).unwrap().is_signed());
}

#[cfg(windows)]
#[test]
#[ignore = "Run with a fresh isolated LOCALAPPDATA and DREAMLAB_TEST_PROFILE pointing to it"]
fn dreamfill_encrypted_profile_across_documents() {
    let base = std::path::PathBuf::from(std::env::var_os("DREAMLAB_TEST_PROFILE").unwrap());
    assert_eq!(std::env::var_os("LOCALAPPDATA").unwrap(), base.as_os_str());
    assert!(base.file_name().unwrap().to_string_lossy().starts_with("dreamfill-test-"));
    let file = base.join("DreamLab PDF").join("DreamFill-v1.dpapi");
    assert!(!file.exists());
    let mut h = harness();
    h.get_by_label("Autopilot").click();
    h.run_steps(6);
    h.get_by_label("Set up profile").click();
    h.run_steps(5);
    h.get_by_label("Full name").click();
    h.run_steps(2);
    h.event(egui::Event::Text("Ada Example".into()));
    h.run_steps(3);
    h.get_by_label("Save profile").click();
    h.run_steps(4);
    h.get_by_label("Saved on this device");
    let data = std::fs::read(&file).unwrap();
    assert!(!data.windows(11).any(|w| w == b"Ada Example"));
    drop(h);
    let stream = "35 215 m 245 215 l S\n";
    let fixture = String::from_utf8_lossy(FIXTURE)
        .replace("/Parent 2 0 R", "/Parent 2 0 R /Contents 4 0 R")
        .replace("trailer", &format!("4 0 obj << /Length {} >> stream\n{stream}endstream\nendobj\ntrailer", stream.len()));
    let mut paper = harness_bytes(fixture.as_bytes());
    paper.get_by_label("Autopilot").click();
    paper.run_steps(8);
    paper.get_by_label("Choose profile answer").click();
    paper.run_steps(5);
    paper.get_by_label("Ada Example").click();
    paper.run_steps(5);
    assert!(items(&paper).iter().any(|(_, text)| text.as_deref() == Some("Ada Example")));
    drop(paper);
    let mut h = harness_bytes(include_bytes!("data/form.pdf"));
    h.get_by_label("Autopilot").click();
    h.run_steps(8);
    let values = |app: &DreamLabPdfApp| app.session.get(app.views[0].id).unwrap().form.iter().find(|f| f.name == "name").unwrap().value.clone();
    assert!(values(h.state()).is_empty());
    if let Some(dir) = std::env::var_os("DREAMLAB_LAYOUT_SNAPSHOTS") {
        h.render().unwrap().save(std::path::PathBuf::from(dir).join("DreamFill.png")).unwrap();
    }
    h.get_by_label("Use profile answer").click();
    h.run_steps(6);
    assert_eq!(values(h.state()), ["Ada Example"]);
    h.get_by_label("Edit profile").click();
    h.run_steps(4);
    h.get_by_label("Delete profile").click();
    h.run_steps(4);
    h.get_by_label("Confirm deletion").click();
    h.run_steps(4);
    assert!(!file.exists());
    assert_eq!(values(h.state()), ["Ada Example"]);
    drop(h);
    std::fs::write(&file, b"invalid test file").unwrap();
    let mut h = harness();
    h.get_by_label("Autopilot").click();
    h.run_steps(6);
    h.get_by_label_contains("Profile unavailable");
    assert_eq!(std::fs::read(file).unwrap(), b"invalid test file");
}

#[test]
fn autopilot_crosses_pages_and_reuses_only_approved_answers() {
    let data = b"%PDF-1.7
1 0 obj << /Type /Catalog /Pages 2 0 R /AcroForm << /Fields [5 0 R 6 0 R] /DA (/Helv 10 Tf 0 g) >> >> endobj
2 0 obj << /Type /Pages /Kids [3 0 R 4 0 R] /Count 2 /MediaBox [0 0 300 400] >> endobj
3 0 obj << /Type /Page /Parent 2 0 R /Annots [5 0 R] >> endobj
4 0 obj << /Type /Page /Parent 2 0 R /Annots [6 0 R] >> endobj
5 0 obj << /Type /Annot /Subtype /Widget /FT /Tx /T (Email) /P 3 0 R /Rect [20 330 240 355] >> endobj
6 0 obj << /Type /Annot /Subtype /Widget /FT /Tx /T (Email2) /Ff 2 /P 4 0 R /Rect [20 140 240 165] >> endobj
trailer << /Root 1 0 R >>
%%EOF";
    let mut h = harness_bytes(data);
    h.get_by_label("Autopilot").click();
    h.run_steps(8);
    click(&mut h, 65.0, 340.0);
    h.event(egui::Event::Text("ada@example.test".into()));
    h.run_steps(2);
    h.key_press(egui::Key::Enter);
    h.run_steps(10);
    assert_eq!(h.state().views[0].current, 1);
    h.get_by_label("Required by PDF");
    let values = |app: &DreamLabPdfApp| app.session.get(app.views[0].id).unwrap().form.iter().find(|f| f.name == "Email2").unwrap().value.clone();
    assert!(values(h.state()).is_empty());
    h.get_by_label("Use this answer").click();
    h.run_steps(6);
    assert_eq!(values(h.state()), ["ada@example.test"]);
    h.get_by_label("Save as…");
}

#[test]
fn autopilot_blank_page_is_not_certified_as_complete() {
    let mut h = harness();
    h.get_by_label("Autopilot").click();
    for _ in 0..80 {
        h.run_steps(2);
        if h.query_by_label("Review").is_some() {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    h.get_by_label_contains("No fields detected");
    assert!(items(&h).is_empty());
}

#[test]
fn dreamflow_preserves_restrictions_after_reopening_protected_pdf() {
    use dreamlab_pdf_engine::{Changes, Edit, Protection};
    // Allow field filling and text edits, but disallow copying. This reaches
    // the reconstruction guard instead of merely disabling the whole editor.
    let mut app = harness();
    let id = app.state().active_ids().unwrap().1;
    let policy =
        Protection { permissions_password: Some("test-owner-only".into()), changes: Changes::AnyExceptExtract, copy: false, ..Protection::default() };
    app.state_mut().session.apply(id, Edit::Protect(policy)).unwrap();
    let protected = app.state().session.save_bytes(id).unwrap();
    drop(app);
    let mut h = harness_bytes(&protected);
    let id = h.state().active_ids().unwrap().1;
    let doc = h.state().session.get(id).unwrap();
    assert!(doc.info.encrypted && !doc.allows_security_change());
    assert!(doc.allows_modification() && doc.allows_form_filling());
    h.get_by_label("DreamFlow").click();
    h.run_steps(8);
    h.get_by_label("Document reconstruction is unavailable for protected PDFs.");
    for label in ["Rebuild document", "Resume document", "Create editable PDF"] {
        assert!(h.query_by_label(label).is_none(), "{label} was offered for a protected document");
    }
    let doc = h.state().session.get(id).unwrap();
    assert!(!doc.dirty && doc.bytes.as_slice() == protected.as_slice());
    assert_eq!(h.state().views.len(), 1);
}

#[test]
fn scan_finds_empty_box_and_line_without_touching_the_pdf() {
    exercise_scan(false);
}

#[test]
fn scan_alongside_a_vector_field() {
    exercise_scan(true);
}

fn exercise_scan(mixed: bool) {
    use std::fmt::Write;
    // Only a grayscale image XObject, no text, PDF rules or widgets.
    let mut pixels = String::new();
    for y in 0..400 {
        for x in 0..300 {
            let square = (40..55).contains(&x) && (50..65).contains(&y) && (x == 40 || x == 54 || y == 50 || y == 64);
            let rule = y == 140 && (60..190).contains(&x);
            let filled = (40..55).contains(&x) && (90..105).contains(&y);
            let gray = if square || rule || filled { 40 } else { 225 + (x * 7 + y * 11) % 19 };
            write!(&mut pixels, "{gray:02x}").unwrap();
        }
    }
    pixels.push('>');
    let stream = if mixed { "q 300 0 0 400 0 0 cm /Scan Do Q\n120 100 12 12 re S\n" } else { "q 300 0 0 400 0 0 cm /Scan Do Q\n" };
    let fixture=String::from_utf8_lossy(FIXTURE).replace("/Parent 2 0 R","/Parent 2 0 R /Contents 4 0 R /Resources << /XObject << /Scan 5 0 R >> >>")
        .replace("trailer",&format!("4 0 obj << /Length {} >> stream\n{stream}endstream\nendobj\n5 0 obj << /Type /XObject /Subtype /Image /Width 300 /Height 400 /ColorSpace /DeviceGray /BitsPerComponent 8 /Filter /ASCIIHexDecode /Length {} >> stream\n{pixels}\nendstream\nendobj\ntrailer",stream.len(),pixels.len()));
    let mut h = harness_bytes(fixture.as_bytes());
    if !mixed {
        let started = std::time::Instant::now();
        h.get_by_label("Autopilot").click();
        for _ in 0..80 {
            h.run_steps(2);
            if h.query_by_label("Reviewed").is_some() {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        h.get_by_label("Reviewed");
        eprintln!("Synthetic 300 × 400 scan, Autopilot to first reviewable field: {:?}", started.elapsed());
        h.get_by_label("Skip").click();
        h.run_steps(3);
        h.get_by_label("Reviewed").click();
        h.run_steps(3);
        h.get_by_label("Review skipped").click();
        h.run_steps(3);
        h.get_by_label("Close Autopilot").click();
        h.run_steps(4);
        assert!(items(&h).is_empty());
    }
    h.get_by_label("Fill and Sign").click();
    for _ in 0..100 {
        h.run_steps(3);
        if !h.state().render_pending() {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    h.run_steps(3);
    assert!(items(&h).is_empty());
    h.get_by_label("Guides").click();
    h.run_steps(3);
    click(&mut h, 42.0, 343.0);
    assert!(items(&h).is_empty());
    h.get_by_label("Guides off").click();
    h.run_steps(3);
    click(&mut h, 45.0, 302.0);
    assert!(items(&h).is_empty());
    click(&mut h, 165.0, 267.0);
    h.event(egui::Event::Text("Ink".into()));
    h.run_steps(2);
    h.key_press(egui::Key::Enter);
    h.run_steps(4);
    assert!(items(&h).iter().any(|(_, text)| text.as_deref() == Some("Ink")));
    for _ in 0..100 {
        h.run_steps(3);
        if !h.state().render_pending() {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    click(&mut h, 42.0, 343.0);
    assert!(items(&h).iter().any(|(kind, _)| kind == "Stamp"));
}

#[test]
fn printed_form_auto_targets_and_fits_signature() {
    let stream = "40 330 14 14 re S\n60 210 m 155 210 l S\n60 280 m 210 280 l S\n";
    let fixture = String::from_utf8_lossy(FIXTURE)
        .replace("/Parent 2 0 R", "/Parent 2 0 R /Contents 4 0 R")
        .replace("trailer", &format!("4 0 obj << /Length {} >> stream\n{stream}endstream\nendobj\ntrailer", stream.len()));
    let mut h = harness_bytes(fixture.as_bytes());
    h.get_by_label("Fill and Sign").click();
    h.run_steps(5);
    assert!(items(&h).is_empty());
    click(&mut h, 42.0, 332.0);
    let marks = rects(&h);
    assert_eq!(marks.len(), 1);
    let [l, b, r, t] = marks[0];
    assert!(((l + r) * 0.5 - 47.0).abs() < 1.0 && ((b + t) * 0.5 - 337.0).abs() < 1.0);
    click(&mut h, 170.0, 285.0);
    h.event(egui::Event::Text("Ada".into()));
    h.run_steps(2);
    h.key_press(egui::Key::Enter);
    h.run_steps(4);
    assert!(items(&h).iter().any(|(_, text)| text.as_deref() == Some("Ada")));
    h.state_mut().signature = Some(SavedSig::Typed("Ada Lovelace".into()));
    h.state_mut().execute("sign.fill.signature");
    h.run_steps(3);
    click(&mut h, 146.0, 215.0);
    let marks = rects(&h);
    assert_eq!(marks.len(), 3);
    let [l, b, r, t] = marks[2];
    assert!(l >= 60.0 && r <= 155.0 && b >= 210.0 && t <= 228.0, "{marks:?}");
    h.get_by_label("Done").click();
    h.run_steps(3);
    assert_eq!(h.state().quick_tool, QuickTool::Select);
}

#[test]
fn fill_bar_places_checks_and_cancel_disarms_signing() {
    let mut h = harness();
    h.get_by_label("Fill and Sign").click();
    h.run_steps(5);
    h.get_all_by_label("Checkmark").next().unwrap().click();
    h.run_steps(3);
    assert_eq!(h.state().quick_tool, QuickTool::Fill(FillTool::Check));
    click(&mut h, 50.0, 350.0);
    click(&mut h, 80.0, 350.0);
    assert_eq!(items(&h).len(), 2);
    h.get_all_by_label("Sign").next().unwrap().click();
    h.run_steps(3);
    assert_eq!(h.state().dialog, Some(Dialog::Signature));
    h.get_by_label("Cancel").click();
    h.run_steps(3);
    assert_eq!(h.state().quick_tool, QuickTool::Select);
    click(&mut h, 100.0, 250.0);
    assert_eq!(h.state().dialog, None);
    assert_eq!(items(&h).len(), 2);
}

#[test]
fn text_marks_and_date() {
    let mut h = harness();
    assert!(h.state_mut().execute("sign.fill.check"));
    assert!(matches!(h.state().quick_tool, QuickTool::Fill(_)));
    click(&mut h, 50.0, 350.0);
    click(&mut h, 80.0, 350.0);
    assert_eq!(h.state().quick_tool, QuickTool::Fill(FillTool::Check), "checkmarks stay repeatable");
    h.state_mut().execute("sign.fill.date");
    click(&mut h, 50.0, 300.0);
    h.state_mut().execute("sign.fill.text");
    click(&mut h, 50.0, 250.0);
    h.event(egui::Event::Text("Ada Lovelace".into()));
    h.run_steps(1);
    h.key_press(egui::Key::Enter);
    h.run_steps(4);
    let v = items(&h);
    assert_eq!(v.len(), 4, "{v:?}");
    assert!(v.iter().any(|(t, c)| t == "FreeText" && c.as_deref() == Some("Ada Lovelace")));
    assert!(v.iter().any(|(t, c)| t == "FreeText" && c.as_deref().is_some_and(|c| c.matches('/').count() == 2)), "a date: {v:?}");
    assert!(v.iter().any(|(t, _)| t == "Stamp"));
}

/// The open type box, found as the focused text input.
fn type_box_rect(h: &Harness<'static, DreamLabPdfApp>) -> egui::Rect {
    h.query_all_by_role(egui::accesskit::Role::TextInput).find(|n| n.is_focused()).expect("an open type box").rect()
}

#[test]
fn clicking_elsewhere_with_add_text_keeps_the_typed_text() {
    let mut h = harness();
    h.state_mut().execute("sign.fill.text");
    click(&mut h, 50.0, 250.0);
    h.event(egui::Event::Text("Ada Lovelace".into()));
    h.run_steps(1);
    // Still on Add text: the next click starts a new box, and must keep the first one.
    click(&mut h, 50.0, 150.0);
    h.run_steps(2);
    let v = items(&h);
    assert_eq!(v, vec![("FreeText".to_string(), Some("Ada Lovelace".to_string()))]);
    assert!(h.state().views[0].fill_text.as_ref().is_some_and(|t| t.text.is_empty()), "a new, empty box is open");
}

#[test]
fn the_type_box_grows_as_text_is_typed() {
    let mut h = harness();
    h.state_mut().execute("sign.fill.text");
    click(&mut h, 50.0, 250.0);
    h.run_steps(2);
    let empty = type_box_rect(&h).width();
    h.event(egui::Event::Text("Ada Lovelace, Countess of Lovelace".into()));
    h.run_steps(3);
    let full = type_box_rect(&h).width();
    assert!(full > empty * 2.0, "the box widens with its text: {empty} -> {full}");
}

#[test]
fn signing_draws_a_signature_once_and_places_it() {
    let mut h = harness();
    assert!(h.state_mut().execute("sign.fill.signature"));
    h.run_steps(2);
    assert_eq!(h.state().dialog, Some(Dialog::Signature), "no signature yet: the pad opens");
    h.get_all_by_label("Draw").last().unwrap().click();
    h.run_steps(2);
    let pad = h.get_by_label("Draw your signature below.").rect();
    let start = pos2(pad.left() + 40.0, pad.bottom() + 70.0);
    h.hover_at(start);
    h.run_steps(1);
    h.drag_at(start);
    h.run_steps(1);
    for k in 1..=8 {
        h.hover_at(start + egui::vec2(k as f32 * 30.0, if k % 2 == 0 { -20.0 } else { 20.0 }));
        h.run_steps(1);
    }
    h.drop_at(start + egui::vec2(240.0, 0.0));
    h.run_steps(2);
    h.get_by_label("Apply").click();
    h.run_steps(3);
    assert!(h.state().signature.is_some());
    assert_eq!(h.state().dialog, None);
    click(&mut h, 60.0, 100.0);
    assert!(items(&h).iter().any(|(t, _)| t == "Ink"));
    assert_eq!(h.state().quick_tool, QuickTool::Select);
    assert_eq!(h.state().views[0].comments.selected, Some((0, 0)));
    // The signature is remembered (persisted with the app's settings).
    let saved = h.state().persist();
    let mut again = DreamLabPdfApp::new();
    again.set_option("language", "en").unwrap();
    again.restore(&saved);
    assert!(again.signature.is_some());
}

#[test]
fn typed_signatures_and_initials() {
    let mut h = harness();
    h.state_mut().comment_prefs.author = "Grace Hopper".into();
    assert!(h.state_mut().execute("sign.fill.signature"));
    h.run_steps(2);
    // Type is the default, with the author's name filled in.
    h.get_by_label("Type your signature.");
    assert_eq!(h.state().signature_draft.text, "Grace Hopper");
    h.get_by_label("Apply").click();
    h.run_steps(3);
    assert_eq!(h.state().signature, Some(dreamlab_pdf_ui_egui::fill_sign::SavedSig::Typed("Grace Hopper".into())));
    click(&mut h, 60.0, 100.0);
    assert!(items(&h).iter().any(|(t, _)| t == "Stamp"), "typed signatures are filled outlines");
    assert_eq!(h.state().quick_tool, QuickTool::Select);
    // Initials: their own pad (GH), then placed.
    assert!(h.state_mut().execute("sign.fill.initials"));
    h.run_steps(2);
    h.get_by_label("Create initials");
    assert_eq!(h.state().signature_draft.text, "GH");
    h.get_by_label("Apply").click();
    h.run_steps(3);
    click(&mut h, 60.0, 160.0);
    assert_eq!(items(&h).iter().filter(|(t, _)| t == "Stamp").count(), 2);
    // Both are remembered.
    let saved = h.state().persist();
    let mut again = DreamLabPdfApp::new();
    again.set_option("language", "en").unwrap();
    again.restore(&saved);
    assert_eq!(again.signature, h.state().signature);
    assert_eq!(again.initials, Some(dreamlab_pdf_ui_egui::fill_sign::SavedSig::Typed("GH".into())));
}

#[test]
fn changing_saved_signatures_and_initials_preserves_placed_marks() {
    let mut h = harness();
    h.state_mut().signature = Some(SavedSig::Typed("Ada Lovelace".into()));
    h.state_mut().initials = Some(SavedSig::Typed("AL".into()));
    h.state_mut().execute("sign.fill.signature");
    h.run_steps(2);
    assert_eq!(h.state().dialog, None, "Sign still reuses the saved signature");
    click(&mut h, 40.0, 300.0);
    let original = format!("{:?}", h.state().session.get(h.state().views[0].id).unwrap().info.annotations);

    // The quick toolbar exposes replacement without changing the normal placement action.
    h.get_by_label("Fill & Sign").click();
    h.run_steps(2);
    h.get_by_label("Fill & Sign").click();
    h.run_steps(2);
    h.get_by_label("Change signature").click();
    h.run_steps(2);
    assert_eq!(h.state().dialog, Some(Dialog::Signature));
    assert_eq!(h.state().signature_draft.text, "Ada Lovelace");
    h.get_by_label("Type your signature.").click();
    h.run_steps(1);
    h.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::A);
    h.event(egui::Event::Text("Grace Hopper".into()));
    h.run_steps(2);
    h.get_by_label("Apply").click();
    h.run_steps(3);
    assert_eq!(h.state().signature, Some(SavedSig::Typed("Grace Hopper".into())));
    assert_eq!(h.state().initials, Some(SavedSig::Typed("AL".into())));
    assert_eq!(h.state().quick_tool, QuickTool::Fill(FillTool::Signature));
    assert_eq!(format!("{:?}", h.state().session.get(h.state().views[0].id).unwrap().info.annotations), original);
    click(&mut h, 40.0, 200.0);
    assert_eq!(items(&h).len(), 2);

    h.get_by_label("Fill & Sign").click();
    h.run_steps(2);
    h.get_by_label("Fill & Sign").click();
    h.run_steps(2);
    h.get_by_label("Change initials").click();
    h.run_steps(2);
    assert!(h.state().signature_draft.initials);
    assert_eq!(h.state().signature_draft.text, "AL");
    h.state_mut().signature_draft.text = "GH".into();
    h.get_by_label("Apply").click();
    h.run_steps(3);
    assert_eq!(h.state().quick_tool, QuickTool::Fill(FillTool::Initials));
    click(&mut h, 40.0, 100.0);
    assert_eq!(items(&h).len(), 3);
    let mut again = DreamLabPdfApp::new();
    again.set_option("language", "en").unwrap();
    again.restore(&h.state().persist());
    assert_eq!(again.signature, Some(SavedSig::Typed("Grace Hopper".into())));
    assert_eq!(again.initials, Some(SavedSig::Typed("GH".into())));
}

#[test]
fn changing_drawn_signatures_can_be_cancelled_or_switched_to_type() {
    let mut h = harness();
    let drawn = SavedSig::Drawn(vec![vec![[0.1, 0.1], [0.5, 0.2], [0.9, 0.1]]]);
    h.state_mut().signature = Some(drawn.clone());
    h.state_mut().initials = Some(SavedSig::Typed("AL".into()));
    h.state_mut().quick_tool = QuickTool::Fill(FillTool::Check);
    assert!(h.state_mut().execute("sign.fill.signature.change"));
    h.run_steps(2);
    assert!(h.state().signature_draft.drawing);
    assert_eq!(h.state().signature_draft.saved(), Some(drawn.clone()));
    h.get_by_label("Clear").click();
    h.run_steps(2);
    assert!(h.state().signature_draft.strokes.is_empty());
    h.get_by_label("Cancel").click();
    h.run_steps(3);
    assert_eq!(h.state().signature, Some(drawn.clone()));
    assert_eq!(h.state().quick_tool, QuickTool::Fill(FillTool::Check));

    assert!(h.state_mut().execute("sign.fill.signature.change"));
    h.run_steps(2);
    assert_eq!(h.state().signature_draft.saved(), Some(drawn.clone()));
    h.get_all_by_label("Type").last().unwrap().click();
    h.run_steps(2);
    h.state_mut().signature_draft.text = "Grace Hopper".into();
    h.get_by_label("Apply").click();
    h.run_steps(3);
    assert_eq!(h.state().signature, Some(SavedSig::Typed("Grace Hopper".into())));
    assert_eq!(h.state().initials, Some(SavedSig::Typed("AL".into())));
}

#[test]
fn saved_signature_cards_remove_and_add_without_changing_the_document() {
    let mut h = harness();
    h.state_mut().signature = Some(SavedSig::Typed("Ada Lovelace".into()));
    h.state_mut().initials = Some(SavedSig::Typed("AL".into()));
    h.state_mut().execute("sign.fill.signature");
    click(&mut h, 40.0, 300.0);
    let original = format!("{:?}", h.state().session.get(h.state().views[0].id).unwrap().info.annotations);
    h.state_mut().left = dreamlab_pdf_ui_egui::LeftPanel::Tool("fill_sign");
    h.state_mut().left_open = true;
    h.run_steps(3);
    h.get_by_label("Use signature").click();
    h.run_steps(2);
    assert_eq!(h.state().dialog, None, "the preview reuses the saved value");
    h.get_by_label("Remove saved signature").click();
    h.run_steps(3);
    assert_eq!(h.state().signature, None);
    assert_eq!(h.state().initials, Some(SavedSig::Typed("AL".into())));
    let mut again = DreamLabPdfApp::new();
    again.set_option("language", "en").unwrap();
    again.restore(&h.state().persist());
    assert_eq!(again.signature, None, "removal survives restart");
    h.get_by_label("Add signature").click();
    h.run_steps(3);
    h.state_mut().signature_draft.text = "Grace Hopper".into();
    h.get_by_label("Apply").click();
    h.run_steps(3);
    assert_eq!(h.state().signature, Some(SavedSig::Typed("Grace Hopper".into())));
    h.get_by_label("Remove saved initials").click();
    h.run_steps(3);
    assert_eq!(h.state().initials, None);
    h.get_by_label("Add initials").click();
    h.run_steps(3);
    h.get_by_label("Cancel").click();
    h.run_steps(3);
    assert_eq!(h.state().initials, None);
    assert_eq!(format!("{:?}", h.state().session.get(h.state().views[0].id).unwrap().info.annotations), original);
}

#[test]
fn long_typed_names_fit_the_placed_signature_and_keep_every_outline() {
    let text = "Alexandria Catherine Elizabeth Montgomery-Wellington";
    let sig = SavedSig::Typed(text.into());
    let page = dreamlab_pdf_render::PageInfo { width: 300.0, height: 400.0, label: String::new(), crop: [0.0, 0.0, 300.0, 400.0], rotation: 0 };
    let dreamlab_pdf_engine::Edit::AddAnnotation(a) = dreamlab_pdf_ui_egui::fill_sign::place(0, &page, [40.0, 200.0], &sig, false, "").unwrap()
    else {
        panic!("expected annotation");
    };
    let dreamlab_pdf_engine::Shape::TypedSignature { rect, contours } = a.shape else { panic!("expected typed signature") };
    assert!((rect[2] - rect[0] - 150.0).abs() < 0.001, "long names shrink to fit: {rect:?}");
    assert_eq!(contours.len(), dreamlab_pdf_engine::script_outline(text).contours.len());
    assert!(contours.iter().flatten().all(|p| p.iter().all(|v| (0.0..=1.0).contains(v))), "all ink stays inside the appearance bounds");
    let mut h = harness();
    h.state_mut().signature = Some(sig.clone());
    h.state_mut().execute("sign.fill.signature.change");
    h.run_steps(3);
    assert_eq!(h.state().signature_draft.text, text);
    h.get_by_label("Apply").click();
    h.run_steps(3);
    assert_eq!(h.state().signature, Some(sig));
    click(&mut h, 40.0, 200.0);
    let s = h.state();
    let a = &s.session.get(s.views[0].id).unwrap().info.annotations[0];
    assert!(a.rect[2] <= 190.001, "the full name fits on the page: {:?}", a.rect);
}

fn signature_file(test: &str) -> std::path::PathBuf {
    signature_file_with_mark(test, 10..20)
}

/// A 120 x 40 signature: a stroke across the middle and a block above it at the columns `mark`
/// (the rest is transparent), so a turned or flipped picture shows.
fn signature_file_with_mark(test: &str, mark: std::ops::Range<u32>) -> std::path::PathBuf {
    let path = std::env::temp_dir().join(format!("dreamlab-pdf-signature-{test}-{}.png", std::process::id()));
    let image = image::RgbaImage::from_fn(120, 40, |x, y| {
        if (10..110).contains(&x) && (15..25).contains(&y) || mark.contains(&x) && (5..15).contains(&y) {
            image::Rgba([20, 30, 40, 255])
        } else {
            image::Rgba([0, 0, 0, 0])
        }
    });
    image.save(&path).unwrap();
    path
}

fn browse_image(h: &mut Harness<'static, DreamLabPdfApp>, path: &std::path::Path) {
    h.state_mut().pick_override = Some(vec![path.to_string_lossy().into_owned()]);
    h.get_by_label("Browse…").click();
    h.run_steps(3);
}

#[test]
fn image_signatures_and_initials_can_be_imported_placed_and_remembered() {
    let _gpu = gpu();
    let path = signature_file("import");
    let mut h = harness();
    for (command, y, initials) in [("sign.fill.signature", 250.0, false), ("sign.fill.initials", 150.0, true)] {
        h.state_mut().execute(command);
        h.run_steps(2);
        h.get_by_label("Image").click();
        h.run_steps(2);
        assert!(h.state().signature_draft.saved().is_none(), "Apply needs an image");
        browse_image(&mut h, &path);
        assert!(h.state().signature_draft.image.is_some());
        if !initials && let Ok(dir) = std::env::var("DREAMLAB_PDF_SHOTS") {
            h.render().unwrap().save(format!("{dir}/image-signature-dialog.png")).unwrap();
        }
        assert_eq!(items(&h).len(), usize::from(initials), "importing doesn't edit the PDF");
        h.get_by_label("Apply").click();
        h.run_steps(3);
        click(&mut h, 40.0, y);
        assert_eq!(h.state().quick_tool, QuickTool::Select);
        assert_eq!(h.state().views[0].comments.selected, Some((0, usize::from(initials))));
    }
    assert_eq!(items(&h).len(), 2);
    let state = h.state();
    let doc = state.session.get(state.views[0].id).unwrap();
    for a in &doc.info.annotations {
        assert_eq!(a.subtype, "Stamp");
        assert!(((a.rect[2] - a.rect[0]) / (a.rect[3] - a.rect[1]) - 3.0).abs() < 0.001);
        assert!(a.rect[2] - a.rect[0] <= 150.0);
    }
    assert_eq!(doc.can_undo(), Some("Add initials"));
    let settings = state.persist();
    assert!(!settings.contains(&path.to_string_lossy().to_string()), "only the image is saved, never its source path");
    let mut again = DreamLabPdfApp::new();
    again.set_option("language", "en").unwrap();
    again.restore(&settings);
    assert_eq!(again.signature, state.signature);
    assert_eq!(again.initials, state.initials);
    let saved_image = state.signature.clone();
    h.state_mut().execute("sign.fill.signature.change");
    h.run_steps(2);
    assert!(h.state().signature_draft.image_mode);
    assert!(h.state().signature_draft.image.is_some());
    h.get_by_label("Clear").click();
    h.run_steps(2);
    h.get_by_label("Cancel").click();
    h.run_steps(3);
    assert_eq!(h.state().signature, saved_image);
    h.state_mut().execute("edit.undo");
    h.run_steps(3);
    assert_eq!(items(&h).len(), 1);
    h.state_mut().execute("edit.redo");
    h.run_steps(3);
    assert_eq!(items(&h).len(), 2);
    // Show the saved preview cards in the actual shell as well as the dialog.
    h.state_mut().set_option("tool", "fill_sign").unwrap();
    h.run_steps(3);
    h.get_by_label("Use signature");
    h.get_by_label("Use initials");
    if let Ok(dir) = std::env::var("DREAMLAB_PDF_SHOTS") {
        h.render().unwrap().save(format!("{dir}/image-signatures.png")).unwrap();
    }
    std::fs::remove_file(path).unwrap();
}

#[test]
fn image_signature_preview_follows_pointer_at_page_size_with_zoom_and_rotation() {
    let _gpu = gpu();
    // The block above the stroke is at its right end, away from the pointer's own cursor.
    let path = signature_file_with_mark("pointer", 100..110);
    let image = dreamlab_pdf_engine::SignatureImage::read(std::fs::File::open(&path).unwrap()).unwrap();
    let mut h = harness();
    // A link under the placement point must not replace the image with a hand cursor.
    h.state_mut().apply_edit(dreamlab_pdf_engine::Edit::AddLink {
        page: 0,
        rect: [30.0, 230.0, 60.0, 270.0],
        action: dreamlab_pdf_engine::LinkAction::Page(0),
        style: dreamlab_pdf_engine::LinkStyle::default(),
    });
    h.state_mut().signature = Some(SavedSig::Image(image));
    h.state_mut().execute("sign.fill.signature");
    // Exercise document rotation and view rotation separately and together. The image is upright
    // as displayed, whatever the page's /Rotate; the view rotation turns the whole screen.
    let mut previous_document_rotation = 0;
    for (document_rotation, view_rotation, zoom) in [(0, 0, "150"), (90, 0, "100"), (0, 90, "100"), (90, 90, "75"), (0, 180, "75"), (0, 270, "100")] {
        let delta = document_rotation - previous_document_rotation;
        if delta != 0 {
            assert!(h.state_mut().apply_edit(dreamlab_pdf_engine::Edit::RotatePages { pages: vec![0], degrees: delta }));
        }
        previous_document_rotation = document_rotation;
        while h.state().views[0].rotation != view_rotation {
            h.state_mut().views[0].rotate_view(true);
        }
        h.state_mut().set_option("zoom", zoom).unwrap();
        h.run_steps(3);
        for y in [250.0, 150.0] {
            h.hover_at(at(&h, 40.0, y));
            h.run_steps(2);
            assert_eq!(h.output().platform_output.cursor_icon, egui::CursorIcon::None, "the image replaces the crosshair");
            // The picture is 96 x 32 pt with its left edge at the pointer: the stroke spans 8..88
            // and the block above it 80..88. egui_kittest paints a mouse cursor, a 16 px triangle
            // down and right of the pointer, over the render, so only probe far from the pointer.
            let ink = shown(&h, 40.0, y, 50.0, 0.0);
            let margin = shown(&h, 40.0, y, 92.0, 0.0);
            let upper_stroke = shown(&h, 40.0, y, 84.0, 8.0);
            let lower_margin = shown(&h, 40.0, y, 84.0, -8.0);
            let pixels = h.render().unwrap();
            assert!(pixels.get_pixel(ink.x as u32, ink.y as u32).0[..3].iter().all(|v| *v < 60), "ink follows the pointer at the placed size");
            assert!(pixels.get_pixel(margin.x as u32, margin.y as u32).0[..3].iter().all(|v| *v > 240), "alpha exposes the page");
            assert!(
                pixels.get_pixel(upper_stroke.x as u32, upper_stroke.y as u32).0[..3].iter().all(|v| *v < 60),
                "the asymmetric image stays upright as displayed"
            );
            assert!(pixels.get_pixel(lower_margin.x as u32, lower_margin.y as u32).0[..3].iter().all(|v| *v > 240), "the image isn't flipped");
            if y == 150.0 {
                let old = shown(&h, 40.0, 250.0, 50.0, 0.0);
                assert!(pixels.get_pixel(old.x as u32, old.y as u32).0[..3].iter().all(|v| *v > 240), "moving the pointer removes the old preview");
            }
            if document_rotation == 0
                && view_rotation == 0
                && y == 250.0
                && let Ok(dir) = std::env::var("DREAMLAB_PDF_SHOTS")
            {
                pixels.save(format!("{dir}/image-signature-pointer.png")).unwrap();
            }
        }
        assert!(items(&h).is_empty(), "hovering never adds a signature");
        assert_eq!(h.state().session.get(h.state().views[0].id).unwrap().info.links.len(), 1, "the original link remains");
    }
    h.hover_at(pos2(5.0, 5.0));
    h.run_steps(2);
    assert_ne!(h.output().platform_output.cursor_icon, egui::CursorIcon::None, "restore the pointer off the page");
    std::fs::remove_file(path).unwrap();
}

#[test]
fn image_signature_placement_selects_resize_handles_and_requires_reselecting_to_repeat() {
    let _gpu = gpu();
    let path = signature_file("resize");
    let image = dreamlab_pdf_engine::SignatureImage::read(std::fs::File::open(&path).unwrap()).unwrap();
    let mut h = harness();
    h.state_mut().signature = Some(SavedSig::Image(image.clone()));
    h.state_mut().initials = Some(SavedSig::Image(image));
    h.state_mut().comment_prefs.pinned = true;
    h.state_mut().execute("sign.fill.signature");
    click(&mut h, 40.0, 250.0);
    assert_eq!(h.state().quick_tool, QuickTool::Select, "signatures place once even when comment tools are pinned");
    assert_eq!(h.state().views[0].comments.selected, Some((0, 0)));
    let placed = rendered_ink(&mut h, 90.0, 250.0);
    if let Ok(dir) = std::env::var("DREAMLAB_PDF_SHOTS") {
        placed.save(format!("{dir}/image-signature-selected.png")).unwrap();
    }
    // The bottom-right handle is ready without another selection click.
    let corner = at(&h, 136.0, 234.0);
    h.hover_at(corner);
    h.run_steps(2);
    assert_eq!(h.output().platform_output.cursor_icon, egui::CursorIcon::ResizeNwSe);
    h.drag_at(corner);
    h.run_steps(1);
    let end = corner + egui::vec2(96.0, 32.0);
    h.hover_at(end);
    h.run_steps(2);
    h.drop_at(end);
    h.run_steps(3);
    let doc = h.state().session.get(h.state().views[0].id).unwrap();
    assert!(doc.info.annotations[0].rect.iter().zip([40.0, 218.0, 184.0, 266.0]).all(|(a, b)| (*a - b).abs() < 0.001));
    assert_eq!(doc.can_undo(), Some("Resize comment"));
    rendered_ink(&mut h, 160.0, 242.0);
    h.state_mut().undo();
    h.run_steps(2);
    assert!(
        h.state().session.get(h.state().views[0].id).unwrap().info.annotations[0]
            .rect
            .iter()
            .zip([40.0, 234.0, 136.0, 266.0])
            .all(|(a, b)| (*a - b).abs() < 0.001)
    );
    h.state_mut().redo();
    h.run_steps(2);
    click(&mut h, 40.0, 150.0);
    assert_eq!(items(&h).len(), 1, "a later page click doesn't add another signature");
    h.state_mut().execute("sign.fill.signature");
    click(&mut h, 40.0, 150.0);
    assert_eq!(items(&h).len(), 2, "selecting the saved signature again places another");
    h.state_mut().execute("sign.fill.initials");
    click(&mut h, 40.0, 100.0);
    assert_eq!(h.state().quick_tool, QuickTool::Select);
    assert_eq!(h.state().views[0].comments.selected, Some((0, 2)));
    std::fs::remove_file(path).unwrap();
}

fn assert_rect(actual: [f32; 4], expected: [f32; 4]) {
    assert!(actual.iter().zip(expected).all(|(a, b)| (*a - b).abs() < 0.001), "{actual:?} != {expected:?}");
}

fn pixel_at(h: &Harness<'static, DreamLabPdfApp>, pixels: &image::RgbaImage, x: f32, y: f32) -> [u8; 4] {
    let p = at(h, x, y);
    pixels.get_pixel(p.x.round() as u32, p.y.round() as u32).0
}

fn has_blue_near(pixels: &image::RgbaImage, p: Pos2) -> bool {
    (-5..=5).any(|dy| {
        (-5..=5).any(|dx| {
            let v = pixels.get_pixel((p.x as i32 + dx) as u32, (p.y as i32 + dy) as u32).0;
            i32::from(v[2]) > i32::from(v[0]) + 40 && i32::from(v[2]) > i32::from(v[1]) + 35
        })
    })
}

#[test]
fn image_signature_live_resize_and_move_preserve_background_and_hide_moving_handles() {
    let _gpu = gpu();
    // Original synthetic page content; a white patch over the old image would fail this test.
    const GREEN_PAGE: &[u8] = b"%PDF-1.7\n1 0 obj << /Type /Catalog /Pages 2 0 R >> endobj\n2 0 obj << /Type /Pages /Kids [3 0 R] /Count 1 /MediaBox [0 0 300 400] >> endobj\n3 0 obj << /Type /Page /Parent 2 0 R /Contents 4 0 R >> endobj\n4 0 obj << /Length 36 >> stream\n0.8 1 0.7 rg 0 0 300 400 re f\nendstream\nendobj\ntrailer << /Root 1 0 R >>\n%%EOF";
    let mut h = harness_bytes(GREEN_PAGE);
    let path = signature_file("live");
    let image = dreamlab_pdf_engine::SignatureImage::read(std::fs::File::open(&path).unwrap()).unwrap();
    h.state_mut().signature = Some(SavedSig::Image(image));
    h.state_mut().execute("sign.fill.signature");
    click(&mut h, 40.0, 250.0);
    rendered_ink(&mut h, 90.0, 250.0);
    let generation = h.state().session.get(h.state().views[0].id).unwrap().edit_generation();
    let corner = at(&h, 136.0, 234.0);
    h.drag_at(corner);
    h.run_steps(1);
    let end = at(&h, 184.0, 228.0);
    h.hover_at(end);
    // Wait only for the one-time background preparation. Later pointer frames are immediate.
    rendered_ink(&mut h, 160.0, 242.0);
    let end = at(&h, 220.0, 236.0);
    h.hover_at(end);
    h.run_steps(2);
    let resized = h.render().unwrap();
    assert!(pixel_at(&h, &resized, 200.0, 236.0)[..3].iter().all(|v| *v < 60), "ink resizes before release");
    let assert_green = |v: [u8; 4]| {
        assert!(v[1] > 230 && i32::from(v[1]) > i32::from(v[0]) + 10 && i32::from(v[1]) > i32::from(v[2]) + 10, "page content is preserved: {v:?}")
    };
    assert_green(pixel_at(&h, &resized, 90.0, 250.0));
    assert!(has_blue_near(&resized, at(&h, 220.0, 266.0)), "resizing keeps its handles visible");
    let doc = h.state().session.get(h.state().views[0].id).unwrap();
    assert_eq!(doc.edit_generation(), generation, "pointer frames never edit the document");
    assert_eq!(doc.can_undo(), Some("Add signature"));
    assert_rect(doc.info.annotations[0].rect, [40.0, 234.0, 136.0, 266.0]);
    if let Ok(dir) = std::env::var("DREAMLAB_PDF_SHOTS") {
        resized.save(format!("{dir}/image-signature-live-resize.png")).unwrap();
    }
    h.drop_at(end);
    h.run_steps(3);
    assert_eq!(h.state().session.get(h.state().views[0].id).unwrap().can_undo(), Some("Resize comment"));

    let start = at(&h, 130.0, 236.0);
    h.drag_at(start);
    h.run_steps(1);
    for (x, y) in [(140.0, 180.0), (150.0, 140.0)] {
        h.hover_at(at(&h, x, y));
        h.run_steps(2);
        let moving = h.render().unwrap();
        assert!(pixel_at(&h, &moving, x, y)[..3].iter().all(|v| *v < 60), "ink follows each pointer position");
        assert_green(pixel_at(&h, &moving, 130.0, 236.0));
        assert_green(pixel_at(&h, &moving, x - 85.0, y));
        for (hx, hy) in [
            (x - 90.0, y + 30.0),
            (x, y + 30.0),
            (x + 90.0, y + 30.0),
            (x + 90.0, y),
            (x + 90.0, y - 30.0),
            (x, y - 30.0),
            (x - 90.0, y - 30.0),
            (x - 90.0, y),
        ] {
            assert!(!has_blue_near(&moving, at(&h, hx, hy)), "moving hides the frame and all eight handles");
        }
        assert_eq!(h.state().session.get(h.state().views[0].id).unwrap().can_undo(), Some("Resize comment"));
        if y == 140.0
            && let Ok(dir) = std::env::var("DREAMLAB_PDF_SHOTS")
        {
            moving.save(format!("{dir}/image-signature-live-move.png")).unwrap();
        }
    }
    let end = at(&h, 150.0, 140.0);
    h.drop_at(end);
    h.run_steps(2);
    let released = h.render().unwrap();
    assert!(has_blue_near(&released, at(&h, 240.0, 170.0)), "the frame returns immediately on release");
    let doc = h.state().session.get(h.state().views[0].id).unwrap();
    assert_eq!(doc.can_undo(), Some("Move comment"));
    assert_eq!(doc.edit_generation(), generation + 2, "one edit for each completed gesture");
    assert_rect(doc.info.annotations[0].rect, [60.0, 110.0, 240.0, 170.0]);
    assert_eq!(h.state().views[0].comments.selected, Some((0, 0)));
    if let Ok(dir) = std::env::var("DREAMLAB_PDF_SHOTS") {
        released.save(format!("{dir}/image-signature-move-released.png")).unwrap();
    }
    h.state_mut().undo();
    h.state_mut().undo();
    h.run_steps(3);
    assert_rect(h.state().session.get(h.state().views[0].id).unwrap().info.annotations[0].rect, [40.0, 234.0, 136.0, 266.0]);
    rendered_ink(&mut h, 90.0, 250.0);
    click(&mut h, 90.0, 250.0);
    h.drag_at(at(&h, 90.0, 250.0));
    h.run_steps(1);
    h.hover_at(at(&h, 150.0, 180.0));
    rendered_ink(&mut h, 150.0, 180.0);
    assert_eq!(
        h.state().session.get(h.state().views[0].id).unwrap().can_undo(),
        Some("Add signature"),
        "moving preview is still read-only before Escape"
    );
    h.key_press(egui::Key::Escape);
    h.run_steps(2);
    assert!(h.state().views[0].comments.gesture.is_none(), "Escape must cancel before releasing the mouse");
    assert_eq!(h.state().session.get(h.state().views[0].id).unwrap().can_undo(), Some("Add signature"), "Escape must not commit");
    h.drop_at(at(&h, 150.0, 180.0));
    h.run_steps(2);
    assert!(h.state().views[0].comments.gesture.is_none());
    let doc = h.state().session.get(h.state().views[0].id).unwrap();
    assert_eq!(doc.can_undo(), Some("Add signature"), "Escape cancels without an undo step");
    assert_rect(doc.info.annotations[0].rect, [40.0, 234.0, 136.0, 266.0]);
    let cancelled = h.render().unwrap();
    assert_green(pixel_at(&h, &cancelled, 150.0, 180.0));
    std::fs::remove_file(path).unwrap();
}

#[test]
fn embedded_image_signature_live_gestures_follow_document_and_view_rotation() {
    let _gpu = gpu();
    let path = signature_file("live-rotations");
    let image = dreamlab_pdf_engine::SignatureImage::read(std::fs::File::open(&path).unwrap()).unwrap();
    for (document_rotation, view_rotation) in [(90, 0), (0, 90), (90, 270)] {
        let mut h = harness();
        h.state_mut().apply_edit(dreamlab_pdf_engine::Edit::RotatePages { pages: vec![0], degrees: document_rotation });
        while h.state().views[0].rotation != view_rotation {
            h.state_mut().views[0].rotate_view(true);
        }
        h.state_mut().set_option("zoom", "100").unwrap();
        h.state_mut().signature = Some(SavedSig::Image(image.clone()));
        h.state_mut().execute("sign.fill.signature");
        h.run_steps(3);
        // Points as displayed (from the shown page's bottom-left, y up). The signature is upright
        // as displayed, so the same points apply whatever the page's /Rotate.
        let page = h.state().session.get(h.state().views[0].id).unwrap().info.pages[0].clone();
        let u = |x: f32, y: f32| page.view_to_user(x, page.height - y);
        let [x, y] = u(40.0, 250.0);
        click(&mut h, x, y);
        let [x, y] = u(90.0, 250.0);
        rendered_ink(&mut h, x, y);
        // Future placements may use a different signature: drag the PDF's embedded image.
        h.state_mut().signature = None;
        let [x, y] = u(136.0, 234.0);
        h.drag_at(at(&h, x, y));
        h.run_steps(1);
        let [x, y] = u(184.0, 228.0);
        let end = at(&h, x, y);
        h.hover_at(end);
        let [x, y] = u(160.0, 242.0);
        rendered_ink(&mut h, x, y);
        let pixels = h.render().unwrap();
        let [x, y] = u(58.0, 254.0);
        assert!(pixel_at(&h, &pixels, x, y)[..3].iter().all(|v| *v < 60), "asymmetric ink stays upright during resize");
        let [x, y] = u(58.0, 230.0);
        assert!(pixel_at(&h, &pixels, x, y)[..3].iter().all(|v| *v > 240), "alpha isn't flipped");
        h.drop_at(end);
        h.run_steps(3);
        // The corner keeps the image's 3:1 as displayed: 144 x 48 from the top-left corner.
        let ([x0, y0], [x1, y1]) = (u(40.0, 218.0), u(184.0, 266.0));
        let rect = h.state().session.get(h.state().views[0].id).unwrap().info.annotations[0].rect;
        let want = [x0.min(x1), y0.min(y1), x0.max(x1), y0.max(y1)];
        assert!(rect.iter().zip(want).all(|(a, b)| (a - b).abs() < 0.01), "{rect:?} != {want:?}");
        let [x, y] = u(112.0, 242.0);
        h.drag_at(at(&h, x, y));
        h.run_steps(1);
        let [x, y] = u(132.0, 142.0);
        let target = at(&h, x, y);
        h.hover_at(target);
        h.run_steps(2);
        let pixels = h.render().unwrap();
        assert!(pixel_at(&h, &pixels, x, y)[..3].iter().all(|v| *v < 60), "image moves before release");
        let [x, y] = u(160.0, 242.0);
        assert!(pixel_at(&h, &pixels, x, y)[..3].iter().all(|v| *v > 240), "old ink is removed during movement");
        let [x, y] = u(204.0, 166.0);
        let corner = at(&h, x, y);
        assert!(!has_blue_near(&pixels, corner));
        h.drop_at(target);
        h.run_steps(2);
        assert!(has_blue_near(&h.render().unwrap(), corner));
    }
    std::fs::remove_file(path).unwrap();
}

#[test]
fn image_signature_corners_restore_original_aspect_after_edge_resize_and_reopen() {
    let _gpu = gpu();
    let path = signature_file("aspect");
    let image = dreamlab_pdf_engine::SignatureImage::read(std::fs::File::open(&path).unwrap()).unwrap();
    let mut h = harness();
    h.state_mut().signature = Some(SavedSig::Image(image));
    h.state_mut().execute("sign.fill.signature");
    click(&mut h, 70.0, 210.0);
    // Side handles stretch just their own axis; pointer movement along the other axis is ignored.
    for (from, to, expected) in
        [([166.0, 210.0], [214.0, 216.0], [70.0, 194.0, 214.0, 226.0]), ([142.0, 194.0], [150.0, 170.0], [70.0, 170.0, 214.0, 226.0])]
    {
        h.drag_at(at(&h, from[0], from[1]));
        h.run_steps(1);
        let end = at(&h, to[0], to[1]);
        h.hover_at(end);
        h.run_steps(2);
        h.drop_at(end);
        h.run_steps(3);
        assert_rect(h.state().session.get(h.state().views[0].id).unwrap().info.annotations[0].rect, expected);
    }
    let bytes = h.state().session.get(h.state().views[0].id).unwrap().bytes.clone();
    // Reopened PDFs have no saved signature setting: each corner must use the embedded 3:1 image,
    // rather than the stretched 144:56 annotation rectangle.
    for (hx, hy) in [(-1.0, -1.0), (1.0, -1.0), (-1.0, 1.0), (1.0, 1.0)] {
        let mut h = harness_bytes(&bytes);
        assert!(h.state().signature.is_none());
        h.state_mut().views[0].comments.selected = Some((0, 0));
        h.run_steps(3);
        rendered_ink(&mut h, 142.0, 198.0);
        let generation = h.state().session.get(h.state().views[0].id).unwrap().edit_generation();
        let (x, y) = (if hx < 0.0 { 70.0 } else { 214.0 }, if hy < 0.0 { 170.0 } else { 226.0 });
        h.drag_at(at(&h, x, y));
        h.run_steps(1);
        let end = at(&h, x + hx * 10.0, y + hy * 10.0);
        h.hover_at(end);
        let expected = [
            if hx < 0.0 { 16.0 } else { 70.0 },
            if hy < 0.0 { 160.0 } else { 170.0 },
            if hx < 0.0 { 214.0 } else { 268.0 },
            if hy < 0.0 { 226.0 } else { 236.0 },
        ];
        let ink_x = expected[0] + 198.0 * if hx < 0.0 { 0.15 } else { 0.85 };
        let pixels = rendered_ink(&mut h, ink_x, (expected[1] + expected[3]) / 2.0);
        assert!(has_blue_near(&pixels, at(&h, if hx < 0.0 { expected[0] } else { expected[2] }, if hy < 0.0 { expected[1] } else { expected[3] })));
        let doc = h.state().session.get(h.state().views[0].id).unwrap();
        assert_eq!(doc.edit_generation(), generation, "corner previews remain read-only");
        assert_rect(doc.info.annotations[0].rect, [70.0, 170.0, 214.0, 226.0]);
        if hx > 0.0
            && hy < 0.0
            && let Ok(dir) = std::env::var("DREAMLAB_PDF_SHOTS")
        {
            pixels.save(format!("{dir}/image-signature-aspect-corner.png")).unwrap();
        }
        h.drop_at(end);
        h.run_steps(3);
        let doc = h.state().session.get(h.state().views[0].id).unwrap();
        assert_rect(doc.info.annotations[0].rect, expected);
        assert_eq!(doc.edit_generation(), generation + 1);
        assert_eq!(doc.can_undo(), Some("Resize comment"));
        assert!(((expected[2] - expected[0]) / (expected[3] - expected[1]) - 3.0).abs() < 0.001);
        h.state_mut().undo();
        h.run_steps(3);
        assert_rect(h.state().session.get(h.state().views[0].id).unwrap().info.annotations[0].rect, [70.0, 170.0, 214.0, 226.0]);
        h.state_mut().redo();
        h.run_steps(3);
        assert_rect(h.state().session.get(h.state().views[0].id).unwrap().info.annotations[0].rect, expected);
    }
    std::fs::remove_file(path).unwrap();
}

#[test]
fn image_import_cancel_clear_and_errors_preserve_saved_signatures() {
    let path = signature_file("cancel");
    let mut h = harness();
    let original = SavedSig::Typed("Ada Lovelace".into());
    h.state_mut().signature = Some(original.clone());
    h.state_mut().execute("sign.fill.signature.change");
    h.run_steps(2);
    h.get_by_label("Image").click();
    h.run_steps(2);
    h.state_mut().pick_override = Some(Vec::new());
    h.get_by_label("Browse…").click();
    h.run_steps(3);
    assert!(h.state().signature_draft.image.is_none());
    browse_image(&mut h, &path);
    let loaded = h.state().signature_draft.image.clone();
    std::fs::write(&path, b"broken PNG").unwrap();
    browse_image(&mut h, &path);
    assert_eq!(h.state().signature_draft.image, loaded, "an invalid replacement keeps the previous draft");
    assert!(h.state().toast.as_ref().unwrap().0.contains("Couldn't import"));
    h.get_by_label("Clear").click();
    h.run_steps(2);
    assert!(h.state().signature_draft.saved().is_none());
    h.get_by_label("Cancel").click();
    h.run_steps(3);
    assert_eq!(h.state().signature, Some(original));
    assert!(items(&h).is_empty());
    // A picker answer from a closed dialog cannot populate a later draft.
    h.state_mut().execute("sign.fill.signature.change");
    h.run_steps(2);
    h.get_by_label("Image").click();
    h.run_steps(2);
    assert_eq!(signature_file("cancel"), path, "replace the corrupt file with a valid image for the stale-answer check");
    h.state_mut().pick_override = Some(vec![path.to_string_lossy().into_owned()]);
    h.get_by_label("Browse…").click();
    h.run_steps(1);
    h.state_mut().dialog = None;
    h.run_steps(3);
    assert!(h.state().signature_draft.image.is_none());
    // Malformed settings are ignored while legacy typed/drawn values still restore.
    let mut again = DreamLabPdfApp::new();
    again.set_option("language", "en").unwrap();
    again.restore(r#"{"signature_text":"Ada","signature_image":{"Image":"bm90IGFuIGltYWdl"},"initials":{"Image":"%%%"}}"#);
    assert_eq!(again.signature, Some(SavedSig::Typed("Ada".into())));
    assert!(again.initials.is_none());
    std::fs::remove_file(path).unwrap();
}

#[test]
fn flatten_on_save_is_off_by_default_and_round_trips() {
    let mut app = DreamLabPdfApp::new();
    assert!(!app.flatten_fill_sign_on_save);
    app.set_option("flatten-fill-sign", "true").unwrap();
    assert!(app.set_option("flatten-fill-sign", "yes").is_err());
    let mut restored = DreamLabPdfApp::new();
    restored.restore(&app.persist());
    assert!(restored.flatten_fill_sign_on_save);
    restored.set_option("flatten-fill-sign", "false").unwrap();
    let mut again = DreamLabPdfApp::new();
    again.restore(&restored.persist());
    assert!(!again.flatten_fill_sign_on_save);
}

#[test]
fn saving_flattens_fill_and_sign_only_when_the_preference_is_on() {
    use dreamlab_pdf_engine::{Edit, FillMark, NewAnnotation, Shape, Style};
    use dreamlab_pdf_ui_egui::SaveTarget;
    use dreamlab_pdf_ui_egui::fill_sign::TypeBox;

    let dir = std::env::temp_dir().join(format!("dreamlab-pdf-fill-flatten-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let mark = Edit::AddAnnotation(NewAnnotation {
        page: 0,
        shape: Shape::Mark { rect: [40.0, 80.0, 56.0, 96.0], mark: FillMark::Check },
        style: Style::default_for(&Shape::Mark { rect: [0.0, 0.0, 12.0, 12.0], mark: FillMark::Check }),
        contents: String::new(),
        author: "Ada".into(),
    });

    let mut app = DreamLabPdfApp::new();
    app.open_bytes("form.pdf", None, FIXTURE.to_vec()).unwrap();
    let id = app.views[0].id;
    app.session.apply(id, mark).unwrap();
    app.views[0].fill_text = Some(TypeBox { page: 0, at: [40.0, 200.0], text: "Typed".into(), focus: false });
    let kept = dir.join("kept.pdf");
    app.save_override = Some(kept.to_string_lossy().into_owned());
    assert!(app.save_active(SaveTarget::InPlace));
    let mut reopened = DreamLabPdfApp::new();
    reopened.open_bytes("kept.pdf", None, std::fs::read(&kept).unwrap()).unwrap();
    let texts: Vec<String> =
        reopened.session.get(reopened.views[0].id).unwrap().info.annotations.iter().map(|a| a.contents.clone().unwrap_or_default()).collect();
    assert!(texts.iter().any(|t| t == "Typed"), "an open type box is saved: {texts:?}");
    assert_eq!(reopened.session.get(reopened.views[0].id).unwrap().info.annotations.len(), 2, "the check mark stays too");

    app.views[0].fill_text = Some(TypeBox { page: 0, at: [40.0, 160.0], text: "More".into(), focus: false });
    app.flatten_fill_sign_on_save = true;
    let flat = dir.join("flat.pdf");
    app.save_override = Some(flat.to_string_lossy().into_owned());
    assert!(app.save_active(SaveTarget::InPlace));
    let mut flattened = DreamLabPdfApp::new();
    flattened.open_bytes("flat.pdf", None, std::fs::read(&flat).unwrap()).unwrap();
    let left = &flattened.session.get(flattened.views[0].id).unwrap().info.annotations;
    assert!(left.is_empty(), "text and the check mark are page content: {left:?}");
    let _ = std::fs::remove_dir_all(&dir);
}

/// Issue #299: drawn and typed signatures and initials are upright as displayed on pages with
/// `/Rotate` 90, 180 and 270, anchored at the displayed point, exactly as on an unturned page.
#[test]
fn drawn_and_typed_signatures_stay_upright_on_rotated_pages() {
    // An "L": a long stroke along the bottom and a tick up at its left end, so a turned or
    // mirrored signature shows.
    let drawn = SavedSig::Drawn(vec![vec![[0.0, 0.0], [1.0, 0.0]], vec![[0.0, 0.0], [0.0, 0.2]]]);
    let typed = SavedSig::Typed("Ada Lovelace".into());
    // (signature, initials, displayed left-centre point)
    let cases = [(&drawn, false, [40.0_f32, 60.0]), (&typed, false, [40.0, 140.0]), (&typed, true, [40.0, 230.0])];
    let ink_mask = |rotation: i64| {
        let mut session = dreamlab_pdf_engine::Session::new();
        let blank = session.create_blank(300.0, 400.0, 1).unwrap();
        let id = session.open_new("form.pdf", blank).unwrap();
        if rotation != 0 {
            session.apply(id, dreamlab_pdf_engine::Edit::RotatePages { pages: vec![0], degrees: rotation }).unwrap();
        }
        let page = session.get(id).unwrap().info.pages[0].clone();
        assert_eq!(i64::from(page.rotation), rotation);
        for (sig, initials, shown) in cases {
            let at = page.view_to_user(shown[0], shown[1]);
            let edit = dreamlab_pdf_ui_egui::fill_sign::place(0, &page, [f64::from(at[0]), f64::from(at[1])], sig, initials, "Ada").unwrap();
            session.apply(id, edit).unwrap();
        }
        let annotations = &session.get(id).unwrap().info.annotations;
        assert_eq!(annotations.len(), cases.len());
        let bytes = session.get(id).unwrap().bytes.clone();
        let mut renderer = dreamlab_pdf_render::PageRenderer::new(bytes, Default::default());
        let out = renderer.render(dreamlab_pdf_render::RenderRequest { page: 0, scale: 1.0, ..Default::default() });
        assert!(out.error.is_none(), "{:?}", out.error);
        let shown_size = if rotation % 180 == 0 { (300, 400) } else { (400, 300) };
        assert_eq!((out.width, out.height), shown_size, "rendered as displayed");
        let dark: Vec<bool> = out.rgba.as_chunks::<4>().0.iter().map(|p| p[..3].iter().all(|v| *v < 128)).collect();
        // The displayed ink box of each signature, in the band around its point.
        let boxes: Vec<[u32; 4]> = cases
            .iter()
            .map(|(_, _, shown)| {
                let (top, bottom) = ((shown[1] - 35.0) as u32, (shown[1] + 35.0) as u32);
                let mut b = [u32::MAX, u32::MAX, 0, 0];
                for y in top..bottom {
                    for x in 0..out.width {
                        if dark[(y * out.width + x) as usize] {
                            b = [b[0].min(x), b[1].min(y), b[2].max(x), b[3].max(y)];
                        }
                    }
                }
                assert!(b[0] <= b[2], "rotation {rotation}: no ink near {shown:?}");
                b
            })
            .collect();
        (dark, out.width, boxes)
    };
    let (upright, _, upright_boxes) = ink_mask(0);
    for (b, (sig, _, shown)) in upright_boxes.iter().zip(cases) {
        assert!(b[2] - b[0] > b[3] - b[1], "{sig:?} reads across: {b:?}");
        assert!(b[0].abs_diff(shown[0] as u32) <= 2, "{sig:?} starts at the point: {b:?}");
        assert!(b[1] < shown[1] as u32 && b[3] > shown[1] as u32, "{sig:?} is centred on the point: {b:?}");
    }
    // The drawn "L" has its tick at the top left, not mirrored or upside down.
    let at = |x: u32, y: u32| upright[(y * 300 + x) as usize];
    let b = upright_boxes[0];
    assert!(at(b[0] + 1, b[1] + 2) && !at(b[2] - 2, b[1] + 2) && at(b[2] - 2, b[3] - 1), "the drawn L is upright: {b:?}");
    for rotation in [90, 180, 270] {
        let (dark, width, boxes) = ink_mask(rotation);
        for (got, want) in boxes.iter().zip(&upright_boxes) {
            assert!(got.iter().zip(want).all(|(g, w)| g.abs_diff(*w) <= 1), "rotation {rotation}: displayed box {got:?}, upright {want:?}");
        }
        // Compare where both pages are shown (the turned ones are 400 x 300).
        let (mut differ, mut ink) = (0, 0);
        for y in 0..300 {
            for x in 0..300 {
                let (want, got) = (upright[(y * 300 + x) as usize], dark[(y * width + x) as usize]);
                ink += usize::from(want);
                differ += usize::from(want != got);
            }
        }
        assert!(differ * 10 < ink, "rotation {rotation}: {differ} of {ink} ink pixels differ from the unturned page");
    }
}

/// Press, move in steps and release, from one user-space point to another.
fn drag(h: &mut Harness<'static, DreamLabPdfApp>, from: (f32, f32), to: (f32, f32)) {
    let (a, b) = (at(h, from.0, from.1), at(h, to.0, to.1));
    h.hover_at(a);
    h.run_steps(1);
    h.drag_at(a);
    h.run_steps(1);
    for k in 1..=5 {
        h.hover_at(a + (b - a) * (k as f32 / 5.0));
        h.run_steps(1);
    }
    h.drop_at(b);
    h.run_steps(4);
}

fn rects(h: &Harness<'static, DreamLabPdfApp>) -> Vec<[f32; 4]> {
    let s = h.state();
    s.session.get(s.views[0].id).unwrap().info.annotations.iter().map(|a| a.rect).collect()
}

/// A placed signature moves while a Fill & Sign tool is still active (as in Acrobat), instead of
/// the drag doing nothing and a click stamping another mark on top of it. Elsewhere on the page
/// the tool still places its mark.
#[test]
fn fill_and_sign_tools_pick_up_placed_marks_to_move_and_resize_them() {
    for tool in ["sign.fill.signature", "sign.fill.initials", "sign.fill.text", "sign.fill.check", "sign.fill.date"] {
        let mut h = harness();
        h.state_mut().signature = Some(SavedSig::Typed("Ada Lovelace".into()));
        h.state_mut().initials = Some(SavedSig::Typed("AL".into()));
        h.state_mut().execute("sign.fill.signature");
        click(&mut h, 40.0, 250.0);
        let [placed] = rects(&h)[..] else { panic!("one signature: {:?}", rects(&h)) };
        assert!(h.state_mut().execute(tool));
        h.run_steps(2);
        let mid = ((placed[0] + placed[2]) / 2.0, (placed[1] + placed[3]) / 2.0);
        h.hover_at(at(&h, mid.0, mid.1));
        h.run_steps(2);
        assert_eq!(h.output().platform_output.cursor_icon, egui::CursorIcon::Move, "{tool}: a placed mark can be picked up");

        drag(&mut h, mid, (mid.0 + 40.0, mid.1 - 60.0));
        assert!(matches!(h.state().quick_tool, QuickTool::Fill(_)), "{tool}: the tool stays");
        let moved = [placed[0] + 40.0, placed[1] - 60.0, placed[2] + 40.0, placed[3] - 60.0];
        let [now] = rects(&h)[..] else { panic!("{tool}: still one mark: {:?}", rects(&h)) };
        assert_rect(now, moved);
        let doc = h.state().session.get(h.state().views[0].id).unwrap();
        assert_eq!(doc.can_undo(), Some("Move comment"), "{tool}");
        assert_eq!(h.state().views[0].comments.selected, Some((0, 0)), "{tool}");

        // The selected signature's handle resizes it.
        let corner = at(&h, moved[2], moved[1]);
        h.hover_at(corner);
        h.run_steps(2);
        h.drag_at(corner);
        h.run_steps(1);
        h.hover_at(corner + egui::vec2(30.0, 10.0));
        h.run_steps(2);
        h.drop_at(corner + egui::vec2(30.0, 10.0));
        h.run_steps(3);
        assert_eq!(h.state().session.get(h.state().views[0].id).unwrap().can_undo(), Some("Resize comment"), "{tool}");
        assert_eq!(rects(&h).len(), 1, "{tool}");

        // A click on it selects it rather than placing another mark on top.
        h.state_mut().views[0].comments.selected = None;
        let r = rects(&h)[0];
        click(&mut h, (r[0] + r[2]) / 2.0, (r[1] + r[3]) / 2.0);
        assert_eq!(rects(&h).len(), 1, "{tool}: no mark stamped on the signature");
        assert_eq!(h.state().views[0].comments.selected, Some((0, 0)), "{tool}");
        assert!(h.state().views[0].fill_text.is_none(), "{tool}: no text box opened on the signature");
    }
    // A drawn signature in a saved and reopened file (read by the viewer, not the editor).
    let mut h = harness();
    h.state_mut().signature = Some(SavedSig::Drawn(vec![vec![[0.05, 0.1], [0.3, 0.2], [0.55, 0.05], [0.95, 0.15]]]));
    h.state_mut().execute("sign.fill.signature");
    click(&mut h, 40.0, 250.0);
    let saved = h.state().session.save_bytes(h.state().views[0].id).unwrap();
    let mut h = harness_bytes(&saved);
    let [placed] = rects(&h)[..] else { panic!("one signature: {:?}", rects(&h)) };
    h.state_mut().execute("sign.fill.check");
    let mid = ((placed[0] + placed[2]) / 2.0, (placed[1] + placed[3]) / 2.0);
    drag(&mut h, mid, (mid.0 + 40.0, mid.1 - 60.0));
    assert_rect(rects(&h)[0], [placed[0] + 40.0, placed[1] - 60.0, placed[2] + 40.0, placed[3] - 60.0]);

    // Away from Fill & Sign marks, the tool still places (checks stay repeatable), also on other
    // comments.
    let mut h = harness();
    h.state_mut().signature = Some(SavedSig::Typed("Ada Lovelace".into()));
    h.state_mut().execute("sign.fill.signature");
    click(&mut h, 40.0, 250.0);
    let id = h.state().views[0].id;
    let square = dreamlab_pdf_engine::Shape::Rectangle { rect: [100.0, 80.0, 200.0, 140.0] };
    let style = dreamlab_pdf_engine::Style::default_for(&square);
    let new = dreamlab_pdf_engine::NewAnnotation { page: 0, shape: square, style, contents: String::new(), author: "Ada".into() };
    h.state_mut().session.apply(id, dreamlab_pdf_engine::Edit::AddAnnotation(new)).unwrap();
    h.run_steps(2);
    h.state_mut().execute("sign.fill.check");
    click(&mut h, 60.0, 100.0);
    click(&mut h, 150.0, 110.0);
    assert_eq!(items(&h).len(), 4, "{:?}", items(&h));
    assert_eq!(h.state().quick_tool, QuickTool::Fill(FillTool::Check));
}

/// A drawn signature resizes from its handles like typed and image ones: the corners keep its
/// shape, the strokes scale with it, and the size survives undo, redo and saving.
#[test]
fn drawn_signatures_resize_from_their_corners() {
    let mut h = harness();
    h.state_mut().signature = Some(SavedSig::Drawn(vec![vec![[0.05, 0.1], [0.3, 0.2], [0.55, 0.05], [0.95, 0.15]]]));
    h.state_mut().execute("sign.fill.signature");
    click(&mut h, 40.0, 250.0);
    let [placed] = rects(&h)[..] else { panic!("one signature: {:?}", rects(&h)) };
    assert_eq!(h.state().quick_tool, QuickTool::Select);
    assert_eq!(h.state().views[0].comments.selected, Some((0, 0)), "the placed signature is selected");

    // The top-right corner handle, dragged out and a little up.
    let corner = at(&h, placed[2], placed[3]);
    h.hover_at(corner);
    h.run_steps(2);
    assert_eq!(h.output().platform_output.cursor_icon, egui::CursorIcon::ResizeNeSw);
    h.drag_at(corner);
    h.run_steps(1);
    for k in 1..=10 {
        h.hover_at(corner + egui::vec2(6.0 * k as f32, -(k as f32)));
        h.run_steps(1);
    }
    h.drop_at(corner + egui::vec2(60.0, -10.0));
    h.run_steps(4);
    let doc = h.state().session.get(h.state().views[0].id).unwrap();
    assert_eq!(doc.can_undo(), Some("Resize comment"));
    let [now] = rects(&h)[..] else { panic!("still one signature: {:?}", rects(&h)) };
    let ratio = |r: [f32; 4]| (r[2] - r[0]) / (r[3] - r[1]);
    assert!(now[2] - now[0] > placed[2] - placed[0] + 20.0, "wider: {placed:?} -> {now:?}");
    assert!((ratio(now) - ratio(placed)).abs() < 0.02 * ratio(placed), "same shape: {placed:?} -> {now:?}");
    assert!((now[0] - placed[0]).abs() < 0.01 && (now[1] - placed[1]).abs() < 0.01, "the opposite corner stays put");

    let id = h.state().views[0].id;
    h.state_mut().session.undo(id).unwrap();
    assert_rect(rects(&h)[0], placed);
    h.state_mut().session.redo(id).unwrap();
    assert_rect(rects(&h)[0], now);
    let saved = h.state().session.save_bytes(id).unwrap();
    let h = harness_bytes(&saved);
    assert_rect(rects(&h)[0], now);
}

/// A signature placed over a form field is picked up by the Select tool: the field under it
/// doesn't take the press. Away from the signature, a click still fills the field.
#[test]
fn select_tool_picks_up_a_signature_over_a_form_field() {
    let mut h = harness_bytes(include_bytes!("data/form.pdf"));
    h.state_mut().signature = Some(SavedSig::Typed("Ada Lovelace".into()));
    h.state_mut().execute("sign.fill.signature");
    click(&mut h, 150.0, 270.0);
    let [placed] = rects(&h)[..] else { panic!("one signature: {:?}", rects(&h)) };
    // Onto the `city` text field (user space y 180..200).
    let mid_y = (placed[1] + placed[3]) / 2.0;
    let id = h.state().views[0].id;
    let index = h.state().session.get(id).unwrap().info.annotations[0].index;
    let dy = (190.0 - mid_y) as f64;
    h.state_mut().session.apply(id, dreamlab_pdf_engine::Edit::MoveAnnotation { page: 0, index, dx: 0.0, dy }).unwrap();
    h.state_mut().views[0].comments.selected = None;
    h.state_mut().quick_tool = QuickTool::Select;
    h.run_steps(3);
    let [over] = rects(&h)[..] else { panic!("one signature: {:?}", rects(&h)) };
    let mid = ((over[0] + over[2]) / 2.0, (over[1] + over[3]) / 2.0);

    h.hover_at(at(&h, mid.0, mid.1));
    h.run_steps(2);
    assert_eq!(h.output().platform_output.cursor_icon, egui::CursorIcon::Move);
    // A hand's drag: a few points per frame, so it starts while still over the field.
    let (a, b) = (at(&h, mid.0, mid.1), at(&h, mid.0, mid.1 + 80.0));
    h.drag_at(a);
    h.run_steps(1);
    for k in 1..=40 {
        h.hover_at(a + (b - a) * (k as f32 / 40.0));
        h.run_steps(1);
    }
    h.drop_at(b);
    h.run_steps(4);
    assert_rect(rects(&h)[0], [over[0], over[1] + 80.0, over[2], over[3] + 80.0]);
    assert!(h.state().views[0].forms.focus.is_none(), "the field under the signature isn't focused");

    // Clear of the signature, the field still takes the click.
    click(&mut h, 270.0, 190.0);
    assert_eq!(h.state().views[0].forms.focus.as_ref().map(|f| f.name.as_str()), Some("city"));
}
