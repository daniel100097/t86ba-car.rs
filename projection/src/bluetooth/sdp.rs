//! Service discovery: tells phones about Android Auto, and finds the headset
//! service of a phone.
use crate::{Result, bad, number};

pub const PSM: u16 = 1;

const UINT: u8 = 1;
const UUID: u8 = 3;
const TEXT: u8 = 4;
const SEQUENCE: u8 = 6;

/// The service that Android Auto looks for on wireless head units.
pub const ANDROID_AUTO: u128 = 0x4de17a00_52cb_11e6_bdf4_0800200c9a66;
pub const HEADSET: u128 = long(0x1108);
pub const HEADSET_GATEWAY: u128 = long(0x1112);
pub const HANDS_FREE_GATEWAY: u128 = long(0x111f);
const L2CAP: u128 = long(0x0100);
const RFCOMM: u128 = long(0x0003);
const PUBLIC_BROWSE: u128 = long(0x1002);
const GENERIC_AUDIO: u128 = long(0x1203);

/// Most services have 16 bit numbers that stand for part of a UUID.
const fn long(short: u16) -> u128 {
    let [a, b] = short.to_be_bytes();
    let base = 0x1000_8000_0080_5f9b_34fb;
    u128::from_be_bytes([0, 0, a, b, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0]) | base
}

fn element(kind: u8, data: &[u8]) -> Vec<u8> {
    let size = number::short(data.len()).to_be_bytes();
    let (index, size) = match (kind, &size) {
        (SEQUENCE | TEXT, [0, size]) => (5, std::slice::from_ref(size)),
        (SEQUENCE | TEXT, size) => (6, &size[..]),
        // Numbers have 1, 2, 4, 8 or 16 bytes.
        (_, [_, size]) => (number::low(size.trailing_zeros().into()), &[][..]),
    };
    [&[kind << 3 | index], size, data].concat()
}

fn uuid(value: u128) -> Vec<u8> {
    let [_, _, a, b, ..] = value.to_be_bytes();
    let short = u16::from_be_bytes([a, b]);
    if value == long(short) {
        element(UUID, &short.to_be_bytes())
    } else {
        element(UUID, &value.to_be_bytes())
    }
}

fn sequence(parts: &[Vec<u8>]) -> Vec<u8> {
    element(SEQUENCE, &parts.concat())
}

/// Reads one element: kind, content and what follows.
fn next(data: &[u8]) -> Result<(u8, &[u8], &[u8])> {
    let short = || bad("truncated service data");
    let (&head, rest) = data.split_first().ok_or_else(short)?;
    let digits = match head & 7 {
        5 => 1,
        6 => 2,
        7 => 4,
        _ => 0,
    };
    let (size, rest) = rest.split_at_checked(digits).ok_or_else(short)?;
    let size = match head & 7 {
        0 if head == 0 => 0,
        n @ 0..=4 => 1 << n,
        _ => size.iter().fold(0usize, |n, &b| n << 8 | usize::from(b)),
    };
    let (content, rest) = rest.split_at_checked(size).ok_or_else(short)?;
    Ok((head >> 3, content, rest))
}

/// Calls `found` for every UUID, including those in nested sequences.
fn uuids(mut data: &[u8], depth: u8, found: &mut impl FnMut(u128, &[u8])) -> Result<()> {
    while !data.is_empty() {
        let (kind, content, rest) = next(data)?;
        if kind == UUID {
            let value = match *content {
                [a, b] | [0, 0, a, b] => long(u16::from_be_bytes([a, b])),
                _ => content.try_into().map_or(0, u128::from_be_bytes),
            };
            found(value, rest);
        } else if kind == SEQUENCE && depth > 0 {
            uuids(content, depth - 1, found)?;
        }
        data = rest;
    }
    Ok(())
}

pub struct Record {
    handle: u32,
    /// Attribute numbers in ascending order with encoded values.
    attributes: Vec<(u16, Vec<u8>)>,
}

impl Record {
    pub fn new(handle: u32, classes: &[u128], channel: u8, name: &str) -> Self {
        let classes: Vec<_> = classes.iter().map(|&c| uuid(c)).collect();
        let number = |n: u16| element(UINT, &n.to_be_bytes());
        let rfcomm = sequence(&[uuid(RFCOMM), element(UINT, &[channel])]);
        Self {
            handle,
            attributes: vec![
                (0, element(UINT, &handle.to_be_bytes())),
                (1, sequence(&classes)),
                (4, sequence(&[sequence(&[uuid(L2CAP)]), rfcomm])),
                (5, sequence(&[uuid(PUBLIC_BROWSE)])),
                // English, UTF-8, names from attribute 0x100 on.
                (6, sequence(&[number(0x656e), number(106), number(0x100)])),
                (0x100, element(TEXT, name.as_bytes())),
            ],
        }
    }

    pub fn android_auto(channel: u8) -> Self {
        Self::new(0x10001, &[ANDROID_AUTO], channel, "Android Auto Wireless")
    }

    /// Makes phones treat the head unit as an audio device worth keeping.
    pub fn headset(channel: u8) -> Self {
        let classes = [HEADSET, GENERIC_AUDIO];
        let mut record = Self::new(0x10002, &classes, channel, "Headset");
        let version = element(UINT, &0x0102u16.to_be_bytes());
        let profile = sequence(&[sequence(&[uuid(HEADSET), version])]);
        record.attributes.insert(5, (9, profile));
        record
    }

    fn has(&self, wanted: u128) -> bool {
        let mut found = false;
        for (_, value) in &self.attributes {
            let _ = uuids(value, 3, &mut |uuid, _| found |= uuid == wanted);
        }
        found
    }

    /// The attributes that a request's list of numbers and ranges selects.
    fn select(&self, mut wanted: &[u8]) -> Result<Vec<u8>> {
        let mut ranges = Vec::new();
        while !wanted.is_empty() {
            let (_, content, rest) = next(wanted)?;
            ranges.push(match *content {
                [a, b] => (u16::from_be_bytes([a, b]), u16::from_be_bytes([a, b])),
                [a, b, c, d] => (u16::from_be_bytes([a, b]), u16::from_be_bytes([c, d])),
                _ => return Err(bad("invalid attribute list")),
            });
            wanted = rest;
        }
        let mut parts = Vec::new();
        for (number, value) in &self.attributes {
            if ranges
                .iter()
                .any(|(from, to)| (from..=to).contains(&number))
            {
                parts.push(element(UINT, &number.to_be_bytes()));
                parts.push(value.clone());
            }
        }
        Ok(sequence(&parts))
    }
}

/// Answers one request packet.
pub fn answer(request: &[u8], records: &[Record]) -> Vec<u8> {
    let Some((&[kind, t0, t1, _, _], body)) = request.split_first_chunk() else {
        return Vec::new();
    };
    let (kind, body) = match kind {
        2 => (3, search(body, records)),
        4 | 6 => (kind + 1, attributes(body, records, kind == 6)),
        _ => (1, Err(bad("unknown request"))),
    };
    // Code 3 is invalid syntax.
    let (kind, body) = body.map_or_else(|_| (1, vec![0, 3]), |body| (kind, body));
    let size = number::short(body.len()).to_be_bytes();
    [&[kind, t0, t1], &size[..], &body].concat()
}

fn matching<'a>(
    records: &'a [Record],
    pattern: &[u8],
) -> Result<impl Iterator<Item = &'a Record> + use<'a>> {
    let mut wanted = Vec::new();
    uuids(pattern, 0, &mut |uuid, _| wanted.push(uuid))?;
    let matches = move |r: &&Record| !wanted.is_empty() && wanted.iter().all(|&u| r.has(u));
    Ok(records.iter().filter(matches))
}

fn search(body: &[u8], records: &[Record]) -> Result<Vec<u8>> {
    let (_, pattern, _) = next(body)?;
    let handles: Vec<_> = matching(records, pattern)?
        .map(|r| r.handle.to_be_bytes())
        .collect();
    let count = number::short(handles.len()).to_be_bytes();
    let handles = handles.concat();
    Ok([&count, &count, &handles[..], &[0]].concat())
}

fn attributes(body: &[u8], records: &[Record], search: bool) -> Result<Vec<u8>> {
    let short = || bad("truncated request");
    let (data, rest) = if search {
        let (_, pattern, rest) = next(body)?;
        let (_, wanted, _) = next(rest.get(2..).ok_or_else(short)?)?;
        let lists = matching(records, pattern)?.map(|r| r.select(wanted));
        (sequence(&lists.collect::<Result<Vec<_>>>()?), rest)
    } else {
        let (handle, rest) = body.split_first_chunk().ok_or_else(short)?;
        let handle = u32::from_be_bytes(*handle);
        let record = records.iter().find(|r| r.handle == handle);
        let (_, wanted, _) = next(rest.get(2..).ok_or_else(short)?)?;
        let record = record.ok_or_else(|| bad("no such record"))?;
        (record.select(wanted)?, rest)
    };
    let (&limit, rest) = rest.split_first_chunk().ok_or_else(short)?;
    // Stay below the smallest packet size that every device must accept.
    let limit = usize::from(u16::from_be_bytes(limit)).clamp(7, 512);
    let (_, _, continuation) = next(rest)?;
    // Long answers come in parts. The phone returns the position to go on.
    let start = match *continuation {
        [0, ..] => 0,
        [2, a, b, ..] => usize::from(u16::from_be_bytes([a, b])),
        _ => return Err(bad("invalid continuation")),
    };
    let left = data.get(start..).ok_or_else(short)?;
    let part = left.get(..limit).unwrap_or(left);
    let mut answer = number::short(part.len()).to_be_bytes().to_vec();
    answer.extend_from_slice(part);
    if part.len() < left.len() {
        answer.push(2);
        answer.extend_from_slice(&number::short(start + part.len()).to_be_bytes());
    } else {
        answer.push(0);
    }
    Ok(answer)
}

/// A request for the protocols of another device's `service`.
pub fn query(service: u128) -> Vec<u8> {
    let pattern = sequence(&[uuid(service)]);
    let wanted = sequence(&[element(UINT, &4u16.to_be_bytes())]);
    let body = [&pattern[..], &0x0200u16.to_be_bytes(), &wanted, &[0]].concat();
    let size = number::short(body.len()).to_be_bytes();
    [&[6, 0, 1], &size[..], &body].concat()
}

/// The RFCOMM channel in the answer to [`query`].
pub fn channel(answer: &[u8]) -> Result<Option<u8>> {
    let (&[kind, _, _, _, _, a, b], data) = answer
        .split_first_chunk()
        .ok_or_else(|| bad("short service answer"))?;
    let size = usize::from(u16::from_be_bytes([a, b]));
    let data = data.get(..size).filter(|_| kind == 7);
    let mut channel = None;
    uuids(
        data.ok_or_else(|| bad("invalid service answer"))?,
        5,
        &mut |uuid, rest| {
            if let (true, Ok((UINT, [number @ 1..=30], _))) = (uuid == RFCOMM, next(rest)) {
                channel = channel.or(Some(*number));
            }
        },
    )?;
    Ok(channel)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn records() -> [Record; 2] {
        [Record::android_auto(8), Record::headset(3)]
    }

    #[test]
    fn finds_our_own_services() {
        let answer = answer(&query(HEADSET), &records());
        assert_eq!(answer[..3], [7, 0, 1]);
        assert_eq!(channel(&answer).unwrap(), Some(3));
        let none = super::answer(&query(HEADSET_GATEWAY), &records());
        assert_eq!(channel(&none).unwrap(), None);
        for n in 0..answer.len() - 1 {
            assert!(channel(&answer[..n]).is_err());
        }
    }

    #[test]
    fn answers_like_a_phone_asks() {
        // Android asks for all attributes of everything that uses L2CAP.
        let ask = |limit: u16, continuation: &[u8]| {
            let all = sequence(&[element(UINT, &0xffffu32.to_be_bytes())]);
            let pattern = sequence(&[uuid(L2CAP)]);
            let body = [&pattern[..], &limit.to_be_bytes(), &all, continuation].concat();
            let size = number::short(body.len()).to_be_bytes();
            [&[6, 0, 9], &size[..], &body].concat()
        };
        let whole = answer(&ask(512, &[0]), &records());
        assert_eq!(whole.last(), Some(&0));
        let service = ANDROID_AUTO.to_be_bytes();
        assert!(whole.windows(16).any(|w| w == service));
        let size = usize::from(u16::from_be_bytes([whole[5], whole[6]]));
        assert_eq!(whole.len(), 7 + size + 1);

        // The same in small parts.
        let mut joined = Vec::new();
        let mut continuation = vec![0];
        loop {
            let part = answer(&ask(20, &continuation), &records());
            let size = usize::from(u16::from_be_bytes([part[5], part[6]]));
            assert!(size <= 20);
            joined.extend_from_slice(&part[7..7 + size]);
            continuation = part[7 + size..].to_vec();
            if continuation == [0] {
                break;
            }
        }
        assert_eq!(joined, whole[7..7 + size]);
    }

    #[test]
    fn malformed_requests_are_refused() {
        assert_eq!(answer(&[6, 0], &records()), []);
        for body in [
            &[][..],
            &[0x35],
            &[0x35, 200, 1],
            &[0x36, 0xff, 0xff],
            &[0xff; 9],
        ] {
            for kind in [2, 4, 6, 9] {
                let request = [&[kind, 0, 1, 0, u8::try_from(body.len()).unwrap()], body].concat();
                assert_eq!(answer(&request, &records()), [1, 0, 1, 0, 2, 0, 3]);
            }
        }
        let mut random = crate::test::Random(5);
        let good = query(HEADSET);
        for _ in 0..50_000 {
            let mut request = good.clone();
            let at = random.below(request.len());
            request[at] = random.byte();
            request.extend(random.bytes(8));
            let reply = answer(&request, &records());
            let _ = channel(&reply);
            let _ = channel(&random.bytes(64));
        }
    }
}
