//! 16 bit PCM through the kernel's sound interface, without libasound.
use crate::{Result, bad, config, ioctl, net::check, number::index};
use std::{
    fs::{File, OpenOptions},
    io::{Error, ErrorKind},
    os::{fd::AsRawFd, unix::fs::OpenOptionsExt},
};

const ACCESS: usize = 0;
const FORMAT: usize = 1;
const SUBFORMAT: usize = 2;

const SAMPLE_BITS: usize = 0;
const CHANNELS: usize = 2;
const RATE: usize = 3;
const PERIOD_SIZE: usize = 5;
const BUFFER_SIZE: usize = 9;

const INTEGER: u32 = 4;

#[repr(C)]
#[derive(Clone, Copy)]
struct Interval {
    min: u32,
    max: u32,
    flags: u32,
}

#[repr(C)]
struct Hardware {
    flags: u32,
    masks: [[u32; 8]; 8],
    intervals: [Interval; 21],
    requested: u32,
    changed: u32,
    info: u32,
    significant_bits: u32,
    rate: [u32; 2],
    fifo_size: usize,
    reserved: [u8; 64],
}

#[repr(C)]
#[derive(Default)]
struct Software {
    timestamps: i32,
    period_step: u32,
    sleep_min: u32,
    avail_min: usize,
    transfer_align: usize,
    start_threshold: usize,
    stop_threshold: usize,
    silence_threshold: usize,
    silence_size: usize,
    boundary: usize,
    protocol: u32,
    timestamp_type: u32,
    reserved: [u64; 7],
}

#[repr(C)]
struct Transfer {
    result: isize,
    data: *mut i16,
    frames: usize,
}

#[repr(C)]
struct CardInfo {
    card: i32,
    pad: i32,
    id: [u8; 16],
    driver: [u8; 16],
    name: [u8; 32],
    rest: [u8; 304],
}

const CARD_INFO: u32 = ioctl::read::<CardInfo>(b'U', 0x01);
const SET_HARDWARE: u32 = ioctl::both::<Hardware>(b'A', 0x11);
const SET_SOFTWARE: u32 = ioctl::both::<Software>(b'A', 0x13);
const PREPARE: u32 = ioctl::none(b'A', 0x40);
const DROP: u32 = ioctl::none(b'A', 0x43);
const WRITE: u32 = ioctl::write::<Transfer>(b'A', 0x50);
const READ: u32 = ioctl::read::<Transfer>(b'A', 0x51);

/// Finds a card by its name or short identifier.
fn card(wanted: &str) -> Result<u32> {
    let mut present = Vec::new();
    for number in 0..8 {
        let Ok(control) = File::open(format!("/dev/snd/controlC{number}")) else {
            continue;
        };
        let mut info = CardInfo {
            card: 0,
            pad: 0,
            id: [0; 16],
            driver: [0; 16],
            name: [0; 32],
            rest: [0; 304],
        };
        // SAFETY: `CardInfo` is the structure of this request.
        unsafe { ioctl::call(control.as_raw_fd(), CARD_INFO, &mut info)? };
        for name in [&info.name[..], &info.id] {
            let name = name.split(|&b| b == 0).next().unwrap_or_default();
            if name == wanted.as_bytes() {
                return Ok(number);
            }
            present.push(String::from_utf8_lossy(name).into_owned());
        }
    }
    let present = present.join(", ");
    Err(bad(format!("no sound card {wanted}, only: {present}")))
}

pub struct Pcm {
    file: File,
    pub channels: usize,
}

impl Pcm {
    /// Opens a device for playback in stereo.
    pub fn playback(device: &config::Pcm) -> Result<Self> {
        Self::open(device, 'p', 2..=2, 48000)
    }

    /// Opens a device for recording with one or two channels.
    pub fn capture(device: &config::Pcm, rate: u32) -> Result<Self> {
        Self::open(device, 'c', 1..=2, rate)
    }

    fn open(
        config::Pcm { card, device }: &config::Pcm,
        direction: char,
        channels: std::ops::RangeInclusive<u32>,
        rate: u32,
    ) -> Result<Self> {
        let path = format!("/dev/snd/pcmC{}D{device}{direction}", self::card(card)?);
        // Without O_NONBLOCK this would wait while another program plays.
        let file = OpenOptions::new()
            .read(true)
            .write(true)
            .custom_flags(libc::O_NONBLOCK)
            .open(&path)
            .map_err(|e| Error::new(e.kind(), format!("{path}: {e}")))?;
        // SAFETY: only changes the flags of our own descriptor.
        check(unsafe { libc::fcntl(file.as_raw_fd(), libc::F_SETFL, 0) })?;

        let one = |bit: u32| [1 << bit, 0, 0, 0, 0, 0, 0, 0];
        let any = Interval {
            min: 0,
            max: u32::MAX,
            flags: 0,
        };
        let mut hardware = Hardware {
            flags: 0,
            masks: [[u32::MAX; 8]; 8],
            intervals: [any; 21],
            requested: u32::MAX,
            changed: 0,
            info: 0,
            significant_bits: 0,
            rate: [0; 2],
            fifo_size: 0,
            reserved: [0; 64],
        };
        hardware.masks[ACCESS] = one(3); // interleaved read and write calls
        hardware.masks[FORMAT] = one(2); // signed 16 bit little endian
        hardware.masks[SUBFORMAT] = one(0);
        let range = |min, max| Interval {
            min,
            max,
            flags: INTEGER,
        };
        hardware.intervals[SAMPLE_BITS] = range(16, 16);
        hardware.intervals[CHANNELS] = range(*channels.start(), *channels.end());
        hardware.intervals[RATE] = range(rate, rate);
        // The kernel takes the shortest period and the longest buffer in range,
        // about 21 ms and 85 ms. The ES8388 is known to work with these.
        let period = if rate == 48000 { 1024 } else { 512 };
        hardware.intervals[PERIOD_SIZE] = range(period, period * 2);
        hardware.intervals[BUFFER_SIZE] = range(period * 2, period * 4);
        // SAFETY: `Hardware` is the structure of this request.
        unsafe { ioctl::call(file.as_raw_fd(), SET_HARDWARE, &mut hardware) }
            .map_err(|e| Error::new(e.kind(), format!("{path} does not take this format: {e}")))?;
        let period = index(hardware.intervals[PERIOD_SIZE].min);
        let buffer = index(hardware.intervals[BUFFER_SIZE].min);

        let mut software = Software {
            period_step: 1,
            avail_min: period,
            transfer_align: 1,
            start_threshold: if direction == 'p' { buffer / 2 } else { 1 },
            stop_threshold: buffer,
            ..Software::default()
        };
        // SAFETY: `Software` is the structure of this request.
        unsafe { ioctl::call(file.as_raw_fd(), SET_SOFTWARE, &mut software)? };
        let pcm = Self {
            file,
            channels: index(hardware.intervals[CHANNELS].min),
        };
        pcm.command(PREPARE)?;
        Ok(pcm)
    }

    fn command(&self, number: u32) -> Result<()> {
        // SAFETY: these requests take no argument.
        unsafe { ioctl::call(self.file.as_raw_fd(), number, &mut 0)? };
        Ok(())
    }

    fn transfer(&self, number: u32, data: *mut i16, samples: usize) -> Result<usize> {
        let mut done = 0;
        let total = samples / self.channels;
        while done < total {
            let mut transfer = Transfer {
                result: 0,
                // SAFETY: stays within the caller's buffer.
                data: unsafe { data.add(done * self.channels) },
                frames: total - done,
            };
            // SAFETY: the buffer holds `frames` frames.
            match unsafe { ioctl::call(self.file.as_raw_fd(), number, &mut transfer) } {
                Ok(_) => done += usize::try_from(transfer.result).unwrap_or(0),
                // An underrun or overrun. Continue as if starting anew.
                Err(e) if e.kind() == ErrorKind::BrokenPipe => self.command(PREPARE)?,
                Err(e) => return Err(e),
            }
        }
        Ok(done)
    }

    /// Plays interleaved samples. Blocks while the buffer is full.
    pub fn write(&self, samples: &[i16]) -> Result<()> {
        self.transfer(WRITE, samples.as_ptr().cast_mut(), samples.len())?;
        Ok(())
    }

    /// Records until `samples` is full.
    pub fn read(&self, samples: &mut [i16]) -> Result<()> {
        if !samples.len().is_multiple_of(self.channels) {
            return Err(bad("partial audio frame"));
        }
        self.transfer(READ, samples.as_mut_ptr(), samples.len())?;
        Ok(())
    }

    /// Stops and forgets what is buffered. The next write starts again.
    pub fn pause(&self) -> Result<()> {
        self.command(DROP)?;
        self.command(PREPARE)
    }
}

/// For the comparison with the kernel headers in `ioctl`.
#[cfg(test)]
pub const NUMBERS: &[(&str, u32)] = &[
    ("CARD_INFO", CARD_INFO),
    ("SET_HARDWARE", SET_HARDWARE),
    ("SET_SOFTWARE", SET_SOFTWARE),
    ("PREPARE", PREPARE),
    ("DROP", DROP),
    ("WRITE", WRITE),
    ("READ", READ),
];
