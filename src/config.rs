//! On-disk configuration, our own certificate and the list of trusted (paired) devices.
//!
//! Layout under `~/.config/cardconnect/`:
//!   config.toml, cert.pem, key.pem, trusted/<deviceId>.der, trusted/<deviceId>.toml

use anyhow::{Context, Result};
use rustls::pki_types::pem::PemObject;
use rustls::pki_types::{CertificateDer, PrivateKeyDer};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct Config {
    pub device_id: String,
    pub device_name: String,
    /// One of desktop, laptop, phone, tablet, tv.
    pub device_type: String,
    pub downloads_dir: String,
    pub framebuffer: String,
    /// Rotation of the UI on the framebuffer: 0, 90, 180 or 270.
    pub rotate: u32,
    /// evdev path of the keyboard; empty = auto-detect.
    pub keyboard: String,
    /// Key combo that opens the app, e.g. "ctrl+alt+k".
    pub hotkey: String,
    pub toast_seconds: u64,
    /// Show toasts on the framebuffer while the app is closed.
    pub overlay_toasts: bool,
    /// Optional shell command run when the phone asks us to ring.
    pub ring_command: String,
    /// How long "find my device" rings unless a key is pressed.
    pub ring_seconds: u64,
    /// Report our battery to paired devices.
    pub battery: bool,
    /// sysfs power_supply directory of the battery; empty = auto-detect.
    pub battery_path: String,
}

impl Default for Config {
    fn default() -> Self {
        Config {
            device_id: String::new(),
            device_name: "CardputerZero".into(),
            device_type: "laptop".into(),
            downloads_dir: "~/Downloads".into(),
            framebuffer: "/dev/fb0".into(),
            rotate: 0,
            keyboard: String::new(),
            hotkey: "ctrl+alt+k".into(),
            toast_seconds: 4,
            overlay_toasts: true,
            ring_command: String::new(),
            ring_seconds: 60,
            battery: true,
            battery_path: String::new(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct TrustedMeta {
    pub name: String,
    #[serde(rename = "type")]
    pub device_type: String,
}

pub struct Store {
    pub dir: PathBuf,
    pub config: Config,
    pub cert: CertificateDer<'static>,
    pub key: PrivateKeyDer<'static>,
}

pub fn expand_tilde(p: &str) -> PathBuf {
    match p.strip_prefix("~/") {
        Some(rest) => dirs::home_dir().unwrap_or_default().join(rest),
        None => PathBuf::from(p),
    }
}

/// Device ids must match `^[a-zA-Z0-9_]{32,38}$` (protocol v8).
pub fn valid_device_id(id: &str) -> bool {
    (32..=38).contains(&id.len()) && id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
}

impl Store {
    pub fn default_dir() -> PathBuf {
        if let Ok(d) = std::env::var("CARDCONNECT_DIR") {
            return PathBuf::from(d);
        }
        dirs::config_dir().unwrap_or_else(|| PathBuf::from(".")).join("cardconnect")
    }

    pub fn open(dir: &Path) -> Result<Store> {
        std::fs::create_dir_all(dir.join("trusted")).with_context(|| format!("creating {}", dir.display()))?;
        let cfg_path = dir.join("config.toml");
        let mut config: Config = match std::fs::read_to_string(&cfg_path) {
            Ok(s) => toml::from_str(&s).with_context(|| format!("parsing {}", cfg_path.display()))?,
            Err(_) => Config::default(),
        };
        let mut dirty = !cfg_path.exists();
        if !valid_device_id(&config.device_id) {
            config.device_id = uuid::Uuid::new_v4().simple().to_string();
            dirty = true;
        }
        if dirty {
            std::fs::write(&cfg_path, toml::to_string_pretty(&config)?)?;
        }

        let (cert_path, key_path) = (dir.join("cert.pem"), dir.join("key.pem"));
        if !cert_path.exists() || !key_path.exists() {
            let (cert_pem, key_pem) = generate_cert(&config.device_id)?;
            std::fs::write(&cert_path, cert_pem)?;
            write_private(&key_path, key_pem.as_bytes())?;
        }
        let cert = CertificateDer::from_pem_file(&cert_path).context("reading cert.pem")?;
        let key = PrivateKeyDer::from_pem_file(&key_path).context("reading key.pem")?;
        Ok(Store { dir: dir.to_path_buf(), config, cert, key })
    }

    pub fn downloads_dir(&self) -> PathBuf {
        expand_tilde(&self.config.downloads_dir)
    }

    fn trusted_path(&self, id: &str, ext: &str) -> Option<PathBuf> {
        valid_device_id(id).then(|| self.dir.join("trusted").join(format!("{id}.{ext}")))
    }

    pub fn trusted_cert(&self, id: &str) -> Option<Vec<u8>> {
        std::fs::read(self.trusted_path(id, "der")?).ok()
    }

    pub fn trusted_devices(&self) -> Vec<(String, TrustedMeta)> {
        let Ok(rd) = std::fs::read_dir(self.dir.join("trusted")) else { return vec![] };
        rd.flatten()
            .filter_map(|e| {
                let p = e.path();
                if p.extension()? != "der" {
                    return None;
                }
                let id = p.file_stem()?.to_str()?.to_string();
                let meta = self
                    .trusted_path(&id, "toml")
                    .and_then(|m| std::fs::read_to_string(m).ok())
                    .and_then(|s| toml::from_str(&s).ok())
                    .unwrap_or_default();
                Some((id, meta))
            })
            .collect()
    }

    pub fn trust(&self, id: &str, cert: &[u8], meta: &TrustedMeta) -> Result<()> {
        let der = self.trusted_path(id, "der").context("invalid device id")?;
        std::fs::write(der, cert)?;
        std::fs::write(self.trusted_path(id, "toml").unwrap(), toml::to_string(meta)?)?;
        Ok(())
    }

    pub fn update_meta(&self, id: &str, meta: &TrustedMeta) {
        if self.trusted_cert(id).is_some() {
            if let (Some(p), Ok(s)) = (self.trusted_path(id, "toml"), toml::to_string(meta)) {
                let _ = std::fs::write(p, s);
            }
        }
    }

    pub fn untrust(&self, id: &str) {
        for ext in ["der", "toml"] {
            if let Some(p) = self.trusted_path(id, ext) {
                let _ = std::fs::remove_file(p);
            }
        }
    }
}

fn write_private(path: &Path, data: &[u8]) -> Result<()> {
    use std::io::Write;
    use std::os::unix::fs::OpenOptionsExt;
    let mut f = std::fs::OpenOptions::new().write(true).create(true).truncate(true).mode(0o600).open(path)?;
    f.write_all(data)?;
    Ok(())
}

/// Self-signed certificate in the shape KDE Connect expects: CN = device id.
pub fn generate_cert(device_id: &str) -> Result<(String, String)> {
    use rcgen::{CertificateParams, DistinguishedName, DnType, KeyPair, SerialNumber};
    let key = KeyPair::generate()?;
    let mut params = CertificateParams::default();
    let mut dn = DistinguishedName::new();
    dn.push(DnType::CommonName, device_id);
    dn.push(DnType::OrganizationName, "KDE");
    dn.push(DnType::OrganizationalUnitName, "Kde connect");
    params.distinguished_name = dn;
    params.not_before = rcgen::date_time_ymd(2024, 1, 1);
    params.not_after = rcgen::date_time_ymd(2049, 12, 31);
    let serial: [u8; 8] = *uuid::Uuid::new_v4().as_bytes().first_chunk().unwrap();
    params.serial_number = Some(SerialNumber::from_slice(&serial[..]));
    let cert = params.self_signed(&key)?;
    Ok((cert.pem(), key.serialize_pem()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn device_id_rules() {
        assert!(valid_device_id(&uuid::Uuid::new_v4().simple().to_string()));
        assert!(!valid_device_id("short"));
        assert!(!valid_device_id("../../../../etc/passwd_aaaaaaaaaaaaaaaaaaaaaa"));
    }

    #[test]
    fn store_creates_identity_and_trusts() {
        let dir = std::env::temp_dir().join(format!("cc-test-{}", uuid::Uuid::new_v4().simple()));
        let s = Store::open(&dir).unwrap();
        assert!(valid_device_id(&s.config.device_id));
        let s2 = Store::open(&dir).unwrap();
        assert_eq!(s.config.device_id, s2.config.device_id);
        assert_eq!(s.cert, s2.cert);
        let peer = "b".repeat(32);
        s.trust(&peer, b"cert", &TrustedMeta { name: "Phone".into(), device_type: "phone".into() }).unwrap();
        assert_eq!(s.trusted_cert(&peer).unwrap(), b"cert");
        assert_eq!(s.trusted_devices()[0].1.name, "Phone");
        s.untrust(&peer);
        assert!(s.trusted_devices().is_empty());
        std::fs::remove_dir_all(dir).unwrap();
    }
}
