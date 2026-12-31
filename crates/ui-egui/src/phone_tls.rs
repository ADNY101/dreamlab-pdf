//! Short-lived server identity, scoped to the selected adapter and held in memory.
use dreamlab_pdf_engine::sign::{DigestAlg, Name, PrivateKey, Time, der};
use rustls::pki_types::{CertificateDer, PrivatePkcs8KeyDer};
use std::{
    net::{Ipv4Addr, TcpStream},
    sync::Arc,
};
pub(super) type Channel = rustls::StreamOwned<rustls::ServerConnection, TcpStream>;
pub(super) fn identity(ip: Ipv4Addr) -> Result<(Arc<rustls::ServerConfig>, CertificateDer<'static>), String> {
    let key = PrivateKey::generate_p256().map_err(|e| e.to_string())?;
    let alg = DigestAlg::Sha256;
    let sig_alg = key.signature_algorithm(alg);
    let name = Name::build("DreamCapture", "", "DreamLab PDF", "", "");
    let now = Time::from_unix(std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_err(|e| e.to_string())?.as_secs() as i64);
    let mut serial = [0u8; 16];
    getrandom::fill(&mut serial).map_err(|e| e.to_string())?;
    let ext = |o: &str, value: &[u8]| der::seq(&[&der::oid(o), &der::octets(value)]);
    let extensions = der::seq(&[
        &ext("2.5.29.19", &der::seq(&[])),
        &ext("2.5.29.15", &der::tlv(3, &[7, 0x80])),
        &ext("2.5.29.37", &der::seq(&[&der::oid("1.3.6.1.5.5.7.3.1")])),
        &ext("2.5.29.17", &der::seq(&[&der::tlv(0x87, &ip.octets())])),
    ]);
    let tbs = der::seq(&[
        &der::explicit(0, &der::int(2)),
        &der::uint(&serial),
        &sig_alg,
        &name.raw,
        &der::seq(&[&now.add_seconds(-300).encode(), &now.add_seconds(600).encode()]),
        &name.raw,
        &key.public_key().spki(),
        &der::explicit(3, &extensions),
    ]);
    let signature = key.sign(alg, &tbs).map_err(|e| e.to_string())?;
    let cert = CertificateDer::from(der::seq(&[&tbs, &sig_alg, &der::bit_string(&signature)]));
    let config = rustls::ServerConfig::builder_with_provider(Arc::new(rustls::crypto::ring::default_provider()))
        .with_protocol_versions(&[&rustls::version::TLS13])
        .map_err(|e| e.to_string())?
        .with_no_client_auth()
        .with_single_cert(vec![cert.clone()], PrivatePkcs8KeyDer::from(key.pkcs8().to_vec()).into())
        .map_err(|e| e.to_string())?;
    Ok((Arc::new(config), cert))
}
pub(super) fn fingerprint(cert: &[u8]) -> String {
    DigestAlg::Sha256.digest(&[cert]).iter().map(|b| format!("{b:02X}")).collect::<Vec<_>>().join(":")
}
