//! Wired phones: Android Open Accessory over Linux usbfs, without libusb.
//!
//! UNTESTED on hardware. The descriptor parser has unit tests.
use crate::{Result, bad, ioctl, net::Link, number};
use std::{
    fs::{self, File, OpenOptions},
    io::{ErrorKind, Read, Write},
    os::fd::AsRawFd,
    path::Path,
    ptr,
    sync::Arc,
};

const GOOGLE: u16 = 0x18d1;
/// Accessory mode, with and without debugging and audio.
const ACCESSORY: std::ops::RangeInclusive<u16> = 0x2d00..=0x2d05;
const TRANSFER: usize = 16384;

#[repr(C)]
struct Control {
    kind: u8,
    request: u8,
    value: u16,
    index: u16,
    size: u16,
    timeout: u32,
    data: *mut u8,
}

#[repr(C)]
struct Bulk {
    endpoint: u32,
    size: u32,
    timeout: u32,
    data: *mut u8,
}

const CONTROL: u32 = ioctl::both::<Control>(b'U', 0);
const BULK: u32 = ioctl::both::<Bulk>(b'U', 2);
const CLAIM: u32 = ioctl::read::<u32>(b'U', 15);

fn control(device: &File, kind: u8, request: u8, index: u16, data: &mut [u8]) -> Result<usize> {
    let mut transfer = Control {
        kind,
        request,
        value: 0,
        index,
        size: number::short(data.len()),
        timeout: 1000,
        data: data.as_mut_ptr(),
    };
    // SAFETY: `data` is valid for `size` bytes during the call.
    let n = unsafe { ioctl::call(device.as_raw_fd(), CONTROL, &mut transfer)? };
    usize::try_from(n).map_err(bad)
}

fn bulk(device: &File, endpoint: u8, data: *mut u8, size: usize, timeout: u32) -> Result<usize> {
    let mut transfer = Bulk {
        endpoint: endpoint.into(),
        size: number::size(size),
        timeout,
        data,
    };
    // SAFETY: the callers pass a buffer of `size` bytes, writable for reads.
    let n = unsafe { ioctl::call(device.as_raw_fd(), BULK, &mut transfer)? };
    usize::try_from(n).map_err(bad)
}

struct Reader {
    device: Arc<File>,
    endpoint: u8,
    buffer: Box<[u8; TRANSFER]>,
    start: usize,
    end: usize,
}

impl Read for Reader {
    fn read(&mut self, out: &mut [u8]) -> Result<usize> {
        if self.start == self.end {
            // Shorter reads would fail if the phone sends a full transfer.
            let data = self.buffer.as_mut_ptr();
            self.end = bulk(&self.device, self.endpoint, data, TRANSFER, 0)?;
            self.start = 0;
            if self.end == 0 {
                return Err(ErrorKind::Interrupted.into());
            }
        }
        let ready = self.buffer.get(self.start..self.end).unwrap_or_default();
        let n = (&*ready).read(out)?;
        self.start += n;
        Ok(n)
    }
}

struct Writer {
    device: Arc<File>,
    endpoint: u8,
    packet: usize,
}

impl Write for Writer {
    fn write(&mut self, data: &[u8]) -> Result<usize> {
        let part = data.get(..TRANSFER).unwrap_or(data);
        let n = bulk(
            &self.device,
            self.endpoint,
            part.as_ptr().cast_mut(),
            part.len(),
            5000,
        )?;
        // An empty packet tells the phone that a full last packet was the end.
        if n == data.len() && n % self.packet == 0 {
            bulk(&self.device, self.endpoint, ptr::null_mut(), 0, 5000)?;
        }
        Ok(n)
    }
    fn flush(&mut self) -> Result<()> {
        Ok(())
    }
}

/// Finds the accessory interface: (interface, IN, OUT, OUT packet size).
fn endpoints(descriptors: &[u8]) -> Option<(u8, u8, u8, usize)> {
    let mut rest = descriptors;
    let mut interface = None;
    let (mut input, mut output) = (None, None);
    while let Some(&size) = rest.first() {
        let (item, tail) = rest.split_at_checked(usize::from(size).max(2))?;
        rest = tail;
        match *item {
            [9, 4, number, 0, _, 0xff, 0xff, 0, _] if interface.is_none() => {
                interface = Some(number);
            }
            [_, 4, ..] if interface.is_some() => break,
            [7, 5, address, 2, lo, hi, _] if interface.is_some() => {
                let packet = usize::from(u16::from_le_bytes([lo, hi]));
                if address & 0x80 != 0 {
                    input = Some(address);
                } else {
                    output = Some((address, packet.max(1)));
                }
            }
            _ => {}
        }
    }
    let (output, packet) = output?;
    Some((interface?, input?, output, packet))
}

fn connect(device: File) -> Result<Link> {
    let mut descriptors = Vec::new();
    (&device).take(4096).read_to_end(&mut descriptors)?;
    let (interface, input, output, packet) =
        endpoints(&descriptors).ok_or_else(|| bad("no accessory interface"))?;
    // SAFETY: takes a pointer to the interface number.
    unsafe { ioctl::call(device.as_raw_fd(), CLAIM, &mut u32::from(interface))? };
    let device = Arc::new(device);
    Ok(Link {
        reader: Box::new(Reader {
            device: Arc::clone(&device),
            endpoint: input,
            buffer: Box::new([0; TRANSFER]),
            start: 0,
            end: 0,
        }),
        writer: Box::new(Writer {
            device,
            endpoint: output,
            packet,
        }),
    })
}

/// Asks a device to become an accessory. It then reconnects under a new ID.
fn switch(device: &File) -> Result<()> {
    let mut version = [0; 2];
    let n = control(device, 0xc0, 51, 0, &mut version)?;
    if n != 2 || !(1..=2).contains(&u16::from_le_bytes(version)) {
        return Err(bad("not an Android device"));
    }
    // Android starts the app that registered for this manufacturer and model.
    let strings = ["Android\0", "Android Auto\0", "Android Auto\0", "1.0\0"];
    for (index, text) in strings.into_iter().enumerate() {
        control(
            device,
            0x40,
            52,
            number::short(index),
            &mut text.as_bytes().to_vec(),
        )?;
    }
    control(device, 0x40, 53, 0, &mut [])?;
    Ok(())
}

fn number(path: &Path, name: &str, radix: u32) -> Option<u16> {
    let text = fs::read_to_string(path.join(name)).ok()?;
    u16::from_str_radix(text.trim(), radix).ok()
}

/// Looks at all USB devices once. Devices that were asked to switch mode are
/// remembered in `asked` so each is only bothered once.
pub fn scan(asked: &mut Vec<(u16, u16)>) -> Option<Link> {
    let mut present = Vec::new();
    let mut found = None;
    for entry in fs::read_dir("/sys/bus/usb/devices").ok()?.flatten() {
        let path = entry.path();
        let id = |name| number(&path, name, 16);
        let place = |name| number(&path, name, 10);
        let (Some(vendor), Some(product), Some(class), Some(bus), Some(address)) = (
            id("idVendor"),
            id("idProduct"),
            id("bDeviceClass"),
            place("busnum"),
            place("devnum"),
        ) else {
            continue; // an interface
        };
        present.push((bus, address));
        let hub = 9;
        if class == hub || found.is_some() {
            continue;
        }
        let node = format!("/dev/bus/usb/{bus:03}/{address:03}");
        let Ok(device) = OpenOptions::new().read(true).write(true).open(&node) else {
            continue;
        };
        if vendor == GOOGLE && ACCESSORY.contains(&product) {
            found = connect(device)
                .inspect_err(|e| eprintln!("USB accessory: {e}"))
                .ok();
        } else if !asked.contains(&(bus, address)) {
            asked.push((bus, address));
            if switch(&device).is_ok() {
                eprintln!("USB device {bus}-{address} switches to accessory mode");
            }
        }
    }
    asked.retain(|device| present.contains(device));
    found
}

/// For the comparison with the kernel headers in `ioctl`.
#[cfg(test)]
pub const NUMBERS: &[(&str, u32)] = &[("CONTROL", CONTROL), ("BULK", BULK), ("CLAIM", CLAIM)];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_the_accessory_interface() {
        let mut bytes = vec![18, 1];
        bytes.resize(18, 0);
        bytes.extend([9, 2, 0, 0, 2, 1, 0, 0, 0]);
        let accessory = [9, 4, 0, 0, 2, 0xff, 0xff, 0, 3];
        bytes.extend(accessory);
        bytes.extend([7, 5, 0x81, 2, 0, 2, 0, 7, 5, 0x02, 2, 0, 2, 0]);
        // Debugging uses another vendor interface that must not be taken.
        bytes.extend([9, 4, 1, 0, 2, 0xff, 0x42, 1, 0]);
        bytes.extend([7, 5, 0x83, 2, 0, 2, 0, 7, 5, 0x04, 2, 0, 2, 0]);
        assert_eq!(endpoints(&bytes), Some((0, 0x81, 2, 512)));
        for n in 0..50 {
            assert_eq!(endpoints(&bytes[..n]), None, "{n}");
        }
        let mut random = crate::test::Random(3);
        for _ in 0..10_000 {
            let _ = endpoints(&random.bytes(80));
        }
    }
}
