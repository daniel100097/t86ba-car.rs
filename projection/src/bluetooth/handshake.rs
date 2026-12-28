//! The exchange over RFCOMM that sends a phone to the Wi-Fi access point.
//!
//! The head unit announces where it listens, the phone asks for the network's
//! name and key, joins it and connects by TCP.
use crate::{
    Result, bad, number,
    wire::{Out, int},
};
use std::net::Ipv4Addr;

const START_REQUEST: u16 = 1;
const INFO_REQUEST: u16 = 2;
const INFO_RESPONSE: u16 = 3;
const CONNECTION_STATUS: u16 = 6;
const START_RESPONSE: u16 = 7;
const PING_REQUEST: u16 = 8;
const PING_RESPONSE: u16 = 9;

const NOT_YET_STARTED: i64 = -6;
const WPA2_PERSONAL: i64 = 8;
/// The access point exists for this purpose and may change its key.
const DYNAMIC: i64 = 1;
const MAX: usize = 1024;

#[derive(Clone)]
pub struct AccessPoint {
    pub ssid: String,
    pub key: String,
    pub bssid: String,
    pub address: Ipv4Addr,
    pub port: u16,
}

#[derive(Default)]
pub struct Handshake {
    received: Vec<u8>,
    /// Whether this phone was told to connect.
    started: bool,
}

/// What the phone reported.
#[derive(Debug, PartialEq, Eq)]
pub enum Progress {
    /// It is joining the network.
    Joining,
    Joined,
    /// With a status from the protocol, such as -3 for a wrong key.
    Failed(i64),
}

fn message(kind: u16, body: &Out) -> Vec<u8> {
    let size = number::short(body.0.len());
    [&size.to_be_bytes(), &kind.to_be_bytes(), &body.0[..]].concat()
}

impl Handshake {
    /// Asks the phone to connect. Call again for another session later.
    pub fn start(&mut self, point: &AccessPoint) -> Vec<u8> {
        self.started = true;
        let place = Out::new().bytes(1, point.address.to_string());
        message(START_REQUEST, &place.int(2, point.port.into()))
    }

    /// Takes received bytes and returns the answer. `point` is None while no
    /// receiver is waiting for the phone.
    pub fn receive(
        &mut self,
        data: &[u8],
        point: Option<&AccessPoint>,
        mut progress: impl FnMut(Progress),
    ) -> Result<Vec<u8>> {
        self.received.extend_from_slice(data);
        let mut out = Vec::new();
        while let Some((&[s0, s1, k0, k1], rest)) = self.received.split_first_chunk() {
            let size = usize::from(u16::from_be_bytes([s0, s1]));
            if size > MAX {
                return Err(bad("oversized Bluetooth message"));
            }
            let Some((body, rest)) = rest.split_at_checked(size) else {
                break;
            };
            let (body, rest) = (body.to_vec(), rest.to_vec());
            self.received = rest;
            match (u16::from_be_bytes([k0, k1]), point) {
                (START_REQUEST, Some(point)) => {
                    self.started = true;
                    let place = Out::new().bytes(1, point.address.to_string());
                    let place = place.int(2, point.port.into()).int(3, 0);
                    out.extend(message(START_RESPONSE, &place));
                }
                (START_REQUEST, None) => {
                    out.extend(message(START_RESPONSE, &Out::new().int(3, NOT_YET_STARTED)));
                }
                (INFO_REQUEST, Some(point)) if self.started => {
                    let info = Out::new()
                        .bytes(1, &point.ssid)
                        .bytes(2, &point.key)
                        .bytes(3, &point.bssid)
                        .int(4, WPA2_PERSONAL)
                        .int(5, DYNAMIC);
                    out.extend(message(INFO_RESPONSE, &info));
                }
                (PING_REQUEST, _) => {
                    let time = int(&body, 1)?.unwrap_or(0);
                    out.extend(message(PING_RESPONSE, &Out::new().int(1, time)));
                }
                (START_RESPONSE, _) => match int(&body, 3)?.unwrap_or(0) {
                    0 => progress(Progress::Joining),
                    status => progress(Progress::Failed(status)),
                },
                (CONNECTION_STATUS, _) => match int(&body, 1)?.unwrap_or(0) {
                    0 => progress(Progress::Joined),
                    status => progress(Progress::Failed(status)),
                },
                _ => {}
            }
        }
        if self.received.len() > MAX + 4 {
            return Err(bad("oversized Bluetooth message"));
        }
        Ok(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::wire::bytes;

    fn point() -> AccessPoint {
        AccessPoint {
            ssid: "car".into(),
            key: "correct horse".into(),
            bssid: "02:00:00:00:00:01".into(),
            address: [10, 0, 0, 1].into(),
            port: 5288,
        }
    }

    fn split(data: &[u8]) -> (u16, &[u8]) {
        assert_eq!(
            usize::from(data[0]) << 8 | usize::from(data[1]),
            data.len() - 4
        );
        (u16::from_be_bytes([data[2], data[3]]), &data[4..])
    }

    #[test]
    fn sends_a_phone_to_the_access_point() {
        let point = point();
        let mut h = Handshake::default();
        let mut progress = Vec::new();
        let mut receive = |h: &mut Handshake, data: &[u8], p: Option<&AccessPoint>| {
            h.receive(data, p, |p| progress.push(p)).unwrap()
        };
        // The key is only for phones that were asked to come.
        let request = [0, 0, 0, 2];
        assert_eq!(receive(&mut h, &request, Some(&point)), []);

        let start = h.start(&point);
        let (kind, body) = split(&start);
        assert_eq!((kind, int(body, 2).unwrap()), (1, Some(5288)));
        assert_eq!(bytes(body, 1).unwrap(), Some(&b"10.0.0.1"[..]));

        // Byte by byte, as a stream may deliver it.
        for byte in &request[..3] {
            assert_eq!(receive(&mut h, &[*byte], Some(&point)), []);
        }
        let info = receive(&mut h, &request[3..], Some(&point));
        let (kind, body) = split(&info);
        assert_eq!((kind, int(body, 4).unwrap()), (3, Some(8)));
        assert_eq!(bytes(body, 2).unwrap(), Some(&b"correct horse"[..]));

        // A ping together with both reports.
        let ping = message(8, &Out::new().int(1, 77));
        let joining = message(7, &Out::new().int(3, 0));
        let failed = message(6, &Out::new().int(1, -3));
        let answer = receive(&mut h, &[ping, joining, failed].concat(), None);
        assert_eq!(split(&answer), (9, &[8, 77][..]));
        assert_eq!(progress, [Progress::Joining, Progress::Failed(-3)]);
    }

    #[test]
    fn phones_may_ask_first() {
        let mut h = Handshake::default();
        let ask = message(1, &Out::new());
        let wait = h.receive(&ask, None, |_| {}).unwrap();
        assert_eq!(int(split(&wait).1, 3).unwrap(), Some(-6));
        let go = h.receive(&ask, Some(&point()), |_| {}).unwrap();
        assert_eq!(int(split(&go).1, 3).unwrap(), Some(0));
    }

    #[test]
    fn rejects_oversized_and_random_input() {
        assert!(
            Handshake::default()
                .receive(&[4, 1, 0, 1], None, |_| {})
                .is_err()
        );
        let mut random = crate::test::Random(11);
        for _ in 0..20_000 {
            let mut h = Handshake::default();
            for _ in 0..4 {
                let _ = h.receive(&random.bytes(40), Some(&point()), |_| {});
            }
            assert!(h.received.len() <= MAX + 4);
        }
    }
}
