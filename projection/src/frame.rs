//! Transport framing: channel, flags and length in front of every fragment.
//!
//! Every fragment is encrypted on its own, so decryption happens between
//! [`read`] and [`Assembler::push`].
use crate::{Result, bad, number};
use std::io::Read;

pub const FIRST: u8 = 1;
pub const LAST: u8 = 2;
/// Channel management on a service channel, as opposed to its own messages.
pub const CONTROL: u8 = 4;
pub const ENCRYPTED: u8 = 8;

/// Plaintext per outgoing fragment. The phone receives into 16 KiB buffers.
const FRAGMENT: usize = 16000;
/// One TLS record of 16 KiB plaintext plus its overhead.
const MAX_PAYLOAD: usize = 0x4000 + 1024;
/// Far above a key frame at the 6 Mbit/s that 1280x720 may use.
pub const MAX_VIDEO: usize = 2 << 20;
const MAX_OTHER: usize = 128 << 10;
pub const CHANNELS: usize = 16;

#[derive(Debug, PartialEq, Eq)]
pub struct Frame {
    pub channel: u8,
    pub flags: u8,
    /// Announced plaintext size of the whole message, on a first fragment.
    pub total: usize,
    pub payload: Vec<u8>,
}

/// Reads one fragment. Blocks until it is complete.
pub fn read(from: &mut impl Read) -> Result<Frame> {
    let mut head = [0; 4];
    from.read_exact(&mut head)?;
    let [channel, flags, hi, lo] = head;
    let size = usize::from(u16::from_be_bytes([hi, lo]));
    if size > MAX_PAYLOAD || usize::from(channel) >= CHANNELS || flags > 15 {
        return Err(bad("invalid frame header"));
    }
    let total = if flags & (FIRST | LAST) == FIRST {
        let mut size = [0; 4];
        from.read_exact(&mut size)?;
        number::index(u32::from_be_bytes(size))
    } else {
        0
    };
    let mut payload = vec![0; size];
    from.read_exact(&mut payload)?;
    Ok(Frame {
        channel,
        flags,
        total,
        payload,
    })
}

/// Splits a message into fragments, passing each through `seal`.
pub fn write(
    out: &mut Vec<u8>,
    channel: u8,
    flags: u8,
    message: &[u8],
    mut seal: impl FnMut(&[u8], &mut Vec<u8>) -> Result<()>,
) -> Result<()> {
    let count = message.len().div_ceil(FRAGMENT).max(1);
    for (i, part) in message.chunks(FRAGMENT).enumerate() {
        let mut flags = flags;
        if i == 0 {
            flags |= FIRST;
        }
        if i + 1 == count {
            flags |= LAST;
        }
        let mut sealed = Vec::with_capacity(part.len() + 64);
        seal(part, &mut sealed)?;
        let size = u16::try_from(sealed.len()).map_err(|_| bad("fragment too large"))?;
        out.extend_from_slice(&[channel, flags]);
        out.extend_from_slice(&size.to_be_bytes());
        if flags & (FIRST | LAST) == FIRST {
            out.extend_from_slice(&number::size(message.len()).to_be_bytes());
        }
        out.extend_from_slice(&sealed);
    }
    Ok(())
}

#[derive(Debug, PartialEq, Eq)]
pub struct Message {
    pub channel: u8,
    pub control: bool,
    pub kind: u16,
    data: Vec<u8>,
}

impl Message {
    pub fn body(&self) -> &[u8] {
        self.data.get(2..).unwrap_or_default()
    }
}

struct Partial {
    flags: u8,
    total: usize,
    data: Vec<u8>,
}

/// Joins decrypted fragments. Channels may interleave, messages on one may not.
pub struct Assembler {
    /// The only channel that may carry messages above 128 KiB.
    pub video: u8,
    partial: [Option<Partial>; CHANNELS],
}

impl Assembler {
    pub const fn new(video: u8) -> Self {
        Self {
            video,
            partial: [const { None }; CHANNELS],
        }
    }

    pub fn push(
        &mut self,
        channel: u8,
        flags: u8,
        total: usize,
        mut plain: Vec<u8>,
    ) -> Result<Option<Message>> {
        let limit = if channel == self.video {
            MAX_VIDEO
        } else {
            MAX_OTHER
        };
        let slot = self
            .partial
            .get_mut(usize::from(channel))
            .ok_or_else(|| bad("invalid channel"))?;
        if flags & FIRST != 0 {
            if slot.is_some() {
                return Err(bad("message starts inside another"));
            }
            if flags & LAST == 0 {
                if total > limit || plain.len() > total {
                    return Err(bad("invalid message size"));
                }
                *slot = Some(Partial {
                    flags,
                    total,
                    data: plain,
                });
                return Ok(None);
            }
        } else {
            let mut partial = slot
                .take()
                .ok_or_else(|| bad("fragment without a message"))?;
            if (partial.flags ^ flags) & (CONTROL | ENCRYPTED) != 0
                || partial.data.len() + plain.len() > partial.total
            {
                return Err(bad("fragment does not match its message"));
            }
            partial.data.append(&mut plain);
            if flags & LAST == 0 {
                *slot = Some(partial);
                return Ok(None);
            }
            plain = partial.data;
        }
        let kind = plain.first_chunk().ok_or_else(|| bad("short message"))?;
        Ok(Some(Message {
            channel,
            control: flags & CONTROL != 0,
            kind: u16::from_be_bytes(*kind),
            data: plain,
        }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[expect(clippy::unnecessary_wraps, reason = "as `write` wants it")]
    fn plain(part: &[u8], out: &mut Vec<u8>) -> Result<()> {
        out.extend_from_slice(part);
        Ok(())
    }

    fn feed(bytes: &[u8]) -> Result<Vec<Message>> {
        let mut rest = bytes;
        let mut assembler = Assembler::new(3);
        let mut messages = Vec::new();
        while !rest.is_empty() {
            let f = read(&mut rest)?;
            messages.extend(assembler.push(f.channel, f.flags, f.total, f.payload)?);
        }
        Ok(messages)
    }

    #[test]
    fn splits_and_joins_interleaved_channels() {
        let big: Vec<u8> = (0..50_000u64).map(number::low).collect();
        let (mut a, mut b) = (Vec::new(), Vec::new());
        write(&mut a, 3, 0, &big, plain).unwrap();
        write(&mut b, 0, CONTROL, &[0, 11, 8, 1], plain).unwrap();
        // The small message arrives between two fragments of the large one.
        let first = 8 + FRAGMENT;
        let mixed = [&a[..first], &b, &a[first..]].concat();
        let messages = feed(&mixed).unwrap();
        assert_eq!(messages.len(), 2);
        assert_eq!((messages[0].kind, messages[0].control), (11, true));
        assert_eq!(messages[0].body(), [8, 1]);
        assert_eq!(messages[1].body(), &big[2..]);
        // Every truncation is an error, never a hang or a panic.
        for n in [1, 3, 5, 7, 100, first + 2, mixed.len() - 1] {
            assert!(feed(&mixed[..n]).is_err());
        }
    }

    #[test]
    fn rejects_malformed_frames() {
        let cases: [(&str, &[u8]); 9] = [
            ("channel out of range", &[16, 3, 0, 2, 0, 1]),
            ("unknown flags", &[0, 0x13, 0, 2, 0, 1]),
            ("payload above one TLS record", &[0, 3, 0xff, 0xff]),
            ("no message type", &[0, 3, 0, 1, 0]),
            ("empty message", &[0, 3, 0, 0]),
            ("middle without first", &[0, 0, 0, 1, 0]),
            ("last without first", &[0, 2, 0, 1, 0]),
            (
                "total above limit",
                &[0, 1, 0, 1, 0xff, 0xff, 0xff, 0xff, 0],
            ),
            ("total below first part", &[0, 1, 0, 2, 0, 0, 0, 1, 0, 0]),
        ];
        for (name, bytes) in cases {
            assert!(feed(bytes).is_err(), "{name}");
        }
        let first = [0, 1, 0, 1, 0, 0, 0, 2, 0];
        let with = |rest: &[u8]| feed(&[&first, rest].concat());
        assert!(with(&first).is_err(), "message inside message");
        assert!(with(&[0, 2, 0, 2, 0, 0]).is_err(), "above its total");
        assert!(with(&[0, 6, 0, 1, 0]).is_err(), "flags changed");
        assert!(with(&[0, 2, 0, 1, 0]).is_ok());
        // Only video may be large.
        assert!(feed(&[3, 1, 0, 1, 0, 16, 0, 0, 0]).is_ok());
        assert!(feed(&[4, 1, 0, 1, 0, 16, 0, 0, 0]).is_err());
    }

    #[test]
    fn random_bytes_never_panic() {
        let mut random = crate::test::Random(1);
        for _ in 0..20_000 {
            let mut bytes = random.bytes(64);
            if let [channel, flags, hi, ..] = &mut bytes[..] {
                (*channel, *flags, *hi) = (*channel % 17, *flags % 17, 0);
            }
            let _ = feed(&bytes);
        }
    }
}
