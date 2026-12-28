//! The kernel's Bluetooth management interface, `net/bluetooth/mgmt.h`.
use super::{AF_BLUETOOTH, Address, HCI, HciAddress, attach, keys::Key, socket};
use crate::{Result, bad, net::poll, number};
use std::{
    fs::File,
    io::{Read, Write},
    os::fd::AsRawFd,
    time::Duration,
};

const READ_INFO: u16 = 0x0004;
const SET_POWERED: u16 = 0x0005;
const SET_DISCOVERABLE: u16 = 0x0006;
const SET_CONNECTABLE: u16 = 0x0007;
const SET_BONDABLE: u16 = 0x0009;
const SET_PAIRING_WITH_NUMBERS: u16 = 0x000b;
const SET_LOW_ENERGY: u16 = 0x000d;
const SET_CLASS: u16 = 0x000e;
const SET_NAME: u16 = 0x000f;
const LOAD_KEYS: u16 = 0x0012;
const SET_IO_CAPABILITY: u16 = 0x0018;
const CONFIRM: u16 = 0x001c;
const REFUSE: u16 = 0x001d;
const SET_SECURE_CONNECTIONS: u16 = 0x002d;

const COMPLETE: u16 = 0x0001;
const STATUS: u16 = 0x0002;
const INDEX_REMOVED: u16 = 0x0005;
const NEW_KEY: u16 = 0x0009;
const CONFIRM_REQUEST: u16 = 0x000f;
const PAIRING_FAILED: u16 = 0x0011;

/// Long enough for a controller that loads firmware when powered up.
const ANSWER: Duration = Duration::from_secs(15);

#[derive(Debug, PartialEq, Eq)]
pub enum Event {
    NewKey(Key),
    /// Compare this number with the one on the phone. None if the phone
    /// cannot show any, which leaves the link open to impostors.
    Confirm(Address, Option<u32>),
    PairingFailed(Address),
    Removed,
}

/// A management socket for one controller. Every user opens its own, because
/// events go to all sockets and answers only to the asking one.
pub struct Mgmt {
    socket: File,
    index: u16,
}

impl Mgmt {
    pub fn open(index: u16) -> Result<Self> {
        let socket = socket(libc::SOCK_RAW, HCI)?;
        let (no_device, control_channel) = (0xffff, 3);
        let address = HciAddress {
            family: AF_BLUETOOTH,
            device: no_device,
            channel: control_channel,
        };
        attach(libc::bind, &socket, &address)?;
        Ok(Self { socket, index })
    }

    /// Reads one packet: its code and parameters, if for this controller.
    fn packet(&mut self, limit: Option<Duration>) -> Result<Option<(u16, Vec<u8>)>> {
        if !poll(self.socket.as_raw_fd(), libc::POLLIN, limit)? {
            return Ok(None);
        }
        let mut packet = vec![0; 2048];
        let n = self.socket.read(&mut packet)?;
        packet.truncate(n);
        let Some((&[c0, c1, i0, i1, _, _], data)) = packet.split_first_chunk() else {
            return Err(bad("short management packet"));
        };
        let own = u16::from_le_bytes([i0, i1]) == self.index;
        Ok(own.then(|| (u16::from_le_bytes([c0, c1]), data.to_vec())))
    }

    /// Sends any command and returns the parameters of its answer.
    pub fn command(&mut self, code: u16, data: &[u8]) -> Result<Vec<u8>> {
        let mut packet = Vec::with_capacity(6 + data.len());
        for part in [code, self.index, number::short(data.len())] {
            packet.extend_from_slice(&part.to_le_bytes());
        }
        packet.extend_from_slice(data);
        self.socket.write_all(&packet)?;
        let end = std::time::Instant::now() + ANSWER;
        loop {
            let left = end.saturating_duration_since(std::time::Instant::now());
            if left.is_zero() {
                return Err(bad(format!("no answer to Bluetooth command {code:#x}")));
            }
            let Some((event, answer)) = self.packet(Some(left))? else {
                continue;
            };
            if let (COMPLETE | STATUS, Some((&[c0, c1, status], rest))) =
                (event, answer.split_first_chunk())
                && u16::from_le_bytes([c0, c1]) == code
            {
                if status != 0 {
                    return Err(bad(format!(
                        "Bluetooth command {code:#x} failed with status {status:#x}"
                    )));
                }
                return Ok(rest.to_vec());
            }
        }
    }

    fn set(&mut self, code: u16, on: bool) -> Result<()> {
        self.command(code, &[on.into()]).map(drop)
    }

    /// Address of the controller. Fails while there is none.
    pub fn address(&mut self) -> Result<Address> {
        let info = self.command(READ_INFO, &[])?;
        let address = info.first_chunk().ok_or_else(|| bad("short answer"))?;
        Ok(Address(*address))
    }

    /// Prepares the controller: known phones may connect, nobody can pair.
    pub fn start(&mut self, name: &str, keys: &[Key]) -> Result<()> {
        // Some settings can only change while the radio is off.
        self.set(SET_POWERED, false)?;
        self.set(SET_PAIRING_WITH_NUMBERS, true)?;
        // Older controllers lack these two, which is no obstacle.
        let _ = self.set(SET_SECURE_CONNECTIONS, true);
        let _ = self.set(SET_LOW_ENERGY, false);
        let display_and_buttons = 1;
        self.command(SET_IO_CAPABILITY, &[display_and_buttons])?;
        // Major class audio and video, minor class car audio.
        self.command(SET_CLASS, &[4, 8 << 2])?;
        let mut names = [0; 260];
        let room = names.iter_mut().take(248);
        room.zip(name.bytes()).for_each(|(to, b)| *to = b);
        self.command(SET_NAME, &names)?;

        let mut list = vec![0]; // no debug keys
        list.extend_from_slice(&number::short(keys.len()).to_le_bytes());
        for key in keys {
            let classic = 0;
            list.extend_from_slice(&key.address.0);
            list.extend_from_slice(&[classic, key.kind]);
            list.extend_from_slice(&key.value);
            list.push(key.pin_length);
        }
        self.command(LOAD_KEYS, &list)?;
        self.set(SET_BONDABLE, false)?;
        self.set(SET_POWERED, true)?;
        self.set(SET_CONNECTABLE, true)
    }

    /// Makes the controller visible and open for pairing, or ends that.
    pub fn pairing(&mut self, on: bool) -> Result<()> {
        self.set(SET_BONDABLE, on)?;
        let seconds = if on { 180u16 } else { 0 };
        let [lo, hi] = seconds.to_le_bytes();
        self.command(SET_DISCOVERABLE, &[on.into(), lo, hi])
            .map(drop)
    }

    pub fn confirm(&mut self, address: Address, yes: bool) -> Result<()> {
        let [a, b, c, d, e, f] = address.0;
        let code = if yes { CONFIRM } else { REFUSE };
        self.command(code, &[a, b, c, d, e, f, 0]).map(drop)
    }

    pub fn event(&mut self) -> Result<Event> {
        loop {
            if let Some((code, data)) = self.packet(None)?
                && let Some(event) = parse(code, &data)
            {
                return Ok(event);
            }
        }
    }
}

fn parse(code: u16, data: &[u8]) -> Option<Event> {
    let address = |data: &[u8]| data.first_chunk().copied().map(Address);
    match code {
        INDEX_REMOVED => Some(Event::Removed),
        NEW_KEY => {
            // Without the hint the key ends with the connection.
            let (_, key) = data.split_first().filter(|(hint, _)| **hint != 0)?;
            // Address, address type, key type, key, PIN length.
            let (value, rest) = key.get(8..)?.split_first_chunk()?;
            Some(Event::NewKey(Key {
                address: address(key)?,
                kind: *key.get(7)?,
                pin_length: *rest.first()?,
                value: *value,
            }))
        }
        CONFIRM_REQUEST => {
            let number = u32::from_le_bytes(*data.get(8..)?.first_chunk()?);
            let comparable = *data.get(7)? == 0;
            Some(Event::Confirm(address(data)?, comparable.then_some(number)))
        }
        PAIRING_FAILED => Some(Event::PairingFailed(address(data)?)),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_events() {
        let phone = Address([1, 2, 3, 4, 5, 6]);
        let mut data = vec![1, 1, 2, 3, 4, 5, 6, 0, 5];
        data.extend([9; 16]);
        data.push(0);
        let Some(Event::NewKey(key)) = parse(NEW_KEY, &data) else {
            panic!("no key");
        };
        assert_eq!((key.address, key.kind, key.value), (phone, 5, [9; 16]));
        assert_eq!(parse(NEW_KEY, &data[..20]), None);
        data[0] = 0;
        assert_eq!(parse(NEW_KEY, &data), None, "temporary key");
        let request = [1, 2, 3, 4, 5, 6, 0, 0, 0x40, 0xe2, 1, 0];
        let expected = Event::Confirm(phone, Some(123_456));
        assert_eq!(parse(CONFIRM_REQUEST, &request), Some(expected));
        let mut request = request;
        request[7] = 1;
        assert_eq!(
            parse(CONFIRM_REQUEST, &request),
            Some(Event::Confirm(phone, None))
        );
        assert_eq!(parse(CONFIRM_REQUEST, &request[..9]), None);
    }
}
