//! Local reading, photo capture and assembly from open tabs.
use crate::DreamLabPdfApp;
use dreamlab_pdf_engine::DocId;
use dreamlab_pdf_render::{PageRenderer, RenderRequest, RequestKind};
use std::sync::{Arc, Weak, mpsc};
use std::time::Duration;

#[path = "board.rs"]
mod board;
#[cfg(windows)]
#[path = "layouts.rs"]
mod layouts;

#[derive(Default)]
pub(crate) struct Tools {
    reader: Reader,
    queue: Vec<Sheet>,
    board: board::Board,
    message: String,
    tool: usize,
}

#[derive(Default)]
struct Reader {
    key: Option<(DocId, usize, Weak<Vec<u8>>)>,
    waiting: Option<mpsc::Receiver<Result<(String, bool), String>>>,
    text: String,
    scanned: bool,
    size: f32,
    leading: f32,
    #[cfg(windows)]
    voice: Voice,
}

struct Sheet {
    doc: DocId,
    name: String,
    page: usize,
    source: Weak<Vec<u8>>,
    center: Option<egui::Vec2>,
    preview: Option<egui::TextureHandle>,
    failed: bool,
}
struct DragSheet(usize);

#[cfg(windows)]
#[derive(Default)]
struct Voice {
    player: Option<windows::Media::Playback::MediaPlayer>,
    ready: Option<mpsc::Receiver<Result<windows::Media::SpeechSynthesis::SpeechSynthesisStream, String>>>,
    paused: bool,
}
#[cfg(windows)]
impl Drop for Voice {
    fn drop(&mut self) {
        if let Some(p) = self.player.take() {
            let _ = p.Close();
        }
    }
}
#[cfg(windows)]
impl Voice {
    fn show(&mut self, ui: &mut egui::Ui, text: &str) -> Result<(), String> {
        use windows::Media::{Playback::MediaPlayer, SpeechSynthesis::SpeechSynthesizer};
        if let Some(rx) = &self.ready {
            match rx.try_recv() {
                Ok(result) => {
                    self.ready = None;
                    let stream = result?;
                    let p = MediaPlayer::new().map_err(|e| e.to_string())?;
                    p.SetStreamSource(&stream).and_then(|()| p.Play()).map_err(|e| e.to_string())?;
                    self.player = Some(p);
                }
                Err(mpsc::TryRecvError::Empty) => {
                    ui.spinner();
                    ui.ctx().request_repaint_after(Duration::from_millis(120));
                }
                Err(_) => {
                    self.ready = None;
                    return Err(tl!("Speech unavailable. Check your installed Windows voice.").into());
                }
            }
        }
        if let Some(p) = &self.player {
            if ui.button(if self.paused { tl!("Resume") } else { tl!("Pause") }).clicked() {
                (if self.paused { p.Play() } else { p.Pause() }).map_err(|e| e.to_string())?;
                self.paused = !self.paused;
            }
        }
        if self.player.is_some() || self.ready.is_some() {
            if ui.button(tl!("Stop reading")).clicked() {
                *self = Self::default();
            }
        } else if ui.button(tl!("Read aloud")).clicked() {
            let (tx, rx) = mpsc::channel();
            let words = text.to_owned();
            std::thread::Builder::new()
                .name("dreamread-voice".into())
                .spawn(move || {
                    let result =
                        SpeechSynthesizer::new().and_then(|s| s.SynthesizeTextToStreamAsync(&windows::core::HSTRING::from(words.as_str()))?.join());
                    let _ = tx.send(result.map_err(|e| e.to_string()));
                })
                .map_err(|e| e.to_string())?;
            self.ready = Some(rx);
            ui.ctx().request_repaint();
        }
        Ok(())
    }
}

fn read_page(bytes: Arc<Vec<u8>>, page: usize, scale: f32) -> Result<(String, bool), String> {
    let mut renderer = PageRenderer::new(bytes, Default::default());
    let result = renderer.render(RenderRequest { page, kind: RequestKind::Text, ..Default::default() });
    let mut text = result.text.map(|v| v.plain_text()).unwrap_or_default();
    let scanned = text.trim().is_empty();
    if scanned {
        #[cfg(windows)]
        {
            use windows::{
                Graphics::Imaging::{BitmapPixelFormat, SoftwareBitmap},
                Media::Ocr::OcrEngine,
                Security::Cryptography::CryptographicBuffer,
            };
            let shot = renderer.render(RenderRequest { page, scale, ..Default::default() });
            if let Some(e) = shot.error {
                return Err(e);
            }
            let recognize = || -> windows::core::Result<String> {
                let gray: Vec<_> = shot.rgba.chunks_exact(4).map(|px| px[1]).collect();
                let buffer = CryptographicBuffer::CreateFromByteArray(&gray)?;
                let bitmap = SoftwareBitmap::CreateCopyFromBuffer(&buffer, BitmapPixelFormat::Gray8, shot.width as i32, shot.height as i32)?;
                let result = OcrEngine::TryCreateFromUserProfileLanguages()?.RecognizeAsync(&bitmap)?.join()?;
                let mut out = String::new();
                for line in result.Lines()? {
                    out.push_str(&line.Text()?.to_string_lossy());
                    out.push('\n');
                }
                Ok(out)
            };
            text = recognize().map_err(|e| e.to_string())?;
        }
        #[cfg(not(windows))]
        let _ = scale;
    }
    if text.trim().is_empty() {
        return Err("No readable text found. Try a different page or run OCR.".into());
    }
    if text.len() > 100_000 {
        return Err("This page exceeds the reader's 100 KB limit.".into());
    }
    let paragraphs = text.replace("\r\n", "\n").split("\n\n").map(|p| p.split_whitespace().collect::<Vec<_>>().join(" ")).collect::<Vec<_>>();
    Ok((paragraphs.join("\n\n"), scanned))
}

impl Tools {
    pub(crate) fn stop_reading(&mut self) {
        #[cfg(windows)]
        {
            self.reader.voice = Voice::default();
        }
    }
    pub fn show(&mut self, app: &mut DreamLabPdfApp, ui: &mut egui::Ui, tool: usize) {
        if self.tool != tool {
            self.stop_reading();
            self.message.clear();
            self.tool = tool;
        }
        match tool {
            0 => self.read(app, ui),
            1 => self.capture(app, ui),
            _ => self.space(app, ui),
        }
        if !self.message.is_empty() {
            ui.separator();
            ui.label(&self.message);
        }
    }
    fn read(&mut self, app: &mut DreamLabPdfApp, ui: &mut egui::Ui) {
        let Some((idx, id)) = app.active_ids() else {
            self.stop_reading();
            ui.label(tl!("Open a PDF to start reading."));
            return;
        };
        let Some(doc) = app.session.get(id) else { return };
        if doc.info.encrypted {
            self.stop_reading();
            ui.label(tl!("The reader is unavailable for protected documents."));
            return;
        }
        let page = app.views[idx].current;
        let Some(info) = doc.info.pages.get(page) else { return };
        let reader = &mut self.reader;
        if reader.size == 0. {
            reader.size = 19.;
            reader.leading = 1.55;
        }
        if !reader.key.as_ref().is_some_and(|(a, b, c)| *a == id && *b == page && c.ptr_eq(&Arc::downgrade(&doc.bytes))) {
            #[cfg(windows)]
            {
                reader.voice = Voice::default();
            }
            reader.key = Some((id, page, Arc::downgrade(&doc.bytes)));
            reader.text.clear();
            self.message.clear();
            let bytes = doc.bytes.clone();
            let scale = (1800. / info.width.max(info.height).max(1.)).min(3.);
            let (tx, rx) = mpsc::channel();
            reader.waiting = Some(rx);
            let work = move || {
                let _ = tx.send(read_page(bytes, page, scale));
            };
            #[cfg(not(target_arch = "wasm32"))]
            if let Err(e) = std::thread::Builder::new().name("dreamread".into()).spawn(work) {
                self.message = e.to_string();
                reader.waiting = None;
            }
            #[cfg(target_arch = "wasm32")]
            work();
        }
        if let Some(rx) = &reader.waiting {
            match rx.try_recv() {
                Ok(result) => {
                    reader.waiting = None;
                    match result {
                        Ok((words, ocr)) => {
                            reader.text = words;
                            reader.scanned = ocr;
                        }
                        Err(e) => self.message = e,
                    }
                }
                Err(mpsc::TryRecvError::Empty) => {
                    ui.spinner();
                    ui.ctx().request_repaint_after(Duration::from_millis(120));
                }
                Err(_) => {
                    reader.waiting = None;
                    self.message = tl!("Could not read this page.").into();
                }
            }
        }
        let count = doc.info.pages.len();
        ui.horizontal_wrapped(|ui| {
            if ui.add_enabled(page > 0, egui::Button::new(tl!("Previous"))).clicked() {
                app.views[idx].go_to_page(page.saturating_sub(1));
            }
            ui.strong(format!("{} {} / {count}", tl!("Page"), page + 1));
            if ui.add_enabled(page + 1 < count, egui::Button::new(tl!("Next"))).clicked() {
                app.views[idx].go_to_page(page + 1);
            }
        });
        ui.horizontal_wrapped(|ui| {
            ui.label(tl!("Text size"));
            ui.add(egui::DragValue::new(&mut reader.size).range(12.0..=42.0).suffix(" pt"));
            ui.label(tl!("Line spacing"));
            ui.add(egui::DragValue::new(&mut reader.leading).speed(0.02).range(1.15..=2.5).suffix(" ×"));
        });
        if reader.text.is_empty() {
            return;
        }
        ui.horizontal_wrapped(|ui| {
            #[cfg(windows)]
            if let Err(e) = reader.voice.show(ui, &reader.text) {
                self.message = e;
            }
            ui.small(format!("{} {}", reader.text.split_whitespace().count(), tl!("words")));
            if reader.scanned {
                ui.small(tl!("Local OCR · check the original"));
            }
        });
        ui.separator();
        let mut job = egui::text::LayoutJob::default();
        job.append(
            &reader.text,
            0.,
            egui::TextFormat {
                font_id: egui::FontId::proportional(reader.size),
                line_height: Some(reader.size * reader.leading),
                color: ui.visuals().text_color(),
                ..Default::default()
            },
        );
        egui::ScrollArea::vertical().id_salt(("read", id, page)).max_height(450.).show(ui, |ui| {
            ui.add(egui::Label::new(job).wrap().selectable(true));
        });
    }
    fn capture(&mut self, app: &mut DreamLabPdfApp, ui: &mut egui::Ui) {
        ui.strong(tl!("Bring in a scan"));
        ui.label(tl!("Choose photos saved on this computer, including phone scans transferred over USB. Each photo becomes a page."));
        ui.horizontal_wrapped(|ui| {
            if ui.button(tl!("Import photos")).clicked() {
                app.run_command("create.images");
            }
            if ui.button(tl!("From clipboard")).clicked() {
                app.run_command("create.clipboard");
            }
        });
        ui.separator();
        let Some((index, id)) = app.active_ids() else { return };
        let Some(doc) = app.session.get(id) else { return };
        let page = app.views[index].current;
        ui.strong(format!("{}  ·  {} {}", doc.name, tl!("Page"), page + 1));
        let allowed = doc.allows_assembly() && !doc.info.encrypted && !doc.is_signed();
        ui.label(tl!("Detect the paper edges and straighten the photo in a new, flattened PDF. Keep the source tab for its text and forms."));
        if ui.add_enabled(allowed, egui::Button::new(tl!("Straighten a copy"))).clicked() {
            let result = (|| -> Result<(), String> {
                let corners =
                    app.session.detect_camera_corners(id, page).ok_or_else(|| tl!("No clear paper edges. Try manual corners.").to_string())?;
                let bytes = app.session.extract(id, &[page]).map_err(|e| e.to_string())?;
                let copy = app.session.open_new("DreamCapture.pdf", bytes).map_err(|e| e.to_string())?;
                if let Err(e) = app.session.enhance_camera_page(copy, 0, corners) {
                    app.session.close(copy);
                    return Err(e.to_string());
                }
                activate(app, copy)
            })();
            self.message = result.err().unwrap_or_else(|| tl!("Straightened copy opened. Review its edges before saving.").into());
        }
        ui.horizontal_wrapped(|ui| {
            if ui.add_enabled(allowed, egui::Button::new(tl!("Manual corners"))).clicked() {
                app.run_command("ocr.enhance_camera");
                self.message = tl!("Return to the page to adjust the corners on this document.").into();
            }
            if ui.button(tl!("Import signature")).clicked() {
                app.run_command("sign.fill.signature.change");
            }
        });
    }
    fn space(&mut self, app: &mut DreamLabPdfApp, ui: &mut egui::Ui) {
        #[cfg(windows)]
        self.board.saved_layouts(ui, app, &mut self.queue);
        ui.strong(tl!("Open documents"));
        ui.small(tl!("Collect pages in any order. If a source changes, remove its old pages and add them again."));
        for view in &app.views {
            let Some(doc) = app.session.get(view.id) else { continue };
            let count = doc.info.pages.len();
            ui.push_id(view.id, |ui| {
                ui.label(&doc.name);
                if doc.info.encrypted || !doc.allows_assembly() {
                    ui.small(tl!("Protected or unavailable for assembly"));
                    return;
                }
                let mut page = ui.data(|d| d.get_temp::<usize>(ui.id().with("number"))).unwrap_or(view.current + 1).clamp(1, count.max(1));
                let mut add = |p: usize| {
                    if p < count && self.queue.len() < 250 && !self.queue.iter().any(|s| s.doc == view.id && s.page == p) {
                        self.queue.push(Sheet {
                            doc: view.id,
                            name: doc.name.clone(),
                            page: p,
                            source: Arc::downgrade(&doc.bytes),
                            center: None,
                            preview: None,
                            failed: false,
                        });
                        self.message.clear();
                    }
                };
                ui.horizontal_wrapped(|ui| {
                    if app.active_ids().is_some_and(|(_, id)| id == view.id) && ui.button(tl!("Add current page")).clicked() {
                        add(view.current);
                    }
                    ui.add(egui::DragValue::new(&mut page).range(1..=count.max(1)));
                    ui.small(format!("/ {count}"));
                    if ui.button(tl!("Add page")).clicked() {
                        add(page - 1);
                    }
                    if count <= 250 && ui.button(tl!("Add all")).clicked() {
                        for p in 0..count {
                            add(p);
                        }
                    }
                });
                ui.data_mut(|d| d.insert_temp(ui.id().with("number"), page));
            });
        }
        ui.separator();
        ui.strong(format!("{}  ·  {} / 250", tl!("Page order"), self.queue.len()));
        if ui.button(tl!("Open infinite canvas")).clicked() {
            self.board.open = true;
        }
        ui.small(tl!("Arrange page previews freely, then set the reading order on the canvas."));
        ui.small(tl!("Drag a page number or use the arrows. Each source page appears once."));
        let mut move_to = None;
        let mut erase = None;
        let mut valid = !self.queue.is_empty();
        egui::ScrollArea::vertical().id_salt("page-order").max_height(270.).show(ui, |ui| {
            for (n, s) in self.queue.iter().enumerate() {
                let unchanged = app.session.get(s.doc).is_some_and(|d| s.source.ptr_eq(&Arc::downgrade(&d.bytes)));
                valid &= unchanged;
                let response = ui
                    .horizontal_wrapped(|ui| {
                        ui.dnd_drag_source(ui.id().with(("sheet", n)), DragSheet(n), |ui| {
                            ui.strong(format!("{:02}", n + 1));
                        });
                        if ui.add_enabled(n > 0, egui::Button::new("↑")).clicked() {
                            move_to = Some((n, n.saturating_sub(1)));
                        }
                        if ui.add_enabled(n + 1 < self.queue.len(), egui::Button::new("↓")).clicked() {
                            move_to = Some((n, n + 1));
                        }
                        if ui.small_button(tl!("Remove")).clicked() {
                            erase = Some(n);
                        }
                        ui.label(format!("{} {}  ·  {}", tl!("Page"), s.page + 1, s.name));
                        if !unchanged {
                            ui.colored_label(ui.visuals().warn_fg_color, tl!("Source changed or closed"));
                        }
                    })
                    .response;
                if let Some(from) = response.dnd_release_payload::<DragSheet>() {
                    move_to = Some((from.0, n));
                }
            }
        });
        if let Some(i) = erase {
            self.queue.remove(i);
        } else if let Some((i, j)) = move_to
            && i < self.queue.len()
            && j < self.queue.len()
        {
            let s = self.queue.remove(i);
            self.queue.insert(j, s);
        }
        ui.small(tl!("The new PDF may retain source attachments. Signatures do not carry over as valid signatures."));
        let build = ui.add_enabled(valid && !self.queue.is_empty(), egui::Button::new(tl!("Create combined copy"))).clicked();
        let board_build = self.board.show(app, ui.ctx(), &mut self.queue);
        if (build || board_build)
            && !self.queue.is_empty()
            && self.queue.iter().all(|s| {
                app.session.get(s.doc).is_some_and(|d| !d.info.encrypted && d.allows_assembly() && s.source.ptr_eq(&Arc::downgrade(&d.bytes)))
            })
        {
            let mut sources = Vec::new();
            let mut groups = Vec::new();
            for s in &self.queue {
                let Some(bytes) = s.source.upgrade() else { return };
                sources.push((s.name.clone(), bytes, Some((s.page + 1).to_string())));
                groups.push(s.doc.0);
            }
            let result = app
                .session
                .combine_grouped(&sources, &groups, &[])
                .map_err(|e| e.to_string())
                .and_then(|data| app.session.open_new("DreamSpace.pdf", data).map_err(|e| e.to_string()))
                .and_then(|id| activate(app, id));
            self.message = result.err().unwrap_or_else(|| tl!("Combined copy opened in a new tab.").into());
        }
    }
}

fn activate(app: &mut DreamLabPdfApp, id: DocId) -> Result<(), String> {
    let doc = app.session.get(id).ok_or("Could not open the new document.")?;
    app.views.push(crate::DocView::new(id, &doc.info, app.view_defaults));
    app.active = Some(app.views.len() - 1);
    app.select_mode(crate::Mode::Read);
    Ok(())
}
