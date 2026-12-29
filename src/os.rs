//! Safe wrappers around the system calls of the launcher. The device build has
//! no standard library.
use core::{
    ffi::CStr,
    mem::zeroed,
    ptr::{null, null_mut},
    slice,
};

pub struct File(i32);

impl Drop for File {
    fn drop(&mut self) {
        // SAFETY: the descriptor is ours and not used afterwards.
        unsafe { libc::close(self.0) };
    }
}

/// The result of a transfer, unless it failed.
fn transferred(n: isize) -> Option<usize> {
    usize::try_from(n).ok()
}

impl File {
    fn with(path: &CStr, flags: i32, mode: libc::mode_t) -> Option<Self> {
        // SAFETY: the path ends with a zero byte.
        let fd = unsafe { libc::open(path.as_ptr(), flags | libc::O_CLOEXEC, mode) };
        (fd >= 0).then_some(Self(fd))
    }

    /// Never blocks and never follows a link.
    pub fn open(path: &CStr) -> Option<Self> {
        let flags = libc::O_RDONLY | libc::O_NOFOLLOW | libc::O_NONBLOCK;
        Self::with(path, flags, 0)
    }

    pub fn open_for_both(path: &CStr) -> Option<Self> {
        Self::with(path, libc::O_RDWR, 0)
    }

    /// Replaces a file by an empty one that only root can read.
    pub fn create(path: &CStr) -> Option<Self> {
        remove(path);
        let flags = libc::O_WRONLY | libc::O_CREAT | libc::O_EXCL;
        Self::with(path, flags, 0o600)
    }

    pub fn write(&self, data: &[u8]) -> bool {
        // SAFETY: the pointer and length belong to `data`.
        let n = unsafe { libc::write(self.0, data.as_ptr().cast(), data.len()) };
        transferred(n) == Some(data.len())
    }

    pub fn read(&self, buf: &mut [u8]) -> Option<usize> {
        // SAFETY: the pointer and length belong to `buf`.
        transferred(unsafe { libc::read(self.0, buf.as_mut_ptr().cast(), buf.len()) })
    }

    pub fn read_at(&self, at: u32, buf: &mut [u8]) -> bool {
        let (to, len) = (buf.as_mut_ptr().cast(), buf.len());
        // SAFETY: the pointer and length belong to `buf`.
        transferred(unsafe { libc::pread(self.0, to, len, at.into()) }) == Some(len)
    }

    pub fn write_at(&self, at: u32, data: &[u8]) -> bool {
        let (from, len) = (data.as_ptr().cast(), data.len());
        // SAFETY: the pointer and length belong to `data`.
        transferred(unsafe { libc::pwrite(self.0, from, len, at.into()) }) == Some(len)
    }

    pub fn sync(&self) -> bool {
        // SAFETY: takes no pointers.
        unsafe { libc::fsync(self.0) == 0 }
    }

    /// # Safety
    /// `T` must be the structure that this request reads or writes.
    pub unsafe fn control<T: ?Sized>(&self, request: u32, value: &mut T) -> bool {
        let value: *mut T = value;
        // SAFETY: the caller vouches for the type.
        unsafe { libc::ioctl(self.0, request.cast_signed(), value.cast::<u8>()) >= 0 }
    }

    /// # Safety
    /// The request must take a number and not a pointer.
    pub unsafe fn command(&self, request: u32, number: i32) -> bool {
        // SAFETY: the caller vouches for the request.
        unsafe { libc::ioctl(self.0, request.cast_signed(), number) >= 0 }
    }

    /// Maps `len` bytes of a device for the rest of the program's life.
    pub fn map(&self, len: usize) -> Option<&'static mut [u8]> {
        map(len, libc::MAP_SHARED, self.0)
    }

    /// Waits up to 200 ms for input. Fails when the device is gone.
    pub fn wait(&self) -> Option<bool> {
        let mut poll = libc::pollfd {
            fd: self.0,
            events: libc::POLLIN,
            revents: 0,
        };
        // SAFETY: one valid entry.
        let n = unsafe { libc::poll(&raw mut poll, 1, 200) };
        let gone = libc::POLLERR | libc::POLLHUP | libc::POLLNVAL;
        (n >= 0 && poll.revents & gone == 0).then_some(n > 0)
    }

    /// Reads as many input events as there are and fit.
    pub fn events<'a>(
        &self,
        events: &'a mut [libc::input_event],
    ) -> Option<&'a [libc::input_event]> {
        let to = events.as_mut_ptr().cast();
        // SAFETY: any bytes make valid events, and the size is that of `events`.
        let n = transferred(unsafe { libc::read(self.0, to, size_of_val(events)) })?;
        events.get(..n / size_of::<libc::input_event>())
    }
}

fn map(len: usize, flags: i32, fd: i32) -> Option<&'static mut [u8]> {
    let access = libc::PROT_READ | libc::PROT_WRITE;
    // SAFETY: a new mapping at an address that the kernel picks.
    let start = unsafe { libc::mmap(null_mut(), len, access, flags, fd, 0) };
    if start == libc::MAP_FAILED || start.is_null() {
        return None;
    }
    // SAFETY: `len` fresh bytes that nobody else refers to and nobody unmaps.
    Some(unsafe { slice::from_raw_parts_mut(start.cast(), len) })
}

/// Zeroed memory for the rest of the program's life.
pub fn allocate(len: usize) -> Option<&'static mut [u8]> {
    map(len, libc::MAP_PRIVATE | libc::MAP_ANONYMOUS, -1)
}

/// The beginning of a file, or nothing if it cannot be read.
pub fn read<'a>(path: &CStr, buf: &'a mut [u8]) -> &'a [u8] {
    let n = File::open(path).and_then(|file| file.read(buf));
    buf.get(..n.unwrap_or(0)).unwrap_or_default()
}

/// Replaces a file, so that either the old or the new one survives a power cut.
pub fn replace(path: &CStr, next: &CStr, data: &[u8]) -> bool {
    File::create(next).is_some_and(|file| file.write(data) && file.sync()) && rename(next, path)
}

pub fn exists(path: &CStr) -> bool {
    // SAFETY: the path ends with a zero byte.
    unsafe { libc::access(path.as_ptr(), libc::F_OK) == 0 }
}

pub fn remove(path: &CStr) -> bool {
    // SAFETY: the path ends with a zero byte.
    unsafe { libc::unlink(path.as_ptr()) == 0 }
}

fn rename(from: &CStr, to: &CStr) -> bool {
    // SAFETY: both paths end with a zero byte.
    unsafe { libc::rename(from.as_ptr(), to.as_ptr()) == 0 }
}

/// Makes sure that only root can use this directory.
pub fn private_directory(path: &CStr) -> bool {
    // SAFETY: the path ends with a zero byte.
    unsafe { libc::mkdir(path.as_ptr(), 0o700) };
    // SAFETY: a structure of numbers, for which zero is valid.
    let mut stat: libc::stat = unsafe { zeroed() };
    // SAFETY: the path ends with a zero byte and `stat` is writable.
    let found = unsafe { libc::lstat(path.as_ptr(), &raw mut stat) == 0 };
    found && stat.st_uid == 0 && stat.st_mode & (libc::S_IFMT | 0o777) == libc::S_IFDIR | 0o700
}

/// Mounts a FAT file system that cannot start programs or be written.
pub fn mount_card(device: &CStr, at: &CStr) -> bool {
    let flags = libc::MS_RDONLY | libc::MS_NOSUID | libc::MS_NODEV | libc::MS_NOEXEC;
    let (device, at) = (device.as_ptr(), at.as_ptr());
    // SAFETY: all strings end with a zero byte.
    unsafe { libc::mount(device, at, c"vfat".as_ptr(), flags, null()) == 0 }
}

pub fn unmount(at: &CStr) {
    // SAFETY: the path ends with a zero byte.
    unsafe { libc::umount2(at.as_ptr(), libc::MNT_DETACH) };
}

/// A program that was started.
pub struct Child(i32);

impl Child {
    /// The first argument is the program's path.
    pub fn start<const N: usize>(arguments: [&CStr; N]) -> Option<Self> {
        let mut list = [null(); 8];
        // The last entry stays empty and ends the list.
        let (_, slots) = list.split_last_mut()?;
        for (slot, argument) in slots.get_mut(..N)?.iter_mut().zip(arguments) {
            *slot = argument.as_ptr();
        }
        // SAFETY: one thread, and the child only starts the program or ends.
        let pid = unsafe { libc::fork() };
        if pid == 0 {
            let [program, ..] = list;
            // SAFETY: a list of strings that ends with a null pointer.
            unsafe { libc::execv(program, list.as_ptr()) };
            // SAFETY: always sound.
            unsafe { libc::_exit(127) }
        }
        (pid > 0).then_some(Self(pid))
    }

    fn collect(&self, flags: i32) -> Option<bool> {
        let mut status = 0;
        // SAFETY: `status` is writable.
        let pid = unsafe { libc::waitpid(self.0, &raw mut status, flags) };
        (pid != 0).then_some(pid == self.0 && status == 0)
    }

    /// Whether it succeeded, once it has ended.
    pub fn poll(&self) -> Option<bool> {
        self.collect(libc::WNOHANG)
    }

    /// Waits for the end, however long that takes.
    pub fn succeeds(self) -> bool {
        self.collect(0) == Some(true)
    }
}

fn clock(id: libc::clockid_t) -> u32 {
    // SAFETY: a structure of numbers, for which zero is valid.
    let mut time: libc::timespec = unsafe { zeroed() };
    // SAFETY: `time` is writable.
    unsafe { libc::clock_gettime(id, &raw mut time) };
    u32::try_from(time.tv_sec).unwrap_or(0)
}

/// Seconds since the start.
pub fn uptime() -> u32 {
    clock(libc::CLOCK_MONOTONIC)
}

/// Seconds since 1970.
pub fn unix_time() -> u32 {
    clock(libc::CLOCK_REALTIME)
}

pub fn pause(milliseconds: u32) {
    // SAFETY: takes no pointers.
    unsafe { libc::usleep(milliseconds * 1000) };
}

/// Restarts the display. The rest of the system has nothing to save.
pub fn restart() {
    // SAFETY: takes no pointers.
    unsafe { libc::sync() };
    // SAFETY: takes no pointers.
    unsafe { libc::reboot(libc::RB_AUTOBOOT) };
}

fn print(fd: i32, text: &[u8]) -> bool {
    // SAFETY: the pointer and length belong to `text`.
    let n = unsafe { libc::write(fd, text.as_ptr().cast(), text.len()) };
    transferred(n) == Some(text.len())
}

/// To standard error, where nothing can be done about a failure.
pub fn say(text: &[u8]) {
    print(2, text);
}

/// To standard output.
pub fn output(data: &[u8]) -> bool {
    print(1, data)
}

/// Standard input.
pub fn input(buf: &mut [u8]) -> Option<usize> {
    // SAFETY: the pointer and length belong to `buf`.
    transferred(unsafe { libc::read(0, buf.as_mut_ptr().cast(), buf.len()) })
}

/// The IPv4 address of an interface.
pub fn address(interface: &[u8]) -> Option<[u8; 4]> {
    /// `struct ifreq` with an address.
    #[repr(C)]
    struct Request {
        name: [u8; 16],
        family: u16,
        port: u16,
        address: [u8; 4],
        rest: [u8; 8],
    }
    let mut request = Request {
        name: [0; 16],
        family: 0,
        port: 0,
        address: [0; 4],
        rest: [0; 8],
    };
    request
        .name
        .get_mut(..interface.len())?
        .copy_from_slice(interface);
    // SAFETY: takes no pointers.
    let fd = unsafe { libc::socket(libc::AF_INET, libc::SOCK_DGRAM | libc::SOCK_CLOEXEC, 0) };
    let socket = (fd >= 0).then_some(File(fd))?;
    // SAFETY: `Request` is the structure of this request.
    let found = unsafe { socket.control(libc::SIOCGIFADDR, &mut request) };
    found.then_some(request.address)
}
