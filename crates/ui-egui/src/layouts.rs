//! Named, encrypted DreamSpace snapshots. The small, separately sealed index
//! lets Home list layouts without reading PDF contents into memory.
use super::{Arc, DocId, DreamLabPdfApp, Sheet};
use egui::Vec2;
use serde::{Deserialize, Serialize};
use std::{
    fs,
    io::Read,
    path::{Path, PathBuf},
};
use windows_dpapi::{Scope, decrypt_data, encrypt_data};
use zeroize::Zeroizing;

type Res<T> = Result<T, String>;
type Restored = (Vec<Sheet>, Vec2, f32);
const PURPOSE: &[u8] = b"DreamLab PDF / DreamSpace / v1";
const LIMIT: usize = 128 << 20;
const BAD: &str = "Cannot read this layout. Check the file and Windows account.";
const DISK: &str = "Cannot access the encrypted DreamSpace folder.";
const LARGE: &str = "Source PDFs exceed 128 MB. Save fewer documents together.";
const CHANGED: &str = "A source changed or closed. Add its pages again before saving.";
#[derive(Serialize, Deserialize, Clone, PartialEq, Debug)]
struct Index {
    name: String,
    pages: usize,
    when: u64,
}
#[derive(Serialize, Deserialize)]
struct Card {
    source: usize,
    page: usize,
    center: Option<[f32; 2]>,
}
#[derive(Serialize, Deserialize)]
struct Scene {
    index: Index,
    camera: [f32; 2],
    zoom: f32,
    cards: Vec<Card>,
    files: Vec<(String, usize)>,
}
struct Entry {
    index: Index,
    path: PathBuf,
}
#[derive(Default)]
pub(super) struct Library {
    name: String,
    saved: Vec<Entry>,
    loaded: bool,
    note: String,
    replace: Option<PathBuf>,
    confirm: Option<(PathBuf, bool)>,
}
fn directory() -> Res<PathBuf> {
    let root = PathBuf::from(std::env::var_os("LOCALAPPDATA").ok_or(DISK)?);
    if !root.is_absolute() {
        return Err(DISK.into());
    }
    Ok(root.join("DreamLab PDF").join("DreamSpace-v1"))
}
fn checked(path: &Path) -> Res<fs::File> {
    let info = path.symlink_metadata().map_err(|_| BAD)?;
    if !info.is_file() || info.len() > ((LIMIT + 2_000_000) as u64) {
        return Err(BAD.into());
    }
    fs::File::open(path).map_err(|_| BAD.into())
}
fn index(file: &mut fs::File) -> Res<Index> {
    let mut n = [0u8; 4];
    file.read_exact(&mut n).map_err(|_| BAD)?;
    let n = u32::from_le_bytes(n) as usize;
    if n > 8192 {
        return Err(BAD.into());
    }
    let mut blob = vec![0u8; n];
    file.read_exact(&mut blob).map_err(|_| BAD)?;
    let bytes = Zeroizing::new(decrypt_data(&blob, Scope::User, Some(PURPOSE)).map_err(|_| BAD)?);
    let meta: Index = serde_json::from_slice(&bytes).map_err(|_| BAD)?;
    if meta.name.is_empty() || meta.name.len() > 256 || !(1..=250).contains(&meta.pages) {
        return Err(BAD.into());
    }
    Ok(meta)
}
fn list(dir: &Path) -> Res<Vec<Entry>> {
    let iter = match fs::read_dir(dir) {
        Ok(v) => v,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(vec![]),
        Err(_) => return Err(DISK.into()),
    };
    let mut saved = vec![];
    for item in iter.take(256).flatten() {
        let path = item.path();
        if path.extension().and_then(|v| v.to_str()) == Some("space")
            && let Ok(mut f) = checked(&path)
            && let Ok(index) = index(&mut f)
        {
            saved.push(Entry { index, path });
        }
    }
    saved.sort_by_key(|e| std::cmp::Reverse(e.index.when));
    Ok(saved)
}
fn save(app: &DreamLabPdfApp, queue: &[Sheet], camera: Vec2, zoom: f32, name: String, path: &Path) -> Res<()> {
    if !(1..=250).contains(&queue.len()) || name.is_empty() || name.len() > 256 {
        return Err("Check the layout name and page count.".into());
    }
    let when = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs());
    let meta = Index { name, pages: queue.len(), when };
    let mut scene = Scene { index: meta, camera: [camera.x, camera.y], zoom, cards: Vec::new(), files: Vec::new() };
    let mut sources: Vec<DocId> = vec![];
    let mut size = 0usize;
    for s in queue {
        let d = app.session.get(s.doc).ok_or(CHANGED)?;
        if d.info.encrypted || !d.allows_assembly() || s.page >= d.info.pages.len() || !s.source.ptr_eq(&Arc::downgrade(&d.bytes)) {
            return Err(CHANGED.into());
        }
        let source = if let Some(i) = sources.iter().position(|id| *id == s.doc) {
            i
        } else {
            size = size.saturating_add(d.bytes.len());
            if size > LIMIT {
                return Err(LARGE.into());
            }
            sources.push(s.doc);
            scene.files.push((d.name.chars().take(240).collect(), d.bytes.len()));
            sources.len() - 1
        };
        scene.cards.push(Card { source, page: s.page, center: s.center.map(|v| [v.x, v.y]) });
    }
    let label = Zeroizing::new(serde_json::to_vec(&scene.index).map_err(|_| DISK)?);
    let label = encrypt_data(&label, Scope::User, Some(PURPOSE)).map_err(|_| DISK)?;
    let header = Zeroizing::new(serde_json::to_vec(&scene).map_err(|_| DISK)?);
    if header.len() > 1_000_000 || label.len() > 8192 {
        return Err(LARGE.into());
    }
    let mut raw = Zeroizing::new(Vec::with_capacity(size + header.len() + 4));
    raw.extend((header.len() as u32).to_le_bytes());
    raw.extend_from_slice(&header);
    for id in sources {
        raw.extend_from_slice(&app.session.get(id).ok_or(CHANGED)?.bytes);
    }
    let data = encrypt_data(&raw, Scope::User, Some(PURPOSE)).map_err(|_| DISK)?;
    drop(raw);
    let mut file = Vec::with_capacity(4 + label.len() + data.len());
    file.extend((label.len() as u32).to_le_bytes());
    file.extend(label);
    file.extend(data);
    fs::create_dir_all(path.parent().ok_or(DISK)?).map_err(|_| DISK)?;
    crate::editing::write_atomically(path.to_str().ok_or(DISK)?, &file).map_err(|_| DISK.into())
}
fn restore(app: &mut DreamLabPdfApp, entry: &Entry) -> Res<Restored> {
    let mut file = checked(&entry.path)?;
    if index(&mut file)? != entry.index {
        return Err(BAD.into());
    }
    let mut data = Vec::new();
    file.take((LIMIT + 2_000_000) as u64).read_to_end(&mut data).map_err(|_| BAD)?;
    let raw = Zeroizing::new(decrypt_data(&data, Scope::User, Some(PURPOSE)).map_err(|_| BAD)?);
    drop(data);
    let n = u32::from_le_bytes(raw.get(..4).ok_or(BAD)?.try_into().map_err(|_| BAD)?) as usize;
    if n > 1_000_000 {
        return Err(BAD.into());
    }
    let scene: Scene = serde_json::from_slice(raw.get(4..4 + n).ok_or(BAD)?).map_err(|_| BAD)?;
    let valid = |v: [f32; 2]| v.iter().all(|k| k.is_finite() && k.abs() <= 1e10);
    if scene.index != entry.index
        || scene.cards.len() != entry.index.pages
        || scene.files.len() > scene.cards.len()
        || !valid(scene.camera)
        || !(scene.zoom == 0. || (0.02..=5.).contains(&scene.zoom))
    {
        return Err(BAD.into());
    }
    let mut created = Vec::new();
    // Validate all sources before changing the visible tabs or the current canvas.
    let result = (|| -> Res<Vec<Sheet>> {
        let mut ids = Vec::new();
        let mut pos = 4 + n;
        for (name, len) in &scene.files {
            let end = pos.checked_add(*len).ok_or(BAD)?;
            let bytes = raw.get(pos..end).ok_or(BAD)?;
            let found = app.views.iter().find_map(|v| {
                let doc = app.session.get(v.id)?;
                (!ids.contains(&v.id) && doc.name == *name && doc.bytes.as_slice() == bytes).then_some(v.id)
            });
            let id = if let Some(id) = found {
                id
            } else {
                let id = app.session.open(name.clone(), None, Arc::new(bytes.to_vec()), None).map_err(|e| e.to_string())?;
                created.push(id);
                id
            };
            ids.push(id);
            pos = end;
        }
        if pos != raw.len() {
            return Err(BAD.into());
        }
        let mut queue = vec![];
        for card in scene.cards {
            let id = *ids.get(card.source).ok_or(BAD)?;
            let doc = app.session.get(id).ok_or(BAD)?;
            if doc.info.encrypted
                || !doc.allows_assembly()
                || card.page >= doc.info.pages.len()
                || card.center.is_some_and(|p| !valid(p))
                || queue.iter().any(|s: &Sheet| s.doc == id && s.page == card.page)
            {
                return Err(BAD.into());
            }
            queue.push(Sheet {
                doc: id,
                name: doc.name.clone(),
                page: card.page,
                source: Arc::downgrade(&doc.bytes),
                center: card.center.map(|[x, y]| egui::vec2(x, y)),
                preview: None,
                failed: false,
            });
        }
        Ok(queue)
    })();
    let queue = match result {
        Ok(q) => q,
        Err(e) => {
            for id in created {
                app.session.close(id);
            }
            return Err(e);
        }
    };
    for id in created {
        if let Some(doc) = app.session.get(id) {
            app.views.push(crate::DocView::new(id, &doc.info, app.view_defaults));
        }
    }
    if app.active.is_none() {
        app.active = app.views.iter().position(|v| queue.first().is_some_and(|s| s.doc == v.id));
    }
    Ok((queue, egui::vec2(scene.camera[0], scene.camera[1]), scene.zoom))
}

impl Library {
    fn refresh(&mut self) {
        self.loaded = true;
        match directory().and_then(|d| list(&d)) {
            Ok(entries) => self.saved = entries,
            Err(e) => self.note = e,
        }
    }
    fn target(&mut self) -> Res<Option<PathBuf>> {
        let mut name = self.name.trim().to_owned();
        if name.is_empty() {
            let mut n = 1;
            loop {
                name = format!("Layout {n}");
                if !self.saved.iter().any(|e| e.index.name.eq_ignore_ascii_case(&name)) {
                    break;
                }
                n += 1;
            }
        }
        self.name = name;
        if let Some(entry) = self.saved.iter().find(|e| e.index.name.eq_ignore_ascii_case(&self.name)) {
            self.replace = Some(entry.path.clone());
            self.note.clear();
            return Ok(None);
        }
        if self.saved.len() >= 64 {
            return Err("Delete a layout to free a slot. You can keep 64 layouts.".into());
        }
        Ok(Some(directory()?.join(format!("{:016x}.space", getrandom::u64().map_err(|_| DISK)?))))
    }
    pub(super) fn save_controls(&mut self, ui: &mut egui::Ui, app: &DreamLabPdfApp, queue: &[Sheet], camera: Vec2, zoom: f32) {
        if !self.loaded {
            self.refresh();
        }
        let mut dest = None;
        ui.horizontal_wrapped(|ui| {
            if ui.add(egui::TextEdit::singleline(&mut self.name).hint_text(tl!("Layout name")).desired_width(136.).char_limit(60)).changed() {
                self.replace = None;
                self.confirm = None;
                self.note.clear();
            }
            if self.replace.is_some() {
                if ui.add_enabled(!queue.is_empty(), egui::Button::new(tl!("Replace layout"))).clicked() {
                    dest = self.replace.take();
                }
                if ui.button(tl!("Cancel")).clicked() {
                    self.replace = None;
                }
            } else if ui.add_enabled(!queue.is_empty(), egui::Button::new(tl!("Save layout"))).clicked() {
                self.confirm = None;
                match self.target() {
                    Ok(path) => dest = path,
                    Err(e) => self.note = e,
                }
            }
        });
        if let Some(path) = dest {
            match save(app, queue, camera, zoom, self.name.clone(), &path) {
                Ok(()) => {
                    self.note = tl!("Layout saved").to_string();
                    self.refresh();
                }
                Err(e) => self.note = e,
            }
        }
        ui.horizontal_wrapped(|ui| {
            ui.small(tl!("Includes full PDFs · encrypted for your Windows account"));
            if !self.note.is_empty() {
                ui.strong(&self.note);
            }
        });
    }
    pub(super) fn panel(&mut self, ui: &mut egui::Ui, app: &mut DreamLabPdfApp, queue: &[Sheet], camera: Vec2, zoom: f32) -> Option<Restored> {
        ui.strong(tl!("Saved layouts"));
        self.save_controls(ui, app, queue, camera, zoom);
        let mut action = None;
        if !self.saved.is_empty() {
            egui::ScrollArea::vertical().id_salt("saved-layouts").max_height(132.).show(ui, |ui| {
                for (i, e) in self.saved.iter().enumerate() {
                    ui.push_id(&e.path, |ui| {
                        ui.label(format!("{}  ·  {} {}", e.index.name, e.index.pages, tl!("pages")));
                        ui.horizontal_wrapped(|ui| {
                            if let Some((path, delete)) = &self.confirm
                                && *path == e.path
                            {
                                if ui.button(if *delete { tl!("Delete layout") } else { tl!("Replace current canvas") }).clicked() {
                                    action = Some((i, *delete));
                                }
                                if ui.button(tl!("Cancel")).clicked() {
                                    self.confirm = None;
                                }
                            } else {
                                if ui.button(tl!("Load layout")).clicked() {
                                    self.replace = None;
                                    if queue.is_empty() {
                                        action = Some((i, false));
                                    } else {
                                        self.confirm = Some((e.path.clone(), false));
                                    }
                                }
                                if ui.button(tl!("Delete")).clicked() {
                                    self.replace = None;
                                    self.confirm = Some((e.path.clone(), true));
                                }
                            }
                        });
                    });
                }
            });
        }
        ui.separator();
        let (i, delete) = action?;
        self.confirm = None;
        let e = self.saved.get(i)?;
        if delete {
            self.note = match fs::remove_file(&e.path) {
                Ok(()) => tl!("Layout deleted").to_string(),
                Err(_) => DISK.into(),
            };
            self.refresh();
            return None;
        }
        match restore(app, e) {
            Ok(out) => {
                self.name = e.index.name.clone();
                self.note.clear();
                Some(out)
            }
            Err(err) => {
                self.note = err;
                None
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn encrypted_layout_round_trip() {
        let root = std::env::var_os("DREAMLAB_TEST_PROFILE").map(PathBuf::from).unwrap_or_else(std::env::temp_dir);
        let dir = root.join(format!("Space-test-{:016x}", getrandom::u64().unwrap()));
        let path = dir.join("one.space");
        let mut app = DreamLabPdfApp::new();
        let bytes=b"%PDF-1.7\n1 0 obj << /Type /Catalog /Pages 2 0 R >> endobj\n2 0 obj << /Type /Pages /Kids [3 0 R 4 0 R] /Count 2 /MediaBox [0 0 300 400] >> endobj\n3 0 obj << /Type /Page /Parent 2 0 R >> endobj\n4 0 obj << /Type /Page /Parent 2 0 R >> endobj\ntrailer << /Root 1 0 R >>\n%%EOF".to_vec();
        let id = app.session.open("Secret-source.pdf", None, Arc::new(bytes), None).unwrap();
        let doc = app.session.get(id).unwrap();
        let queue = [1, 0].map(|page| Sheet {
            doc: id,
            page,
            name: doc.name.clone(),
            source: Arc::downgrade(&doc.bytes),
            center: Some(egui::vec2(23., page as f32 * 90.)),
            failed: false,
            preview: None,
        });
        let camera = egui::vec2(34., -78.);
        save(&app, &queue, camera, 1.75, "Secret layout".into(), &path).unwrap();
        drop(app);
        assert!(!fs::read(&path).unwrap().windows(6).any(|s| s == b"Secret"));
        let entries = list(&dir).unwrap();
        let mut restarted = DreamLabPdfApp::new();
        let (q, cam, z) = restore(&mut restarted, &entries[0]).unwrap();
        assert_eq!((cam, z), (camera, 1.75));
        assert_eq!((q[0].page, q[1].page), (1, 0));
        assert_eq!(q[0].center, queue[0].center);
        assert_eq!(restarted.views.len(), 1);
        restore(&mut restarted, &entries[0]).unwrap();
        assert_eq!(restarted.views.len(), 1);
        fs::write(&path, b"invalid").unwrap();
        assert!(restore(&mut restarted, &entries[0]).is_err());
        fs::remove_file(path).unwrap();
        fs::remove_dir(dir).unwrap();
    }
}
