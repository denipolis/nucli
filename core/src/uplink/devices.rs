use std::collections::BTreeMap;
use std::path::Path;

use serde::{Deserialize, Serialize};

use super::network::{self, Gossip, Met, Network, Role, Signer};
use super::roster::{Former, Roster};
use super::vault;
use super::wire::{self, Identity, Key};

const JOINING: u64 = 24 * 60 * 60;

fn now() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |time| time.as_secs())
}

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
    pub invited: Option<Role>,
    pub closed: bool,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub apart: bool,
}

impl Device {
    pub fn public(&self) -> Option<Key> {
        wire::decode_key(&self.key)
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
        let offers = !self.devices.is_empty();
        self.devices.retain(|device| known.iter().all(|known| known.key != device.key));
        (!offers || !self.devices.is_empty()).then_some(self)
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
    #[serde(skip_serializing_if = "Option::is_none")]
    left: Option<Gossip>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    former: Vec<Former>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    outs: Vec<String>,
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    met: Met,
    #[serde(skip_serializing_if = "Option::is_none")]
    joining: Option<String>,
}

pub fn load(path: &Path, os: &str) -> (Identity, Roster) {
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
                let recent = |key: &String| {
                    devices.iter().any(|device| device.key == *key && now().saturating_sub(device.paired) < JOINING)
                };
                let joining = stored.joining.filter(recent);
                let identity = Identity { secret, public };
                let signer = Signer::new(&identity);
                let network = stored.network.map(|network| Network::restore(network, &signer.key));
                let network = network.filter(|network| network.member(&signer.key).is_some());
                let left = stored.left.map(|left| Network::restore(left, &signer.key));
                let roster = Roster {
                    devices,
                    left: left.filter(|_| network.is_none()),
                    former: stored.former,
                    network,
                    open: stored.open,
                    lost: stored.lost,
                    outs: stored.outs,
                    met: stored.met,
                    joining,
                    ..Roster::new(signer, os)
                };
                if !stored.secret.is_empty() {
                    save(path, &identity, &roster);
                }
                return (identity, roster);
            }
            set_aside(path);
        }
        Err(error) if error.kind() != std::io::ErrorKind::NotFound => set_aside(path),
        Err(_) => {}
    }
    let identity = Identity::generate();
    let roster = Roster::new(Signer::new(&identity), os);
    save(path, &identity, &roster);
    (identity, roster)
}

fn set_aside(path: &Path) {
    let broken = path.with_extension("json.broken");
    eprintln!("uplink: {} is unreadable, moved to {}", path.display(), broken.display());
    let _ = std::fs::rename(path, broken);
}

pub fn save(path: &Path, identity: &Identity, roster: &Roster) {
    let secret = wire::encode_key(&identity.secret);
    let public = wire::encode_key(&identity.public);
    let file = DeviceFile {
        secret: if vault::store(&public, &secret) { String::new() } else { secret },
        public,
        devices: roster.devices.clone(),
        open: roster.open,
        lost: roster.lost.clone(),
        network: roster.network.as_ref().map(Network::gossip),
        left: roster.left.as_ref().map(Network::gossip),
        former: roster.former.clone(),
        outs: roster.outs.clone(),
        met: roster.met.clone(),
        joining: roster.joining.clone(),
    };
    if let Ok(json) = serde_json::to_string_pretty(&file)
        && let Err(error) = write_private(path, format!("{json}\n").as_bytes())
    {
        eprintln!("uplink: could not save {}: {error}", path.display());
    }
}

pub fn one_line(name: &str) -> String {
    let words: Vec<&str> = name.split(|letter: char| letter.is_whitespace() || letter.is_control()).collect();
    let line = words.into_iter().filter(|word| !word.is_empty()).collect::<Vec<_>>().join(" ");
    line.chars().take(64).collect()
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

    #[test]
    fn a_name_is_one_short_line() {
        assert_eq!(one_line(" Garden\r\n\tshed\u{2028}2 "), "Garden shed 2");
        assert_eq!(one_line(&"\u{e9}".repeat(90)).chars().count(), 64);
        assert_eq!(one_line("\n\0"), "");
    }

    #[test]
    fn keeps_the_identity_private_and_stable() {
        let folder = std::env::temp_dir().join(format!("nucli-uplink-{}", uuid::Uuid::new_v4()));
        let path = folder.join("uplink.json");
        let (identity, mut roster) = load(&path, "macos");
        assert!(roster.devices.is_empty() && roster.network.is_none() && !roster.open && roster.lost.is_none());
        let other = Identity::generate();
        let device = Device { key: wire::encode_key(&other.public), name: "laptop".into(), ..Default::default() };
        let network = Network::found(&roster.signer, "here", "macos");
        roster.devices = vec![device.clone()];
        roster.lost = Some(Lost { text: "studio left".into(), devices: vec![device.clone()] });
        (roster.network, roster.open, roster.outs) = (Some(network), true, vec!["id".into()]);
        save(&path, &identity, &roster);
        let (again, state) = load(&path, "macos");
        assert!(state.open && state.lost == roster.lost && state.outs == roster.outs && state.left.is_none());
        assert_eq!(state.network.unwrap().gossip(), roster.network.as_ref().unwrap().gossip());
        roster.former = vec![Former { device: device.clone(), told: String::new() }];
        roster.left = roster.network.take();
        roster.joining = Some(device.key.clone());
        save(&path, &identity, &roster);
        assert_eq!(load(&path, "macos").1.joining, None);
        roster.devices[0].paired = now();
        save(&path, &identity, &roster);
        let (_, state) = load(&path, "macos");
        assert!(state.network.is_none() && state.left.is_some() && state.former[0].device == device);
        assert_eq!(state.joining, roster.joining);
        assert_eq!(again.public, identity.public);
        assert_eq!(again.secret, identity.secret);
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
