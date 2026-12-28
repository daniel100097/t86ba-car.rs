//! The phone's side of the Wi-Fi access point.
use crate::{Result, bad, ioctl, number};
use std::{
    ffi::c_int,
    io::{Error, ErrorKind, Read, Write},
    net::{Ipv4Addr, TcpListener, UdpSocket},
    os::fd::AsRawFd,
    ptr,
    time::Duration,
};

/// A connected phone. The two halves are used by different threads.
pub struct Link {
    pub reader: Box<dyn Read + Send>,
    pub writer: Box<dyn Write + Send>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Interface {
    pub address: Ipv4Addr,
    pub mac: [u8; 6],
}

pub fn check(result: c_int) -> Result<c_int> {
    if result < 0 {
        return Err(Error::last_os_error());
    }
    Ok(result)
}

const GET_ADDRESS: u32 = 0x8915;
const GET_HARDWARE: u32 = 0x8927;

/// `struct ifreq` with an address. Some systems have a slightly smaller one.
#[repr(C)]
struct Request {
    name: [u8; 16],
    family: u16,
    data: [u8; 38],
}

/// Current IPv4 and MAC address. For an access point the latter is its BSSID.
pub fn interface(name: &str) -> Result<Interface> {
    let socket = UdpSocket::bind("0.0.0.0:0")?;
    let query = |number| {
        let mut request = Request {
            name: [0; 16],
            family: 0,
            data: [0; 38],
        };
        let room = request.name.iter_mut().take(15);
        room.zip(name.bytes()).for_each(|(to, b)| *to = b);
        // SAFETY: `Request` is the structure of these requests.
        unsafe { ioctl::call(socket.as_raw_fd(), number, &mut request) }
            .map_err(|e| Error::new(e.kind(), format!("interface {name}: {e}")))?;
        Ok::<_, Error>(request.data)
    };
    // Two bytes of port, then the address.
    let [_, _, a, b, c, d, ..] = query(GET_ADDRESS)?;
    let [m0, m1, m2, m3, m4, m5, ..] = query(GET_HARDWARE)?;
    Ok(Interface {
        address: [a, b, c, d].into(),
        mac: [m0, m1, m2, m3, m4, m5],
    })
}

pub fn mac_text(mac: [u8; 6]) -> String {
    mac.map(|b| format!("{b:02X}")).join(":")
}

/// Listens on one interface only, so that phones on the car's other networks
/// or the internet uplink cannot connect.
pub fn listen(interface_name: &str, port: u16) -> Result<TcpListener> {
    let interface = interface(interface_name)?;
    let listener = TcpListener::bind((interface.address, port))?;
    let name = interface_name.as_bytes();
    // SAFETY: the option value is a byte string with its length.
    check(unsafe {
        libc::setsockopt(
            listener.as_raw_fd(),
            libc::SOL_SOCKET,
            libc::SO_BINDTODEVICE,
            name.as_ptr().cast(),
            number::size(name.len()),
        )
    })?;
    Ok(listener)
}

/// Waits for one phone and stops listening.
pub fn accept(listener: &TcpListener) -> Result<Link> {
    let (stream, _) = listener.accept()?;
    stream.set_nodelay(true)?;
    // A phone that stops reading must not block the whole program.
    stream.set_write_timeout(Some(Duration::from_secs(5)))?;
    Ok(Link {
        reader: Box::new(stream.try_clone()?),
        writer: Box::new(stream),
    })
}

/// Waits until `fd` has any of `events`. Returns false after the time limit.
pub fn poll(fd: c_int, events: i16, limit: Option<Duration>) -> Result<bool> {
    let mut poll = libc::pollfd {
        fd,
        events,
        revents: 0,
    };
    let limit = limit.map_or(-1, |t| c_int::try_from(t.as_millis()).unwrap_or(c_int::MAX));
    // SAFETY: one valid pollfd.
    match check(unsafe { libc::poll(&raw mut poll, 1, limit) }) {
        Err(e) if e.kind() == ErrorKind::Interrupted => Ok(false),
        Err(e) => Err(e),
        Ok(0) => Ok(false),
        Ok(_) if poll.revents & events != 0 => Ok(true),
        Ok(_) => Err(bad("device or connection closed")),
    }
}

/// Memory shared with a driver.
pub struct Map {
    start: *mut u8,
    size: usize,
}

// SAFETY: the mapping is owned and only reachable through this value.
unsafe impl Send for Map {}

impl Map {
    pub fn new(fd: c_int, size: usize, offset: u64) -> Result<Self> {
        let offset = offset.cast_signed();
        // SAFETY: a new shared mapping of a device chosen by the kernel.
        let start = unsafe {
            libc::mmap64(
                ptr::null_mut(),
                size,
                libc::PROT_READ | libc::PROT_WRITE,
                libc::MAP_SHARED,
                fd,
                offset,
            )
        };
        if start == libc::MAP_FAILED {
            return Err(Error::last_os_error());
        }
        Ok(Self {
            start: start.cast(),
            size,
        })
    }

    pub const fn bytes(&mut self) -> &mut [u8] {
        // SAFETY: the mapping is this large and lives as long as `self`.
        unsafe { std::slice::from_raw_parts_mut(self.start, self.size) }
    }
}

impl Drop for Map {
    fn drop(&mut self) {
        // SAFETY: created by mmap with this size.
        unsafe {
            libc::munmap(self.start.cast(), self.size);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_interface_addresses() {
        let lo = interface("lo").unwrap();
        assert_eq!(lo.address, Ipv4Addr::LOCALHOST);
        assert_eq!(mac_text(lo.mac), "00:00:00:00:00:00");
        assert!(interface("nothing0").is_err());
    }
}
