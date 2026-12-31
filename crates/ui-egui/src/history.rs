//! Encrypted checkpoint files. No path, title or PDF content is written in
//! plaintext. Each record stands alone so a damaged record cannot block others.
use super::{MAX_HISTORY, MAX_PDF, MAX_VERSIONS, Meta, Res, Snapshot};
use std::{
    fs,
    io::Read,
    path::{Path, PathBuf},
    sync::Arc,
};
use windows_dpapi::{Scope, decrypt_data, encrypt_data};
use zeroize::Zeroizing;
const PURPOSE: &[u8] = b"DreamLab PDF / DreamTime / v1";
const FAILED: &str = "Encrypted version storage unavailable.";
const BUFFER: usize = 65536;

fn folder() -> Res<PathBuf> {
    let root = PathBuf::from(std::env::var_os("LOCALAPPDATA").ok_or(FAILED)?);
    if !root.is_absolute() {
        return Err(FAILED.into());
    }
    Ok(root.join("DreamLab PDF").join("DreamTime-v1"))
}
fn encode(s: &Snapshot) -> Res<Vec<u8>> {
    let bytes = s.bytes.as_ref().ok_or(FAILED)?;
    let plain = Zeroizing::new(serde_json::to_vec(&(&s.meta, s.size)).map_err(|_| FAILED)?);
    let header = encrypt_data(&plain, Scope::User, Some(PURPOSE)).map_err(|_| FAILED)?;
    if header.len() > BUFFER / 2 || bytes.len() > MAX_PDF || bytes.len() != s.size || bytes.is_empty() {
        return Err(FAILED.into());
    }
    // Bind the PDF to its opaque metadata while allowing fast library scans.
    let body = encrypt_data(bytes.as_slice(), Scope::User, Some(&header)).map_err(|_| FAILED)?;
    let mut sealed = Vec::with_capacity(body.len() + header.len() + 8);
    sealed.extend_from_slice(b"DLT2");
    sealed.extend((header.len() as u32).to_le_bytes());
    sealed.extend_from_slice(&header);
    sealed.extend_from_slice(&body);
    Ok(sealed)
}
fn decode(file: &Path, remaining: usize, materialize: bool) -> Option<Snapshot> {
    let remaining = remaining.min(MAX_PDF);
    let max = remaining + BUFFER;
    let info = fs::symlink_metadata(file).ok()?;
    if !info.is_file() || info.len() > max as u64 {
        return None;
    }
    let mut input = fs::File::open(file).ok()?;
    let mut prefix = [0u8; 4];
    input.read_exact(&mut prefix).ok()?;
    if &prefix == b"DLT2" {
        input.read_exact(&mut prefix).ok()?;
        let n = u32::from_le_bytes(prefix) as usize;
        if n == 0 || n > BUFFER / 2 {
            return None;
        }
        let mut header = vec![0; n];
        input.read_exact(&mut header).ok()?;
        let plain = Zeroizing::new(decrypt_data(&header, Scope::User, Some(PURPOSE)).ok()?);
        let (meta, size): (Meta, usize) = serde_json::from_slice(&plain).ok()?;
        let body_len = (info.len() as usize).checked_sub(n + 8)?;
        if meta.pages == 0 || size == 0 || size > remaining || body_len < size || body_len > size + BUFFER {
            return None;
        }
        let bytes = if materialize {
            let mut body = Vec::with_capacity(body_len);
            input.take(body_len as u64 + 1).read_to_end(&mut body).ok()?;
            if body.len() != body_len {
                return None;
            }
            let data = decrypt_data(&body, Scope::User, Some(&header)).ok()?;
            if data.len() != size {
                return None;
            }
            Some(Arc::new(data))
        } else {
            None
        };
        return Some(Snapshot { id: None, file: Some(file.to_owned()), meta, bytes, size });
    }
    // v1 kept metadata and content in one DPAPI envelope.
    let mut sealed = prefix.to_vec();
    input.take(max as u64 + 1).read_to_end(&mut sealed).ok()?;
    if sealed.is_empty() || sealed.len() > max {
        return None;
    }
    let plain = Zeroizing::new(decrypt_data(&sealed, Scope::User, Some(PURPOSE)).ok()?);
    let n = u32::from_le_bytes(plain.get(..4)?.try_into().ok()?) as usize;
    if n > BUFFER / 2 {
        return None;
    }
    let meta: Meta = serde_json::from_slice(plain.get(4..4 + n)?).ok()?;
    let bytes = plain.get(4 + n..)?;
    if bytes.is_empty() || bytes.len() > remaining || meta.pages == 0 {
        return None;
    }
    Some(Snapshot { id: None, file: Some(file.to_owned()), meta, size: bytes.len(), bytes: materialize.then(|| Arc::new(bytes.to_vec())) })
}
pub(super) fn restore(file: &Path, expected: &Snapshot) -> Res<super::Pdf> {
    decode(file, MAX_PDF, true)
        .filter(|s| s.meta == expected.meta && s.size == expected.size)
        .and_then(|s| s.bytes)
        .ok_or_else(|| "Cannot open this checkpoint. It may be missing, changed or damaged.".into())
}
pub(super) fn save(s: &Snapshot) -> Res<PathBuf> {
    save_to(s, &folder()?)
}
fn save_to(s: &Snapshot, dir: &Path) -> Res<PathBuf> {
    fs::create_dir_all(dir).map_err(|_| FAILED)?;
    let key = getrandom::u64().map_err(|_| FAILED)?;
    let file = dir.join(format!("{key:016x}.dpapi"));
    if file.exists() {
        return Err(FAILED.into());
    }
    let sealed = encode(s)?;
    crate::editing::write_atomically(file.to_str().ok_or(FAILED)?, &sealed).map_err(|_| FAILED)?;
    Ok(file)
}
pub(super) fn load() -> Res<(Vec<Snapshot>, bool)> {
    read_dir(&folder()?)
}
fn read_dir(dir: &Path) -> Res<(Vec<Snapshot>, bool)> {
    let mut versions = Vec::new();
    let items = match fs::read_dir(dir) {
        Ok(v) => v,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok((versions, false)),
        Err(_) => return Err(FAILED.into()),
    };
    let mut remaining = MAX_HISTORY;
    let mut skipped = false;
    for item in items.take(MAX_VERSIONS * 4) {
        let Ok(entry) = item else {
            skipped = true;
            continue;
        };
        let file = entry.path();
        if file.extension().and_then(|s| s.to_str()) != Some("dpapi") || !entry.file_type().is_ok_and(|t| t.is_file()) {
            continue;
        }
        if versions.len() >= MAX_VERSIONS {
            skipped = true;
            break;
        }
        if let Some(version) = decode(&file, remaining, false) {
            remaining -= version.size;
            versions.push(version);
        } else {
            skipped = true;
        }
    }
    versions.sort_by_key(|s| (s.meta.when, s.meta.nanos));
    Ok((versions, skipped))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn legacy_and_expanded_history() {
        let base = std::env::var_os("DREAMLAB_TEST_PROFILE").map(PathBuf::from).unwrap_or_else(std::env::temp_dir);
        let dir = base.join(format!("DreamTime-{:016x}", getrandom::u64().unwrap()));
        fs::create_dir_all(&dir).unwrap();
        let legacy = dir.join("old.dpapi");
        let header = br#"{"source":"Old.pdf","path":null,"when":0,"name":"Original","pages":1}"#;
        let mut plain = (header.len() as u32).to_le_bytes().to_vec();
        plain.extend_from_slice(header);
        plain.extend_from_slice(b"%PDF-old");
        fs::write(&legacy, encrypt_data(&plain, Scope::User, Some(PURPOSE)).unwrap()).unwrap();
        let mut paths = vec![legacy];
        for nanos in (1..=18).rev() {
            let s = Snapshot {
                id: None,
                file: None,
                meta: Meta { source: "New.pdf".into(), path: None, when: 951782400, nanos, name: format!("Saved {nanos}"), pages: 1 },
                size: 8,
                bytes: Some(Arc::new(b"%PDF-new".to_vec())),
            };
            paths.push(save_to(&s, &dir).unwrap());
        }
        let (items, skipped) = read_dir(&dir).unwrap();
        assert!(!skipped);
        assert_eq!(items.len(), 19);
        assert!(items.iter().all(|s| s.bytes.is_none()));
        assert_eq!(items[0].read().unwrap().as_slice(), b"%PDF-old");
        assert!(items[0].found("original"));
        assert!(items[1].found("2000-02-29"));
        assert_eq!(items[18].meta.nanos, 18);
        assert_eq!(items[18].read().unwrap().as_slice(), b"%PDF-new");
        assert!(decode(&paths[1], 7, false).is_none());
        for path in paths {
            fs::remove_file(path).unwrap();
        }
        fs::remove_dir(dir).unwrap();
    }
    #[test]
    fn encrypted_history_round_trip() {
        let base = std::env::var_os("DREAMLAB_TEST_PROFILE").map(PathBuf::from).unwrap_or_else(std::env::temp_dir);
        let dir = base.join(format!("DreamTime-{:016x}", getrandom::u64().unwrap()));
        let s = Snapshot {
            id: None,
            file: None,
            meta: Meta {
                source: "Private-source-name.pdf".into(),
                path: Some("Private-path-name".into()),
                when: 12345,
                nanos: 456,
                name: "Private-title".into(),
                pages: 1,
            },
            size: b"%PDF-1.7\nPrivate document contents\n%%EOF".len(),
            bytes: Some(Arc::new(b"%PDF-1.7\nPrivate document contents\n%%EOF".to_vec())),
        };
        let path = save_to(&s, &dir).unwrap();
        let mut data = fs::read(&path).unwrap();
        assert!(!data.windows(7).any(|s| s == b"Private"));
        let (loaded, skipped) = read_dir(&dir).unwrap();
        assert!(!skipped);
        assert_eq!(loaded.len(), 1);
        assert!(loaded[0].bytes.is_none());
        assert_eq!(loaded[0].read().unwrap(), s.read().unwrap());
        assert_eq!(loaded[0].meta.path, s.meta.path);
        assert_eq!(loaded[0].meta.name, s.meta.name);
        *data.last_mut().unwrap() ^= 1;
        fs::write(&path, &data).unwrap();
        assert!(loaded[0].read().is_err());
        data.truncate(12);
        fs::write(&path, data).unwrap();
        let (loaded, skipped) = read_dir(&dir).unwrap();
        assert!(loaded.is_empty() && skipped);
        fs::remove_file(path).unwrap();
        fs::remove_dir(dir).unwrap();
    }
}
