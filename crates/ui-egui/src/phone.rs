//! Opt-in local transfer. No document data is served by this endpoint.
#[path = "phone_page.rs"]
mod page;
#[path = "phone_qr.rs"]
mod qr;
#[path = "phone_tls.rs"]
mod tls;
use crate::DreamLabPdfApp;
use dreamlab_pdf_engine::SignatureImage;
use std::{
    io::{Read, Write},
    net::{Ipv4Addr, SocketAddr, TcpListener},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    time::{Duration, Instant},
};
const LIFE: Duration = Duration::from_secs(180);
const MAX: usize = 12 * 1024 * 1024;
#[cfg(test)]
mod tests {
    use super::*;
    use std::net::TcpStream;
    fn client(host: &str, cert: &rustls::pki_types::CertificateDer<'static>) -> rustls::StreamOwned<rustls::ClientConnection, TcpStream> {
        let tcp = TcpStream::connect(host).unwrap();
        tcp.set_read_timeout(Some(Duration::from_secs(4))).unwrap();
        let mut roots = rustls::RootCertStore::empty();
        roots.add(cert.clone()).unwrap();
        let config = rustls::ClientConfig::builder_with_provider(Arc::new(rustls::crypto::ring::default_provider()))
            .with_protocol_versions(&[&rustls::version::TLS13])
            .unwrap()
            .with_root_certificates(roots)
            .with_no_client_auth();
        let conn = rustls::ClientConnection::new(Arc::new(config), rustls::pki_types::ServerName::IpAddress(Ipv4Addr::LOCALHOST.into())).unwrap();
        rustls::StreamOwned::new(conn, tcp)
    }
    #[test]
    fn refuses_plaintext_and_untrusted_identity() {
        let link = Link::start(Ipv4Addr::LOCALHOST).unwrap();
        let host = link.url.strip_prefix("https://").unwrap().trim_end_matches('/');
        let mut raw = TcpStream::connect(host).unwrap();
        raw.set_read_timeout(Some(Duration::from_secs(4))).unwrap();
        raw.write_all(b"GET / HTTP/1.1\r\n\r\n").unwrap();
        let mut buf = [0; 1024];
        let n = raw.read(&mut buf).unwrap_or_default();
        assert!(!buf[..n].starts_with(b"HTTP"));
        let (_, other) = tls::identity(Ipv4Addr::LOCALHOST).unwrap();
        assert_ne!(tls::fingerprint(&other), tls::fingerprint(&link.cert));
        let mut wrong = client(host, &other);
        assert_eq!(wrong.conn.complete_io(&mut wrong.sock).unwrap_err().kind(), std::io::ErrorKind::InvalidData);
        assert!(post(&link, "pair", &link.pin, "text/plain", &[]).contains("200 OK"));
    }
    fn post(link: &Link, path: &str, pin: &str, mime: &str, data: &[u8]) -> String {
        let host = link.url.strip_prefix("https://").unwrap().trim_end_matches('/');
        let mut socket = client(host, &link.cert);

        write!(socket,"POST /{path} HTTP/1.1\r\nHost: {host}\r\nOrigin: https://{host}\r\nContent-Type: {mime}\r\nX-DreamLab: {pin}\r\nContent-Length: {}\r\n\r\n",data.len()).unwrap();
        socket.write_all(data).unwrap();
        let mut reply = String::new();
        socket.read_to_string(&mut reply).unwrap();
        assert_eq!(socket.conn.protocol_version(), Some(rustls::ProtocolVersion::TLSv1_3));
        reply
    }
    #[test]
    fn countdown_and_server_validation() {
        let link = Link::start(Ipv4Addr::LOCALHOST).unwrap();
        let response = post(&link, "pair", &link.pin, "text/plain", &[]);
        let millis = response.split_once("\r\n\r\n").unwrap().1.parse::<u64>().unwrap();
        assert!((1..=180_000).contains(&millis));
        assert!(matches!(link.rx.recv_timeout(Duration::from_secs(2)), Ok(Event::Paired)));
        let response = post(&link, "photo", &link.pin, "image/jpeg", b"\xff\xd8\xffbad");
        assert!(response.contains("422 Unprocessable Content"));
        assert!(matches!(link.rx.recv_timeout(Duration::from_secs(3)), Ok(Event::Finished(Err(_)))));
    }
    #[test]
    fn one_use_private_transfer() {
        for sign in [false, true] {
            let link = Link::start(Ipv4Addr::LOCALHOST).unwrap();
            assert!(post(&link, "pair", "invalid", "text/plain", &[]).contains("403 Forbidden"));
            assert!(post(&link, "pair", &link.pin, "text/plain", &[]).contains("200 OK"));
            assert!(matches!(link.rx.recv_timeout(Duration::from_secs(2)), Ok(Event::Paired)));
            let mut file = std::io::Cursor::new(Vec::new());
            let image =
                image::RgbImage::from_fn(320, 120, |x, y| if x % 100 == y { image::Rgb([10u8, 20, 30]) } else { image::Rgb([255, 255, 255]) });
            let (path, mime, format) =
                if sign { ("signature", "image/png", image::ImageFormat::Png) } else { ("photo", "image/jpeg", image::ImageFormat::Jpeg) };
            image.write_to(&mut file, format).unwrap();
            assert!(post(&link, path, &link.pin, mime, file.get_ref()).contains("200 OK"));
            let Event::Finished(out) = link.rx.recv_timeout(Duration::from_secs(7)).unwrap() else { panic!("missing transfer") };
            let incoming = out.unwrap();
            assert!(incoming.preview.size[0] > 0);
            assert_eq!(matches!(incoming.item, Item::Sign(_)), sign);
            assert!(TcpStream::connect_timeout(&link.url[8..link.url.len() - 1].parse().unwrap(), Duration::from_millis(100)).is_err());
        }
    }
}
enum Item {
    Photo(Arc<Vec<u8>>),
    Sign(SignatureImage),
}
struct Incoming {
    item: Item,
    preview: egui::ColorImage,
}
enum Event {
    Paired,
    Finished(Result<Incoming, String>),
}
struct Link {
    cert: rustls::pki_types::CertificateDer<'static>,
    url: String,
    pin: String,
    qr: qr::Grid,
    until: Instant,
    paired: bool,
    stop: Arc<AtomicBool>,
    rx: mpsc::Receiver<Event>,
}
impl Drop for Link {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
    }
}
#[derive(Default)]
pub(super) struct Phone {
    ips: Vec<Ipv4Addr>,
    ip: Option<Ipv4Addr>,
    link: Option<Link>,
    review: Option<(Item, egui::TextureHandle)>,
    note: String,
}
fn adapters() -> Vec<Ipv4Addr> {
    use windows::Networking::Connectivity::NetworkInformation;
    let mut found = vec![];
    // The preferred interface is only a hint. Wi-Fi hotspots remain available
    // even when Windows reports no Internet connection.
    let preferred =
        NetworkInformation::GetInternetConnectionProfile().ok().and_then(|p| p.NetworkAdapter().ok()).and_then(|a| a.NetworkAdapterId().ok());
    if let Ok(hosts) = NetworkInformation::GetHostNames() {
        for h in hosts {
            if let Ok(s) = h.CanonicalName()
                && let Ok(ip) = s.to_string_lossy().parse::<Ipv4Addr>()
                && ip.is_private()
                && !found.contains(&ip)
            {
                let adapter = h.IPInformation().ok().and_then(|v| v.NetworkAdapter().ok()).and_then(|a| a.NetworkAdapterId().ok());
                if preferred.is_some() && preferred == adapter {
                    found.insert(0, ip);
                } else {
                    found.push(ip);
                }
            }
        }
    }
    found
}
fn prepare(sign: bool, data: Vec<u8>) -> Result<Incoming, String> {
    if sign {
        let image = SignatureImage::from_bytes(&data).map_err(|e| e.to_string())?;
        let preview = egui::ColorImage::from_rgba_unmultiplied(image.size(), image.rgba());
        return Ok(Incoming { item: Item::Sign(image), preview });
    }
    let pdf = dreamlab_pdf_engine::Session::new()
        .create_from_images_with_resolution(&[("Phone.jpg".into(), data)], dreamlab_pdf_engine::ImageResolution::Dpi(250.0))
        .map_err(|e| e.to_string())?;
    let info = dreamlab_pdf_render::inspect(pdf.clone(), None).map_err(|e| e.to_string())?;
    let p = info.pages.first().ok_or("Missing photo")?;
    let scale = (520. / p.width.max(p.height)).min(2.);
    let shot = dreamlab_pdf_render::PageRenderer::new(pdf.clone(), Default::default()).render(dreamlab_pdf_render::RenderRequest {
        page: 0,
        scale,
        ..Default::default()
    });
    if shot.error.is_some() || shot.width == 0 || shot.height == 0 || shot.rgba.len() != shot.width as usize * shot.height as usize * 4 {
        return Err("Could not preview this photo.".into());
    }
    let preview = egui::ColorImage::from_rgba_unmultiplied([shot.width as usize, shot.height as usize], &shot.rgba);
    Ok(Incoming { item: Item::Photo(pdf), preview })
}
fn reply(s: &mut tls::Channel, status: &str, body: &str) {
    let _ = s.sock.set_write_timeout(Some(Duration::from_secs(2)));
    let _ = write!(
        s,
        "HTTP/1.1 {status}\r\nContent-Length: {}\r\nContent-Type: text/html; charset=utf-8\r\nConnection: close\r\nCache-Control: no-store\r\nReferrer-Policy: no-referrer\r\nX-Content-Type-Options: nosniff\r\nContent-Security-Policy: default-src 'none'; script-src 'unsafe-inline'; style-src 'unsafe-inline'; img-src blob:; connect-src 'self'; frame-ancestors 'none'; base-uri 'none'; form-action 'none'\r\n\r\n{body}",
        body.len()
    );
    s.conn.send_close_notify();
    let _ = s.flush();
}
enum Request {
    Page,
    Pair,
    Upload(bool, Vec<u8>),
}
struct Server {
    tls: Arc<rustls::ServerConfig>,
    host: String,
    secret: String,
    pin: String,
    until: Instant,
    stop: Arc<AtomicBool>,
    paired: Option<std::net::IpAddr>,
    bad: u8,
}
impl Server {
    fn live(&self) -> bool {
        !self.stop.load(Ordering::Acquire) && Instant::now() < self.until && self.bad < 5
    }
    fn request(&mut self, s: &mut tls::Channel, addr: SocketAddr) -> Option<Request> {
        s.sock.set_nonblocking(false).ok()?;
        s.sock.set_write_timeout(Some(Duration::from_secs(2))).ok()?;
        let peer = addr.ip();
        if !matches!(peer,std::net::IpAddr::V4(ip) if ip.is_private() || (cfg!(test) && ip.is_loopback())) {
            return None;
        }
        if self.paired.is_some_and(|ip| ip != peer) {
            return None;
        }
        s.sock.set_read_timeout(Some(Duration::from_secs(2))).ok()?;
        let mut buf = Vec::new();
        let mut chunk = [0u8; 8192];
        let start = Instant::now();
        let header = loop {
            if !self.live() || start.elapsed() > Duration::from_secs(5) {
                return None;
            }
            let n = s.read(&mut chunk).ok()?;
            if n == 0 {
                return None;
            }
            buf.extend_from_slice(&chunk[..n]);
            if let Some(i) = buf.windows(4).position(|b| b == b"\r\n\r\n") {
                break i + 4;
            }
            if buf.len() >= 8192 {
                return None;
            }
        };
        if header > 8192 {
            return None;
        }
        let mut lines = std::str::from_utf8(&buf[..header]).ok()?.split("\r\n");
        let route = lines.next()?;
        let mut fields = std::collections::HashMap::new();
        for line in lines.take_while(|l| !l.is_empty()) {
            let (k, v) = line.split_once(':')?;
            if fields.insert(k.trim().to_ascii_lowercase(), v.trim()).is_some() {
                return None;
            }
        }
        let value = |key: &str| fields.get(key).copied().unwrap_or("");
        if value("host") != self.host || fields.contains_key("transfer-encoding") {
            return None;
        }
        if route == "GET / HTTP/1.1" {
            return Some(Request::Page);
        }
        if value("origin") != format!("https://{}", self.host) {
            return None;
        }
        let token = value("x-dreamlab");
        if token != self.secret && token != self.pin {
            self.bad += 1;
            return None;
        }
        let len = value("content-length").parse::<usize>().ok()?;
        if route == "POST /pair HTTP/1.1" && len == 0 {
            self.paired = Some(peer);
            return Some(Request::Pair);
        }
        if self.paired != Some(peer) {
            return None;
        }
        let sign = match route {
            "POST /signature HTTP/1.1" if value("content-type") == "image/png" && len <= 4 << 20 => true,
            "POST /photo HTTP/1.1" if value("content-type") == "image/jpeg" && len <= MAX => false,
            _ => return None,
        };
        if len == 0 {
            return None;
        }
        let mut data = buf.split_off(header);
        if data.len() > len {
            return None;
        }
        data.try_reserve_exact(len - data.len()).ok()?;
        while data.len() < len {
            if !self.live() || start.elapsed() > Duration::from_secs(30) {
                return None;
            }
            let n = s.read(&mut chunk).ok()?;
            if n == 0 {
                return None;
            }
            data.extend_from_slice(&chunk[..n]);
        }
        if data.len() != len || !self.live() {
            return None;
        }
        let magic: &[u8] = if sign { b"\x89PNG\r\n\x1a\n" } else { b"\xff\xd8\xff" };
        data.starts_with(magic).then_some(Request::Upload(sign, data))
    }
    fn serve(mut self, listener: TcpListener, tx: mpsc::Sender<Event>) {
        while self.live() {
            let (socket, peer) = match listener.accept() {
                Ok(v) => v,
                Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                    std::thread::sleep(Duration::from_millis(45));
                    continue;
                }
                Err(_) => break,
            };
            let Ok(connection) = rustls::ServerConnection::new(self.tls.clone()) else { break };
            let mut socket = rustls::StreamOwned::new(connection, socket);
            match self.request(&mut socket, peer) {
                Some(Request::Page) => reply(&mut socket, "200 OK", page::HTML),
                Some(Request::Pair) => {
                    let left = self.until.saturating_duration_since(Instant::now()).as_millis();
                    reply(&mut socket, "200 OK", &left.to_string());
                    let _ = tx.send(Event::Paired);
                }
                Some(Request::Upload(sign, bytes)) => {
                    drop(listener);
                    let ready = dreamlab_pdf_engine::guard(|| prepare(sign, bytes)).map_err(|e| e.to_string()).and_then(|v| v);
                    if self.stop.load(Ordering::Acquire) {
                        reply(&mut socket, "410 Gone", "Pairing cancelled.");
                        return;
                    }
                    if ready.is_ok() {
                        reply(&mut socket, "200 OK", "Received");
                    } else {
                        reply(&mut socket, "422 Unprocessable Content", "Cannot read the image.");
                    }
                    drop(socket);
                    let _ = tx.send(Event::Finished(ready));
                    return;
                }
                None if socket.conn.is_handshaking() => {}
                None => reply(&mut socket, "403 Forbidden", "Pair again in DreamCapture."),
            }
        }
        let reason = if self.bad >= 5 {
            "Five incorrect codes. Start a new pairing session."
        } else if Instant::now() >= self.until {
            "Pairing expired. Pair again for a fresh QR code."
        } else {
            "Pairing ended. Start a new session to retry."
        };
        let _ = tx.send(Event::Finished(Err(reason.into())));
    }
}
impl Link {
    fn start(ip: Ipv4Addr) -> Result<Self, String> {
        use base64::Engine;
        if !ip.is_private() && !(cfg!(test) && ip.is_loopback()) {
            return Err("Choose a private network.".into());
        }
        let mut bytes = [0; 20];
        getrandom::fill(&mut bytes).map_err(|e| e.to_string())?;
        let secret = base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(&bytes[..16]);
        let pin = format!("{:08}", u32::from_le_bytes([bytes[16], bytes[17], bytes[18], bytes[19]]) % 100_000_000);
        let listener = TcpListener::bind((ip, 0)).map_err(|e| e.to_string())?;
        listener.set_nonblocking(true).map_err(|e| e.to_string())?;
        let host = listener.local_addr().map_err(|e| e.to_string())?.to_string();
        let url = format!("https://{host}/");
        let qr = qr::code(&format!("{url}#{secret}")).ok_or("Could not create the QR code.")?;
        let (tx, rx) = mpsc::channel();
        let stop = Arc::new(AtomicBool::new(false));
        let until = Instant::now() + LIFE;
        let (tls, cert) = tls::identity(ip)?;
        let server = Server { tls, host, secret, pin: pin.clone(), until, stop: stop.clone(), paired: None, bad: 0 };
        std::thread::Builder::new().name("dreamcapture-local".into()).spawn(move || server.serve(listener, tx)).map_err(|e| e.to_string())?;
        Ok(Self { cert, url, qr, pin, until, stop, rx, paired: false })
    }
}
impl Phone {
    pub(super) fn cancel(&mut self) {
        self.link = None;
        self.review = None;
        self.note.clear();
    }
    fn refresh(&mut self) {
        self.ips = adapters();
        self.ip = self.ip.filter(|v| self.ips.contains(v)).or_else(|| self.ips.first().copied());
    }
    pub(super) fn show(&mut self, app: &mut DreamLabPdfApp, ui: &mut egui::Ui) {
        use egui::{Color32, vec2};
        ui.strong(tl!("Send from phone"));
        if let Some(link) = &mut self.link {
            ui.ctx().request_repaint_after(Duration::from_millis(180));
            let mut finished = None;
            match link.rx.try_recv() {
                Ok(Event::Paired) => link.paired = true,
                Ok(Event::Finished(result)) => finished = Some(result),
                Err(mpsc::TryRecvError::Disconnected) => finished = Some(Err("Transfer ended. Please pair again.".into())),
                Err(mpsc::TryRecvError::Empty) => (),
            }
            if let Some(result) = finished {
                self.link = None;
                match result {
                    Ok(v) => self.review = Some((v.item, ui.ctx().load_texture("Phone preview", v.preview, egui::TextureOptions::LINEAR))),
                    Err(e) => self.note = e,
                }
            }
        }
        if let Some(link) = &self.link {
            let time = link.until.saturating_duration_since(Instant::now()).as_secs_f32().ceil() as u64;
            ui.horizontal_wrapped(|ui| {
                ui.strong(if link.paired { "2 of 2 · Send" } else { "1 of 2 · Pair" });
                ui.label(format!("{} {}:{:02}", tl!("Expires in"), time / 60, time % 60));
            });
            ui.add(egui::ProgressBar::new(time as f32 / LIFE.as_secs_f32()).desired_height(4.));
            if link.paired {
                ui.label(tl!("Phone paired. Choose one photo or draw a signature on your phone."));
            } else {
                ui.label(tl!("Scan with your phone camera on the same private Wi-Fi or hotspot."));
                let scale = ui.ctx().pixels_per_point();
                let step = (ui.available_width().min(230.) * scale / 41.).floor().max(2.) / scale;
                let (rect, _) = ui.allocate_exact_size(vec2(41. * step, 41. * step), egui::Sense::hover());
                let p = ui.painter();
                p.rect_filled(rect, 0, Color32::WHITE);
                for (y, row) in link.qr.iter().enumerate() {
                    for (x, &dark) in row.iter().enumerate() {
                        if dark {
                            let pos = rect.min + vec2((x + 4) as f32, (y + 4) as f32) * step;
                            p.rect_filled(egui::Rect::from_min_size(pos, vec2(step, step)), 0, Color32::BLACK);
                        }
                    }
                }
                ui.small(tl!("Or type the address in your phone browser and enter the code."));
                ui.monospace(&link.url);
                ui.monospace(&link.pin);
            }
            ui.small(
                "Compare the SHA-256 certificate fingerprint on your phone before opening the page. If unavailable or different, stop and use USB.",
            );
            for row in tls::fingerprint(&link.cert).as_bytes().chunks(24) {
                ui.monospace(String::from_utf8_lossy(row).trim_end_matches(':'));
            }
            ui.horizontal_wrapped(|ui| {
                if ui.button(tl!("Stop pairing")).clicked() {
                    self.cancel();
                }
                if self.link.is_some() && ui.button("New code").on_hover_text("Close the previous session and make a new code.").clicked() {
                    self.cancel();
                    if let Some(ip) = self.ip {
                        match Link::start(ip) {
                            Ok(link) => self.link = Some(link),
                            Err(e) => self.note = e,
                        }
                    }
                }
            });
            return;
        }
        if let Some((item, preview)) = &self.review {
            let size = preview.size_vec2();
            let sign = matches!(item, Item::Sign(_));
            ui.small(tl!("Transfer closed. Review before importing."));
            ui.add(egui::Image::new((preview.id(), size * (ui.available_width() / size.x).min(210. / size.y))).bg_fill(Color32::WHITE));
            if sign {
                ui.small(tl!("Apply in the signature dialog to save this signature for reuse."));
            }
            let button = if sign { tl!("Review signature") } else { tl!("Open photo as PDF") };
            if ui.add_enabled(!sign || app.active.is_some(), egui::Button::new(button)).clicked() {
                if let Some((item, _)) = self.review.take() {
                    match item {
                        Item::Photo(pdf) => app.open_created("DreamCapture.pdf", pdf, "Opened photo in a new tab."),
                        Item::Sign(image) => {
                            app.signature_draft =
                                crate::fill_sign::SigDraft { image_mode: true, image: Some(image), editing: true, ..Default::default() };
                            app.dialog = Some(crate::Dialog::Signature);
                        }
                    }
                }
            } else if ui.button(tl!("Discard transfer")).clicked() {
                self.cancel();
            } else if sign && app.active.is_none() {
                ui.label(tl!("Open the document to sign first."));
            }
            return;
        }
        ui.small(tl!("Private Wi-Fi or hotspot only. Encrypted with TLS 1.3. One photo or signature per connection. No PDF leaves this computer."));
        if self.ip.is_none() && self.ips.is_empty() && self.note.is_empty() {
            self.refresh();
            if self.ips.is_empty() {
                self.note = "Connect to private Wi-Fi or a personal hotspot and refresh networks.".into();
            }
        }
        if self.ips.len() > 1 {
            ui.small("Choose the PC address on the same network as your phone.");
            egui::ComboBox::from_id_salt("capture-ip").selected_text(self.ip.map(|ip| ip.to_string()).unwrap_or_default()).show_ui(ui, |ui| {
                for &ip in &self.ips {
                    ui.selectable_value(&mut self.ip, Some(ip), ip.to_string());
                }
            });
        }
        ui.horizontal_wrapped(|ui| {
            if crate::widgets::pill_button(ui, tl!("Pair phone"), true).clicked() {
                if self.ip.is_none() {
                    self.refresh();
                }
                self.note.clear();
                match self.ip.map(Link::start) {
                    Some(Ok(link)) => {
                        self.link = Some(link);
                        ui.ctx().request_repaint();
                    }
                    Some(Err(e)) => self.note = e,
                    None => self.note = tl!("No private IPv4 adapter found. Connect to a private Wi-Fi network and refresh.").into(),
                }
            }
            if ui.button(tl!("Refresh networks")).clicked() {
                self.note.clear();
                self.refresh();
            }
        });
        ui.collapsing("Connection help",|ui|{
            ui.label("Both devices need the same private network. Guest networks may block connections. Try a personal hotspot or select the matching PC address.");
            ui.label("The certificate changes with every pairing. If the browser blocks it or you cannot check its fingerprint, import over USB.");
        });
        if !self.note.is_empty() {
            ui.label(&self.note);
        }
    }
}
