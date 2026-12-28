//! ioctl request numbers and calls for the driver interfaces this program
//! uses directly instead of through C libraries.
use crate::{Result, net::check};
use std::{
    ffi::c_int,
    io::{Error, ErrorKind},
};

const WRITE: u32 = 1;
const READ: u32 = 2;

const fn number(direction: u32, group: u8, number: u8, size: usize) -> u32 {
    let small = u32::from_be_bytes([0, 0, group, number]);
    direction << 30 | crate::number::size(size) << 16 | small
}

/// `_IO`
pub const fn none(group: u8, n: u8) -> u32 {
    number(0, group, n, 0)
}
/// `_IOW`
pub const fn write<T>(group: u8, n: u8) -> u32 {
    number(WRITE, group, n, size_of::<T>())
}
/// `_IOR`
pub const fn read<T>(group: u8, n: u8) -> u32 {
    number(READ, group, n, size_of::<T>())
}
/// `_IOWR`
pub const fn both<T>(group: u8, n: u8) -> u32 {
    number(READ | WRITE, group, n, size_of::<T>())
}

/// C libraries disagree about the type of these numbers.
#[cfg(target_env = "musl")]
pub const fn request(number: u32) -> libc::Ioctl {
    number.cast_signed()
}
#[cfg(not(target_env = "musl"))]
pub fn request(number: u32) -> libc::Ioctl {
    number.into()
}

/// Issues a request, again if a signal interrupts it.
///
/// # Safety
/// `T` must be the type that `request` takes, and every pointer inside it must
/// be valid for the access the driver makes.
pub unsafe fn call<T>(fd: c_int, number: u32, value: &mut T) -> Result<c_int> {
    loop {
        // SAFETY: upheld by the caller.
        match check(unsafe { libc::ioctl(fd, request(number), std::ptr::from_mut::<T>(value)) }) {
            Ok(n) => return Ok(n),
            Err(e) if e.kind() == ErrorKind::Interrupted => {}
            Err(e) => return Err(Error::new(e.kind(), format!("ioctl {number:#x}: {e}"))),
        }
    }
}

#[cfg(test)]
mod tests {
    use crate::{alsa, controls::*, drm, touch, usb, v4l2};

    /// The numbers contain the size of the structures, so this also finds most
    /// mistakes in those. The files come from a C program that prints the
    /// constants of the Linux 6.18 headers.
    #[test]
    fn numbers_and_sizes_match_the_kernel_headers() {
        let expected = if cfg!(target_pointer_width = "64") {
            include_str!("../tests/data/ioctl-64.txt")
        } else {
            include_str!("../tests/data/ioctl-32.txt")
        };
        let modules = [
            v4l2::NUMBERS,
            drm::NUMBERS,
            alsa::NUMBERS,
            usb::NUMBERS,
            touch::NUMBERS,
        ];
        let own = modules.concat();
        assert_eq!(own.len(), expected.lines().count());
        for ((name, number), line) in own.iter().zip(expected.lines()) {
            assert_eq!(format!("{name} {number:#x}"), line);
        }
        let sizes = [
            size_of::<Sps>(),
            size_of::<Pps>(),
            size_of::<ScalingMatrix>(),
            size_of::<SliceParams>(),
            size_of::<DecodeParams>(),
        ];
        assert_eq!(sizes, SIZES);
    }

    const SIZES: [usize; 5] = [1048, 12, 480, 152, 560];
}
