//! Bluetooth without `BlueZ`: a small daemon on raw kernel sockets that pairs
//! phones, publishes the Android Auto service and hands out the Wi-Fi key.
//!
//! The kernel's management interface does the security procedures. bluetoothd
//! must not run at the same time, because both would answer the same requests.
pub mod daemon;
pub mod handshake;
pub mod keys;
pub mod mgmt;
pub mod sdp;

use crate::{Result, bad, net::check, number};
use std::{
    ffi::c_int,
    fmt,
    fs::File,
    os::fd::{AsRawFd, FromRawFd},
    str::FromStr,
    time::Duration,
};

const AF_BLUETOOTH: u16 = 31;
const L2CAP: c_int = 0;
const HCI: c_int = 1;
const RFCOMM: c_int = 3;

/// Least protection a link needs before data flows.
#[derive(Clone, Copy)]
pub enum Security {
    /// Service discovery, which happens before pairing. The kernel exempts it
    /// from encryption by its port.
    None,
    /// Encrypted with the key of a paired phone.
    Paired,
    /// And both users compared a number while pairing.
    Compared,
}

impl Security {
    /// The kernel's number.
    const fn level(self) -> u8 {
        match self {
            Self::None => 1,
            Self::Paired => 2,
            Self::Compared => 3,
        }
    }
}

/// Six bytes in transmission order, which is the reverse of the written one.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Address(pub [u8; 6]);

impl fmt::Display for Address {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let mut bytes = self.0;
        bytes.reverse();
        f.write_str(&crate::net::mac_text(bytes))
    }
}

impl FromStr for Address {
    type Err = ();

    fn from_str(text: &str) -> std::result::Result<Self, ()> {
        let mut address = Self::default();
        if text.len() != 17 {
            return Err(());
        }
        let mut parts = text.split(':').rev();
        for byte in &mut address.0 {
            let part = parts.next().filter(|p| p.len() == 2).ok_or(())?;
            *byte = u8::from_str_radix(part, 16).map_err(|_| ())?;
        }
        Ok(address)
    }
}

#[repr(C)]
#[derive(Default)]
struct L2capAddress {
    family: u16,
    /// Little endian on every machine.
    psm: [u8; 2],
    address: Address,
    channel: u16,
    kind: u8,
}

#[repr(C)]
#[derive(Default)]
struct RfcommAddress {
    family: u16,
    address: Address,
    channel: u8,
}

#[repr(C)]
#[derive(Default)]
struct HciAddress {
    family: u16,
    device: u16,
    channel: u16,
}

/// Which service of which device. The address is empty for listeners.
#[derive(Clone, Copy)]
pub enum Port {
    L2cap(u16),
    Rfcomm(u8),
}

fn socket(kind: c_int, protocol: c_int) -> Result<File> {
    let family = c_int::from(AF_BLUETOOTH);
    // SAFETY: takes no pointers.
    let fd = check(unsafe { libc::socket(family, kind | libc::SOCK_CLOEXEC, protocol) })?;
    // SAFETY: a new file descriptor that nothing else owns.
    Ok(unsafe { File::from_raw_fd(fd) })
}

fn option<T>(socket: &File, level: c_int, name: c_int, value: &T) -> Result<()> {
    // SAFETY: passes a plain value with its size.
    check(unsafe {
        libc::setsockopt(
            socket.as_raw_fd(),
            level,
            name,
            std::ptr::from_ref::<T>(value).cast(),
            number::size(size_of::<T>()),
        )
    })?;
    Ok(())
}

/// Calls `bind` or `connect`.
fn attach<T>(
    call: unsafe extern "C" fn(c_int, *const libc::sockaddr, libc::socklen_t) -> c_int,
    socket: &File,
    address: &T,
) -> Result<()> {
    // SAFETY: passes a Bluetooth address structure with its size.
    check(unsafe {
        call(
            socket.as_raw_fd(),
            std::ptr::from_ref::<T>(address).cast(),
            number::size(size_of::<T>()),
        )
    })?;
    Ok(())
}

impl Port {
    fn socket(self, security: Security) -> Result<File> {
        let socket = match self {
            Self::L2cap(_) => socket(libc::SOCK_SEQPACKET, L2CAP)?,
            Self::Rfcomm(_) => socket(libc::SOCK_STREAM, RFCOMM)?,
        };
        let (sol_bluetooth, bt_security) = (274, 4);
        option(&socket, sol_bluetooth, bt_security, &[security.level(), 0])?;
        Ok(socket)
    }

    fn attach(
        self,
        call: unsafe extern "C" fn(c_int, *const libc::sockaddr, libc::socklen_t) -> c_int,
        socket: &File,
        address: Address,
    ) -> Result<()> {
        match self {
            Self::L2cap(psm) => {
                let address = L2capAddress {
                    family: AF_BLUETOOTH,
                    psm: psm.to_le_bytes(),
                    address,
                    ..L2capAddress::default()
                };
                attach(call, socket, &address)
            }
            Self::Rfcomm(channel) => {
                let address = RfcommAddress {
                    family: AF_BLUETOOTH,
                    address,
                    channel,
                };
                attach(call, socket, &address)
            }
        }
    }

    pub fn listen(self, local: Address, security: Security) -> Result<File> {
        let socket = self.socket(security)?;
        self.attach(libc::bind, &socket, local)?;
        // SAFETY: plain system call on our own socket.
        check(unsafe { libc::listen(socket.as_raw_fd(), 4) })?;
        Ok(socket)
    }

    /// Connects within `limit`, which includes reaching the device by radio.
    pub fn connect(
        self,
        local: Address,
        remote: Address,
        security: Security,
        limit: Duration,
    ) -> Result<File> {
        let socket = self.socket(security)?;
        time_limit(&socket, limit)?;
        let any = match self {
            Self::L2cap(_) => Self::L2cap(0),
            Self::Rfcomm(_) => Self::Rfcomm(0),
        };
        any.attach(libc::bind, &socket, local)?;
        self.attach(libc::connect, &socket, remote)?;
        Ok(socket)
    }

    /// Waits for a connection and returns it with the peer's address.
    pub fn accept(self, listener: &File) -> Result<(File, Address)> {
        let accept = |address: *mut libc::sockaddr, mut size: libc::socklen_t| {
            let (fd, flags) = (listener.as_raw_fd(), libc::SOCK_CLOEXEC);
            // SAFETY: the address structure is as large as announced.
            let fd = check(unsafe { libc::accept4(fd, address, &raw mut size, flags) })?;
            // SAFETY: a new file descriptor that nothing else owns.
            Ok::<_, std::io::Error>(unsafe { File::from_raw_fd(fd) })
        };
        match self {
            Self::L2cap(_) => {
                let mut a = L2capAddress::default();
                let socket = accept((&raw mut a).cast(), number::size(size_of_val(&a)))?;
                Ok((socket, a.address))
            }
            Self::Rfcomm(_) => {
                let mut a = RfcommAddress::default();
                let socket = accept((&raw mut a).cast(), number::size(size_of_val(&a)))?;
                Ok((socket, a.address))
            }
        }
    }
}

/// Limits every later wait on the socket.
pub fn time_limit(socket: &File, limit: Duration) -> Result<()> {
    let micros = limit.as_micros();
    let limit = libc::timeval {
        tv_sec: (micros / 1_000_000).try_into().map_err(bad)?,
        tv_usec: (micros % 1_000_000).try_into().map_err(bad)?,
    };
    option(socket, libc::SOL_SOCKET, libc::SO_RCVTIMEO, &limit)?;
    option(socket, libc::SOL_SOCKET, libc::SO_SNDTIMEO, &limit)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn converts_addresses() {
        let address: Address = "00:1a:7D:DA:71:13".parse().unwrap();
        assert_eq!(address.0, [0x13, 0x71, 0xda, 0x7d, 0x1a, 0]);
        assert_eq!(address.to_string(), "00:1A:7D:DA:71:13");
        for wrong in [
            "",
            "00:1a:7D:DA:71",
            "00:1a:7D:DA:71:1",
            "00:1a:7D:DA:71:1g",
            "001a7DDA711300:11",
        ] {
            assert!(wrong.parse::<Address>().is_err(), "{wrong}");
        }
    }
}
