//! Link keys of paired phones, one `address type pin-length key` per line.
use super::Address;
use crate::{Result, bad, config::private_file};
use std::{
    fs::{self, OpenOptions},
    io::{ErrorKind, Write},
    os::unix::fs::OpenOptionsExt,
    path::Path,
};

pub const PATH: &str = "/etc/car-bluetooth";
/// Oldest pairings are forgotten beyond this number.
const MAX: usize = 8;

#[derive(Clone, PartialEq, Eq)]
pub struct Key {
    pub address: Address,
    pub kind: u8,
    pub pin_length: u8,
    pub value: [u8; 16],
}

pub fn load(path: &Path) -> Result<Vec<Key>> {
    let text = match private_file(path) {
        Err(e) if e.kind() == ErrorKind::NotFound => return Ok(Vec::new()),
        text => text?,
    };
    text.lines()
        .map(|line| parse(line).ok_or_else(|| bad("invalid line in the key file")))
        .collect()
}

fn parse(line: &str) -> Option<Key> {
    let mut fields = line.split(' ');
    let mut key = Key {
        address: fields.next()?.parse().ok()?,
        kind: fields.next()?.parse().ok()?,
        pin_length: fields.next()?.parse().ok()?,
        value: [0; 16],
    };
    let hex = fields.next().filter(|h| h.len() == 32 && h.is_ascii())?;
    for (i, byte) in key.value.iter_mut().enumerate() {
        *byte = u8::from_str_radix(hex.get(i * 2..i * 2 + 2)?, 16).ok()?;
    }
    Some(key)
}

impl std::fmt::Debug for Key {
    /// Leaves out the secret.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Key({}, type {})", self.address, self.kind)
    }
}

/// Adds or replaces a phone's key and saves all, safe against power loss.
pub fn store(path: &Path, keys: &mut Vec<Key>, new: Key) -> Result<()> {
    keys.retain(|k| k.address != new.address);
    keys.push(new);
    if keys.len() > MAX {
        keys.remove(0);
    }
    let mut lines = Vec::new();
    for key in keys.iter() {
        let hex = u128::from_be_bytes(key.value);
        let (address, kind, length) = (key.address, key.kind, key.pin_length);
        lines.push(format!("{address} {kind} {length} {hex:032x}\n"));
    }
    let next = path.with_extension("next");
    let _ = fs::remove_file(&next);
    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(&next)?;
    file.write_all(lines.concat().as_bytes())?;
    file.sync_all()?;
    fs::rename(&next, path)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stores_and_replaces_keys() {
        let path = std::env::temp_dir().join(format!("car-keys-{}", std::process::id()));
        let mut keys = load(&path).unwrap();
        assert_eq!(keys, []);
        let key = |n: u8| Key {
            address: Address([n, 2, 3, 4, 5, 6]),
            kind: 5,
            pin_length: 0,
            value: [n; 16],
        };
        for n in 0..10 {
            store(&path, &mut keys, key(n)).unwrap();
        }
        let mut changed = key(5);
        changed.value = [0xab; 16];
        store(&path, &mut keys, changed.clone()).unwrap();
        assert_eq!(load(&path).unwrap(), keys);
        assert_eq!(keys.len(), MAX);
        assert_eq!(keys.last(), Some(&changed));
        assert_eq!(
            keys.iter().filter(|k| k.address == changed.address).count(),
            1
        );
        fs::write(&path, "00:11:22:33:44:55 5 0 xx\n").unwrap();
        assert!(load(&path).is_err());
        fs::remove_file(&path).unwrap();
    }
}
