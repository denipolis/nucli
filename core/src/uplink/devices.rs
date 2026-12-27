use std::path::Path;

use serde::{Deserialize, Serialize};

use super::network::{Gossip, Network};
use super::vault;
use super::wire::{self, Identity, Key};

#[derive(Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Debug, Default)]
#[serde(rename_all = "lowercase")]
pub enum Access {
    #[default]
    Control,
    View,
    None,
}

#[derive(Clone, Serialize, Deserialize, Debug, PartialEq, Default)]
#[serde(default)]
pub struct Device {
    pub key: String,
    pub sign: String,
    pub name: String,
    pub os: String,
    pub access: Access,
    pub blocked: bool,
    pub addresses: Vec<String>,
    pub manual: Vec<String>,
    pub paired: u64,
    pub seen: u64,
    pub member: bool,
    pub invited: bool,
}

impl Device {
    pub fn public(&self) -> Option<Key> {
        wire::decode_key(&self.key)
    }

    pub fn meet(&mut self, sign: &str) {
        if self.sign.is_empty() {
            self.sign = sign.into();
        }
    }

    pub fn learn(&mut self, address: String) {
        self.addresses.retain(|known| *known != address);
        self.addresses.insert(0, address);
        self.addresses.truncate(4);
    }

    pub fn sees(&self) -> bool {
        !self.blocked && self.access != Access::None
    }

    pub fn controls(&self) -> bool {
        !self.blocked && self.access == Access::Control
    }
}

#[derive(Serialize, Deserialize, Default)]
#[serde(default)]
struct DeviceFile {
    secret: String,
    public: String,
    devices: Vec<Device>,
    open: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    network: Option<Gossip>,
}

pub fn load(path: &Path) -> (Identity, Vec<Device>, Option<Network>, bool) {
    match std::fs::read_to_string(path) {
        Ok(text) => {
            let stored: Option<DeviceFile> = serde_json::from_str(&text).ok();
            if let Some(stored) = stored
                && let Some(public) = wire::decode_key(&stored.public)
                && let Some(secret) = wire::decode_key(&stored.secret)
                    .or_else(|| vault::load(&stored.public).and_then(|text| wire::decode_key(&text)))
            {
                let mut devices = stored.devices;
                devices.retain(|device| device.public().is_some_and(|key| key != public));
                let identity = Identity { secret, public };
                let network = stored
                    .network
                    .map(Network::restore)
                    .filter(|network| network.member(&wire::encode_key(&public)).is_some());
                if !stored.secret.is_empty() {
                    save(path, &identity, &devices, network.as_ref(), stored.open);
                }
                return (identity, devices, network, stored.open);
            }
            set_aside(path);
        }
        Err(error) if error.kind() != std::io::ErrorKind::NotFound => set_aside(path),
        Err(_) => {}
    }
    let identity = Identity::generate();
    save(path, &identity, &[], None, false);
    (identity, Vec::new(), None, false)
}

fn set_aside(path: &Path) {
    let broken = path.with_extension("json.broken");
    eprintln!("uplink: {} is unreadable, moved to {}", path.display(), broken.display());
    let _ = std::fs::rename(path, broken);
}

pub fn save(path: &Path, identity: &Identity, devices: &[Device], network: Option<&Network>, open: bool) {
    let secret = wire::encode_key(&identity.secret);
    let public = wire::encode_key(&identity.public);
    let file = DeviceFile {
        secret: if vault::store(&public, &secret) { String::new() } else { secret },
        public,
        devices: devices.to_vec(),
        open,
        network: network.map(Network::gossip),
    };
    if let Ok(json) = serde_json::to_string_pretty(&file)
        && let Err(error) = write_private(path, format!("{json}\n").as_bytes())
    {
        eprintln!("uplink: could not save {}: {error}", path.display());
    }
}

pub fn slug(name: &str) -> String {
    name.to_lowercase()
        .split(|letter: char| letter.is_whitespace() || matches!(letter, '/' | ':'))
        .filter(|word| !word.is_empty())
        .collect::<Vec<_>>()
        .join("-")
}

pub fn write_private(path: &Path, contents: &[u8]) -> std::io::Result<()> {
    use std::io::Write;
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let temp = path.with_extension("tmp");
    let _ = std::fs::remove_file(&temp);
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    let mut file = options.open(&temp)?;
    file.write_all(contents)?;
    file.sync_all()?;
    drop(file);
    std::fs::rename(&temp, path)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::uplink::network::Signer;

    #[test]
    fn keeps_the_identity_private_and_stable() {
        let folder = std::env::temp_dir().join(format!("nucli-uplink-{}", uuid::Uuid::new_v4()));
        let path = folder.join("uplink.json");
        let (identity, devices, network, open) = load(&path);
        assert!(devices.is_empty() && network.is_none() && !open);
        let network = Network::found(&Signer::new(&identity), "here", "macos");
        let other = Identity::generate();
        let device = Device { key: wire::encode_key(&other.public), name: "laptop".into(), ..Default::default() };
        save(&path, &identity, std::slice::from_ref(&device), Some(&network), true);
        let (again, devices, kept, open) = load(&path);
        assert!(open);
        assert_eq!(kept.map(|kept| kept.gossip()), Some(network.gossip()));
        assert_eq!(again.public, identity.public);
        assert_eq!(again.secret, identity.secret);
        assert_eq!(devices, vec![device]);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(&path).unwrap().permissions().mode();
            assert_eq!(mode & 0o777, 0o600);
        }
        vault::forget(&wire::encode_key(&identity.public));
        let _ = std::fs::remove_dir_all(folder);
    }
}
