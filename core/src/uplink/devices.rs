use std::collections::HashMap;
use std::path::Path;

use serde::{Deserialize, Serialize};

use super::network::{self, Gossip, Network};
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

#[derive(Clone, Serialize, Deserialize, Debug, PartialEq, Default)]
#[serde(default)]
pub struct Lost {
    pub text: String,
    pub devices: Vec<Device>,
}

impl Lost {
    pub fn after(before: Option<Lost>, text: String, devices: Vec<Device>) -> Lost {
        let before = before.and_then(|lost| lost.without(&devices)).map(|lost| lost.devices).unwrap_or_default();
        let devices = devices.into_iter().map(|device| Device { member: false, ..device });
        Lost { text, devices: before.into_iter().chain(devices).collect() }
    }

    pub fn computers(&self) -> impl Iterator<Item = (Key, &Device)> {
        let computers = self.devices.iter().filter(|device| !network::phone(&device.os));
        computers.filter_map(|device| Some((device.public()?, device)))
    }

    pub fn without(mut self, known: &[Device]) -> Option<Lost> {
        self.devices.retain(|device| known.iter().all(|known| known.key != device.key));
        (!self.devices.is_empty()).then_some(self)
    }
}

#[derive(Default)]
pub struct State {
    pub devices: Vec<Device>,
    pub network: Option<Network>,
    pub open: bool,
    pub lost: Option<Lost>,
}

#[derive(Clone, Copy, Default)]
pub struct Saved<'a> {
    pub devices: &'a [Device],
    pub network: Option<&'a Network>,
    pub open: bool,
    pub lost: Option<&'a Lost>,
}

impl State {
    fn saved(&self) -> Saved<'_> {
        Saved { devices: &self.devices, network: self.network.as_ref(), open: self.open, lost: self.lost.as_ref() }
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
    lost: Option<Lost>,
    #[serde(skip_serializing_if = "Option::is_none")]
    network: Option<Gossip>,
    signs: HashMap<String, String>,
}

pub fn load(path: &Path) -> (Identity, State) {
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
                    .map(|network| Network::restore(network, stored.signs))
                    .filter(|network| network.member(&wire::encode_key(&public)).is_some());
                let state = State { devices, network, open: stored.open, lost: stored.lost };
                if !stored.secret.is_empty() {
                    save(path, &identity, state.saved());
                }
                return (identity, state);
            }
            set_aside(path);
        }
        Err(error) if error.kind() != std::io::ErrorKind::NotFound => set_aside(path),
        Err(_) => {}
    }
    let identity = Identity::generate();
    save(path, &identity, Saved::default());
    (identity, State::default())
}

fn set_aside(path: &Path) {
    let broken = path.with_extension("json.broken");
    eprintln!("uplink: {} is unreadable, moved to {}", path.display(), broken.display());
    let _ = std::fs::rename(path, broken);
}

pub fn save(path: &Path, identity: &Identity, state: Saved) {
    let secret = wire::encode_key(&identity.secret);
    let public = wire::encode_key(&identity.public);
    let file = DeviceFile {
        secret: if vault::store(&public, &secret) { String::new() } else { secret },
        public,
        devices: state.devices.to_vec(),
        open: state.open,
        lost: state.lost.cloned(),
        network: state.network.map(Network::gossip),
        signs: state.network.map(|network| network.proven().clone()).unwrap_or_default(),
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
        let (identity, state) = load(&path);
        assert!(state.devices.is_empty() && state.network.is_none() && !state.open && state.lost.is_none());
        let network = Network::found(&Signer::new(&identity), "here", "macos");
        let other = Identity::generate();
        let device = Device { key: wire::encode_key(&other.public), name: "laptop".into(), ..Default::default() };
        let lost = Lost { text: "studio left".into(), devices: vec![device.clone()] };
        let devices = std::slice::from_ref(&device);
        save(&path, &identity, Saved { devices, network: Some(&network), open: true, lost: Some(&lost) });
        let (again, state) = load(&path);
        assert!(state.open && state.lost == Some(lost));
        assert_eq!(state.network.map(|kept| kept.gossip()), Some(network.gossip()));
        assert_eq!(again.public, identity.public);
        assert_eq!(again.secret, identity.secret);
        assert_eq!(state.devices, vec![device]);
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
