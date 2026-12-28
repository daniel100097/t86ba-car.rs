//! Installs a system image from standard input into the slot that is not running.
use crate::image::{self, HEADER, SLOT_SIZE};
use crate::os::{self, File, say};
use core::ffi::CStr;

const BLOCK: usize = 0x1_0000;
const MEMERASE: u32 = 0x4008_4d02;
/// The loader's attempt counter lives in the sixth RTC register.
const TRIES: (&CStr, u32) = (c"/sys/bus/nvmem/devices/nvmem0/nvmem", 20);
const FALLBACK: u32 = 0x200;

type Outcome = Result<(), &'static [u8]>;

struct Flash(File);

impl Flash {
    fn open(slot: usize) -> Option<Self> {
        let path = *[c"/dev/mtd1", c"/dev/mtd2"].get(slot)?;
        File::open_for_both(path).map(Self)
    }

    fn read(&self, offset: usize, buf: &mut [u8]) -> bool {
        u32::try_from(offset).is_ok_and(|at| self.0.read_at(at, buf))
    }

    fn erase(&self, offset: usize) -> bool {
        let (Ok(start), Ok(length)) = (u32::try_from(offset), u32::try_from(BLOCK)) else {
            return false;
        };
        // SAFETY: struct erase_info_user, a start and a length.
        unsafe { self.0.control(MEMERASE, &mut [start, length]) }
    }

    fn write(&self, offset: usize, data: &[u8]) -> bool {
        u32::try_from(offset).is_ok_and(|at| self.0.write_at(at, data))
    }

    fn sequence(&self) -> Option<u32> {
        let mut header = [0; HEADER];
        self.read(0, &mut header).then_some(())?;
        image::sequence(&header)
    }
}

fn running_slot() -> Option<usize> {
    let mut line = [0; 1024];
    let mut words = os::read(c"/proc/cmdline", &mut line).split(u8::is_ascii_whitespace);
    match words.find_map(|w| w.strip_prefix(b"car.slot="))? {
        b"a" => Some(0),
        b"b" => Some(1),
        _ => None,
    }
}

fn attempts() -> Option<u32> {
    let mut bytes = [0; 4];
    let file = File::open(TRIES.0)?;
    file.read_at(TRIES.1, &mut bytes)
        .then(|| u32::from_ne_bytes(bytes))
}

fn clear_attempts() -> bool {
    File::open_for_both(TRIES.0).is_some_and(|file| file.write_at(TRIES.1, &[0; 4]))
}

/// Behind the header: erased until the slot has been healthy once, then zero.
const CONFIRMED: usize = HEADER;

fn is_unconfirmed(flash: &Flash) -> bool {
    let mut word = [0; 4];
    flash.read(CONFIRMED, &mut word) && word != [0; 4]
}

/// An update that never became healthy may restart, which ends in a fallback.
/// A system that worked before stays up, whatever is missing now.
pub fn unhealthy() -> Outcome {
    match running_slot().and_then(Flash::open) {
        Some(flash) if is_unconfirmed(&flash) => Err(b"new system is not healthy, restarting\n"),
        _ => Ok(()),
    }
}

/// This boot works. Stop counting attempts and retire a slot that did not start.
pub fn healthy() -> Outcome {
    let state = attempts().ok_or(&b"cannot read the boot state\n"[..])?;
    if state & FALLBACK != 0
        && let Some(slot) = running_slot()
    {
        let other = Flash::open(slot ^ 1).ok_or(&b"cannot open flash\n"[..])?;
        if other.sequence().is_some() && !other.erase(0) {
            return Err(b"cannot retire the broken slot\n");
        }
        say(b"The newer system did not start and was removed.\n");
    }
    if let Some(flash) = running_slot().and_then(Flash::open)
        && is_unconfirmed(&flash)
        // Clearing bits needs no erase.
        && !flash.write(CONFIRMED, &[0; 4])
    {
        return Err(b"cannot confirm this system\n");
    }
    clear_attempts()
        .then_some(())
        .ok_or(b"cannot clear the boot state\n")
}

/// Reads standard input to its end. The image stays in RAM until it is checked.
fn receive() -> Result<&'static [u8], &'static [u8]> {
    // One byte more than fits, to notice images that are too long.
    let buf = os::allocate(SLOT_SIZE + 1).ok_or(&b"not enough memory\n"[..])?;
    let mut length = 0;
    while let Some(free) = buf.get_mut(length..).filter(|f| !f.is_empty()) {
        match os::input(free) {
            None => return Err(b"transfer failed\n"),
            Some(0) => break,
            Some(n) => length += n,
        }
    }
    Ok(buf.get(..length).unwrap_or_default())
}

pub fn install(to: Option<usize>) -> Outcome {
    let slot = to
        .or_else(|| running_slot().map(|s| s ^ 1))
        .ok_or(&b"not running from flash, name a slot\n"[..])?;
    if Some(slot) == running_slot() {
        return Err(b"refusing to overwrite the running system\n");
    }
    let image = receive()?;
    image::check(image)?;

    let flash = Flash::open(slot).ok_or(&b"cannot open flash\n"[..])?;
    let newest = [0, 1]
        .into_iter()
        .filter_map(|s| Flash::open(s)?.sequence())
        .max()
        .unwrap_or(0);
    say(if slot == 0 {
        b"Writing slot a "
    } else {
        b"Writing slot b "
    });
    let mut back = [0; 4096];
    for (start, block) in (0..).step_by(BLOCK).zip(image.chunks(BLOCK)) {
        if !flash.erase(start) {
            return Err(b"\nerase failed\n");
        }
        let pages = (start..).step_by(back.len()).zip(block.chunks(back.len()));
        for (at, page) in pages {
            // The first page holds the header. It goes in last, so an interrupted
            // update leaves a slot the loader ignores.
            if at == 0 {
                continue;
            }
            let written = flash.write(at, page)
                && back
                    .get_mut(..page.len())
                    .is_some_and(|back| flash.read(at, back) && back == page);
            if !written {
                return Err(b"\nwrite failed\n");
            }
        }
        say(b".");
    }
    let mut header = *image.first_chunk().ok_or(&b"no header\n"[..])?;
    let next = newest.wrapping_add(1);
    image::set_sequence(&mut header, next);
    if !flash.write(0, &header) || flash.sequence() != Some(next) {
        return Err(b"\nheader write failed\n");
    }
    clear_attempts();
    say(b" done. Restart to use it.\n");
    Ok(())
}

pub fn report(result: Outcome) -> i32 {
    match result {
        Ok(()) => 0,
        Err(text) => {
            say(text);
            1
        }
    }
}
