//! The certificate for devices on the local network. The app makes it itself,
//! so browsers ask once per device whether to trust it.

use std::{
    fs,
    net::{IpAddr, UdpSocket},
    path::Path,
    time::Duration,
};

use base64::{Engine, engine::general_purpose::STANDARD};
use sha2::{Digest, Sha256};
use time::OffsetDateTime;

/// Apple devices refuse certificates that are valid for longer than 825 days.
const VALID_DAYS: i64 = 800;
const RENEW_AFTER: Duration = Duration::from_secs(700 * 24 * 60 * 60);

pub struct Identity {
    /// Certificate and private key, both in PEM form.
    pub pem: String,
    /// SHA-256 of the certificate, as browsers show it.
    pub fingerprint: String,
}

/// Load the certificate, or make one. It is kept, so devices ask only once.
pub fn identity(data: &Path) -> Result<Identity, String> {
    let path = data.join("https.pem");
    let old = fs::metadata(&path)
        .and_then(|m| m.modified())
        .is_ok_and(|at| at.elapsed().is_ok_and(|age| age > RENEW_AFTER));
    if !old
        && let Ok(pem) = fs::read_to_string(&path)
        && let Some(fingerprint) = fingerprint(&pem)
    {
        return Ok(Identity { pem, fingerprint });
    }
    let pem = create()?;
    fs::create_dir_all(data)
        .and_then(|()| fs::write(&path, &pem))
        .map_err(|e| format!("{}: {e}", path.display()))?;
    let fingerprint = fingerprint(&pem).ok_or("the new certificate is not readable")?;
    Ok(Identity { pem, fingerprint })
}

fn create() -> Result<String, String> {
    let mut names = vec!["localhost".to_string(), "127.0.0.1".into()];
    names.extend(lan_address().map(|ip| ip.to_string()));
    names.extend(std::env::var("COMPUTERNAME").ok().filter(|n| n.is_ascii()).map(|n| n.to_lowercase()));
    let make = || -> Result<String, rcgen::Error> {
        let mut params = rcgen::CertificateParams::new(names)?;
        params.distinguished_name = rcgen::DistinguishedName::new();
        params.distinguished_name.push(rcgen::DnType::CommonName, "Inkognize");
        params.extended_key_usages = vec![rcgen::ExtendedKeyUsagePurpose::ServerAuth];
        let now = OffsetDateTime::now_utc();
        // A phone's clock may be a little behind.
        params.not_before = now - time::Duration::days(1);
        params.not_after = now + time::Duration::days(VALID_DAYS);
        let key = rcgen::KeyPair::generate()?;
        Ok(params.self_signed(&key)?.pem() + &key.serialize_pem())
    };
    make().map_err(|e| format!("cannot make a certificate: {e}"))
}

fn fingerprint(pem: &str) -> Option<String> {
    let (_, rest) = pem.split_once("-----BEGIN CERTIFICATE-----")?;
    let (body, rest) = rest.split_once("-----END CERTIFICATE-----")?;
    if !rest.contains("PRIVATE KEY-----") {
        return None;
    }
    let der = STANDARD.decode(body.split_whitespace().collect::<String>()).ok()?;
    let bytes: Vec<String> = Sha256::digest(&der).iter().map(|b| format!("{b:02X}")).collect();
    Some(bytes.join(":"))
}

/// This computer's address on the local network. Connecting a UDP socket only
/// asks the system for a route; nothing is sent.
pub fn lan_address() -> Option<IpAddr> {
    let socket = UdpSocket::bind("0.0.0.0:0").ok()?;
    socket.connect("192.0.2.1:9").ok()?;
    let ip = socket.local_addr().ok()?.ip();
    (!ip.is_loopback() && !ip.is_unspecified()).then_some(ip)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn certificate_is_kept_and_a_broken_one_replaced() {
        let dir = std::env::temp_dir().join(format!("inkognize-tls-{}", std::process::id()));
        let first = identity(&dir).unwrap();
        assert_eq!(first.fingerprint.len(), 32 * 3 - 1);
        assert_eq!(identity(&dir).unwrap().fingerprint, first.fingerprint);
        fs::write(dir.join("https.pem"), "broken").unwrap();
        assert_ne!(identity(&dir).unwrap().fingerprint, first.fingerprint);
        fs::remove_dir_all(&dir).unwrap();
    }
}
