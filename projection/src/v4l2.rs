//! Hardware H.264 decoding through the V4L2 stateless request interface, as
//! the cedrus driver implements it.
//!
//! One slice is decoded at a time. The decoded buffers are shared with the
//! display, so no picture is ever copied.
use crate::{
    Result, bad,
    config::View,
    controls,
    controls::Control,
    drm::{Buffer, Display, NV12},
    h264::{Parser, Picture},
    ioctl,
    net::{Map, poll},
    number,
};
use std::{
    fs::{self, File, OpenOptions},
    io::Error,
    os::fd::{AsRawFd, FromRawFd, OwnedFd},
    time::Duration,
};

const H264: u32 = u32::from_le_bytes(*b"S264");

const CAP_MPLANE: u32 = 0x4000;
const CAP_M2M: u32 = 0x8000;
const CAP_DEVICE_CAPS: u32 = 0x8000_0000;

const FLAG_ERROR: u32 = 0x40;
const FLAG_MORE_SLICES: u32 = 0x200;
const FLAG_REQUEST: u32 = 0x80_0000;
const REQUEST_VALUES: u32 = 0x0f01_0000;
const MEMORY_MMAP: u32 = 1;

#[repr(C)]
#[derive(Default)]
struct Capability {
    driver: [u8; 16],
    card: [u8; 32],
    bus_info: [u8; 32],
    version: u32,
    capabilities: u32,
    device_caps: u32,
    reserved: [u32; 3],
}

#[repr(C)]
#[derive(Clone, Copy)]
struct Format {
    kind: u32,
    /// The kernel's union holds pointers, which raises its alignment.
    pixels: Pixels,
}

#[repr(C)]
#[derive(Clone, Copy)]
union Pixels {
    single: [u32; 12],
    /// Width, height, format, field and colour space, then size and pitch of
    /// the first plane.
    multi: [u32; 48],
    raw: [u8; 200],
    align: usize,
}

#[repr(C)]
#[derive(Default)]
struct FormatDescription {
    index: u32,
    kind: u32,
    flags: u32,
    description: [u8; 32],
    format: u32,
    mbus_code: u32,
    reserved: [u32; 3],
}

#[repr(C)]
#[derive(Default)]
struct RequestBuffers {
    count: u32,
    kind: u32,
    memory: u32,
    capabilities: u32,
    flags: u32,
}

#[repr(C)]
struct VideoBuffer {
    index: u32,
    kind: u32,
    used: u32,
    flags: u32,
    field: u32,
    /// 64 bit on every architecture, matching the kernel's current layout.
    seconds: i64,
    micros: i64,
    timecode: [u32; 4],
    sequence: u32,
    memory: u32,
    /// Offset of a single plane buffer, or a pointer to [`VideoPlane`].
    memory_info: usize,
    length: u32,
    reserved: u32,
    request: i32,
}

#[repr(C)]
#[derive(Default)]
struct VideoPlane {
    used: u32,
    length: u32,
    offset: usize,
    data_offset: u32,
    reserved: [u32; 11],
}

#[repr(C)]
#[derive(Default)]
struct ExportBuffer {
    kind: u32,
    index: u32,
    plane: u32,
    flags: u32,
    fd: i32,
    reserved: [u32; 11],
}

#[repr(C, packed)]
struct ExtControl {
    id: u32,
    size: u32,
    reserved: u32,
    value: u64,
}

#[repr(C)]
struct ExtControls {
    which: u32,
    count: u32,
    error: u32,
    request: i32,
    reserved: u32,
    controls: *mut ExtControl,
}

#[repr(C)]
struct MediaInfo {
    driver: [u8; 16],
    rest: [u8; 240],
}

const QUERY_CAPABILITY: u32 = ioctl::read::<Capability>(b'V', 0);
const ENUMERATE_FORMATS: u32 = ioctl::both::<FormatDescription>(b'V', 2);
const SET_FORMAT: u32 = ioctl::both::<Format>(b'V', 5);
const REQUEST_BUFFERS: u32 = ioctl::both::<RequestBuffers>(b'V', 8);
const QUERY_BUFFER: u32 = ioctl::both::<VideoBuffer>(b'V', 9);
const QUEUE: u32 = ioctl::both::<VideoBuffer>(b'V', 15);
const EXPORT: u32 = ioctl::both::<ExportBuffer>(b'V', 16);
const DEQUEUE: u32 = ioctl::both::<VideoBuffer>(b'V', 17);
const STREAM_ON: u32 = ioctl::write::<i32>(b'V', 18);
const SET_CONTROLS: u32 = ioctl::both::<ExtControls>(b'V', 72);

const MEDIA_INFO: u32 = ioctl::both::<MediaInfo>(b'|', 0);
const REQUEST_ALLOC: u32 = ioctl::read::<i32>(b'|', 5);
const REQUEST_QUEUE: u32 = ioctl::none(b'|', 0x80);
const REQUEST_REINIT: u32 = ioctl::none(b'|', 0x81);

/// Issues a request whose pointer fields, if any, refer to live data.
fn request<T>(device: &impl AsRawFd, number: u32, value: &mut T) -> Result<()> {
    // SAFETY: every `number` above is built from the type it takes. Callers
    // keep what pointer fields refer to alive for the call.
    unsafe { ioctl::call(device.as_raw_fd(), number, value) }?;
    Ok(())
}

/// The decoder's video node with its media node, which hands out requests.
pub struct Device {
    video: File,
    media: File,
    multi: bool,
}

impl Device {
    pub fn open() -> Result<Self> {
        for i in 0..16 {
            let path = format!("/dev/video{i}");
            let Ok(video) = OpenOptions::new().read(true).write(true).open(path) else {
                continue;
            };
            let mut info = Capability::default();
            request(&video, QUERY_CAPABILITY, &mut info)?;
            let caps = if info.capabilities & CAP_DEVICE_CAPS != 0 {
                info.device_caps
            } else {
                info.capabilities
            };
            if caps & (CAP_M2M | CAP_MPLANE) == 0 {
                continue;
            }
            let multi = caps & CAP_MPLANE != 0;
            let mut format = FormatDescription {
                kind: Queue::Output.kind(multi),
                ..FormatDescription::default()
            };
            while request(&video, ENUMERATE_FORMATS, &mut format).is_ok() {
                if format.format == H264 {
                    let media = media(&info.driver)?;
                    return Ok(Self {
                        video,
                        media,
                        multi,
                    });
                }
                format.index += 1;
            }
        }
        Err(bad("no stateless H.264 decoder"))
    }

    const fn buffer(&self, queue: Queue, index: usize) -> VideoBuffer {
        VideoBuffer {
            index: number::size(index),
            kind: queue.kind(self.multi),
            used: 0,
            flags: 0,
            field: 1, // progressive
            seconds: 0,
            micros: 0,
            timecode: [0; 4],
            sequence: 0,
            memory: MEMORY_MMAP,
            memory_info: 0,
            length: 0,
            reserved: 0,
            request: 0,
        }
    }

    /// Issues a buffer request in whichever form the driver takes. Returns the
    /// buffer's size, offset and flags.
    fn exchange(
        &self,
        number: u32,
        mut buffer: VideoBuffer,
        used: usize,
    ) -> Result<(usize, usize, u32)> {
        let mut plane = VideoPlane {
            used: number::size(used),
            ..VideoPlane::default()
        };
        if self.multi {
            buffer.memory_info = (&raw mut plane).expose_provenance();
            buffer.length = 1;
            request(&self.video, number, &mut buffer)?;
            // The driver wrote through the exposed pointer in `buffer`.
            return Ok((number::index(plane.length), plane.offset, buffer.flags));
        }
        buffer.used = number::size(used);
        request(&self.video, number, &mut buffer)?;
        Ok((
            number::index(buffer.length),
            buffer.memory_info,
            buffer.flags,
        ))
    }

    /// Sets a queue's format and returns width, height, pitch and size as the
    /// driver adjusted them.
    fn set_format(
        &self,
        queue: Queue,
        pixels: u32,
        size: (u32, u32),
        bytes: u32,
    ) -> Result<[u32; 4]> {
        let mut format = Format {
            kind: queue.kind(self.multi),
            pixels: Pixels { raw: [0; 200] },
        };
        if self.multi {
            let mut p = [0; 48];
            p[0] = size.0;
            p[1] = size.1;
            p[2] = pixels;
            p[3] = 1;
            p[5] = bytes;
            p[45] = 1; // number of planes, a byte
            format.pixels.multi = p;
        } else {
            let mut p = [0; 12];
            p[0] = size.0;
            p[1] = size.1;
            p[2] = pixels;
            p[3] = 1;
            p[5] = bytes;
            format.pixels.single = p;
        }
        request(&self.video, SET_FORMAT, &mut format)?;
        let (width, height, got, pitch, bytes) = if self.multi {
            // SAFETY: plain integers, whichever member the driver filled in.
            let [width, height, got, _, _, bytes, pitch, ..] = unsafe { format.pixels.multi };
            (width, height, got, pitch, bytes)
        } else {
            // SAFETY: as above.
            let [width, height, got, _, pitch, bytes, ..] = unsafe { format.pixels.single };
            (width, height, got, pitch, bytes)
        };
        if got != pixels {
            return Err(bad("the decoder does not support a needed format"));
        }
        Ok([width, height, pitch, bytes])
    }

    fn allocate(&self, queue: Queue, count: usize) -> Result<usize> {
        let mut buffers = RequestBuffers {
            count: number::size(count),
            kind: queue.kind(self.multi),
            memory: MEMORY_MMAP,
            ..RequestBuffers::default()
        };
        request(&self.video, REQUEST_BUFFERS, &mut buffers)
            .map_err(|e| Error::new(e.kind(), format!("no memory for video: {e}")))?;
        Ok(number::index(buffers.count))
    }

    fn start(&self, queue: Queue) -> Result<()> {
        request(
            &self.video,
            STREAM_ON,
            &mut queue.kind(self.multi).cast_signed(),
        )
    }
}

/// V4L2 names the queues from the program's side.
#[derive(Clone, Copy)]
enum Queue {
    /// Slices on their way to the decoder.
    Output,
    /// Decoded pictures.
    Capture,
}

impl Queue {
    const fn kind(self, multi: bool) -> u32 {
        match (self, multi) {
            (Self::Capture, false) => 1,
            (Self::Output, false) => 2,
            (Self::Capture, true) => 9,
            (Self::Output, true) => 10,
        }
    }
}

fn media(driver: &[u8; 16]) -> Result<File> {
    for entry in fs::read_dir("/dev")?.flatten() {
        if !entry.file_name().as_encoded_bytes().starts_with(b"media") {
            continue;
        }
        let Ok(media) = OpenOptions::new().read(true).write(true).open(entry.path()) else {
            continue;
        };
        let mut info = MediaInfo {
            driver: [0; 16],
            rest: [0; 240],
        };
        if request(&media, MEDIA_INFO, &mut info).is_ok() && info.driver == *driver {
            return Ok(media);
        }
    }
    Err(bad("the decoder has no media node"))
}

fn control<T: Control>(value: &mut T) -> ExtControl {
    ExtControl {
        id: T::ID,
        size: number::size(size_of::<T>()),
        reserved: 0,
        value: number::address(&raw mut *value),
    }
}

struct Capture {
    fb: u32,
    /// Identifies the picture it holds, for later references.
    time: Option<u64>,
    /// Owned by the driver until a picture is finished.
    queued: bool,
}

/// Buffers for one picture size.
struct Stream {
    coded: (u32, u32),
    input: Map,
    captures: Vec<Capture>,
    request: OwnedFd,
}

impl Stream {
    fn new(device: &Device, display: &Display, picture: &Picture<'_>) -> Result<Self> {
        let sps = &picture.sps;
        let coded = (
            (u32::from(sps.pic_width_in_mbs_minus1) + 1) * 16,
            (u32::from(sps.pic_height_in_map_units_minus1) + 1) * 16,
        );
        // Half a byte per pixel, many times a key frame's share of 6 Mbit/s.
        let bytes = (coded.0 * coded.1 / 2).max(256 << 10);
        device.set_format(Queue::Output, H264, coded, bytes)?;
        device.allocate(Queue::Output, 1)?;
        // One picture on screen, one being decoded, one about to be replaced.
        let count = usize::from(sps.max_num_ref_frames.max(1)) + 3;
        let [width, height, pitch, _] = device.set_format(Queue::Capture, NV12, coded, 0)?;
        let count = device.allocate(Queue::Capture, count)?;

        let input = device.buffer(Queue::Output, 0);
        let (size, offset, _) = device.exchange(QUERY_BUFFER, input, 0)?;
        let input = Map::new(
            device.video.as_raw_fd(),
            size,
            u64::try_from(offset).map_err(bad)?,
        )?;

        let mut captures = Vec::new();
        for index in 0..count {
            let mut export = ExportBuffer {
                kind: Queue::Capture.kind(device.multi),
                index: number::size(index),
                flags: libc::O_CLOEXEC.cast_unsigned(),
                ..ExportBuffer::default()
            };
            request(&device.video, EXPORT, &mut export)?;
            // SAFETY: a new file descriptor that nothing else owns.
            let dmabuf = unsafe { OwnedFd::from_raw_fd(export.fd) };
            let buffer = Buffer {
                width,
                height,
                pitch,
                chroma: pitch * height,
            };
            captures.push(Capture {
                fb: display.import(dmabuf.as_raw_fd(), &buffer)?,
                time: None,
                queued: false,
            });
        }
        device.start(Queue::Output)?;
        device.start(Queue::Capture)?;
        let mut fd = -1;
        request(&device.media, REQUEST_ALLOC, &mut fd)?;
        Ok(Self {
            coded,
            input,
            captures,
            // SAFETY: a new file descriptor that nothing else owns.
            request: unsafe { OwnedFd::from_raw_fd(fd) },
        })
    }

    /// Decodes all slices into the buffer `target`.
    fn decode(
        &mut self,
        device: &Device,
        picture: &Picture<'_>,
        time: u64,
        target: usize,
    ) -> Result<()> {
        let count = picture.slices.len();
        for (i, slice) in picture.slices.iter().enumerate() {
            let input = self.input.bytes().get_mut(..slice.data.len());
            input
                .ok_or_else(|| bad("video slice too large"))?
                .copy_from_slice(slice.data);

            // The driver also writes the values back, so these must be copies.
            let mut values = (
                picture.sps,
                picture.pps,
                controls::FLAT,
                slice.params,
                picture.decode,
            );
            let mut list = [
                control(&mut values.0),
                control(&mut values.1),
                control(&mut values.2),
                control(&mut values.3),
                control(&mut values.4),
            ];
            let mut set = ExtControls {
                which: REQUEST_VALUES,
                count: number::size(list.len()),
                error: 0,
                request: self.request.as_raw_fd(),
                reserved: 0,
                controls: list.as_mut_ptr(),
            };
            request(&device.video, SET_CONTROLS, &mut set)?;

            let mut input = device.buffer(Queue::Output, 0);
            input.flags = FLAG_REQUEST;
            if i + 1 < count {
                input.flags |= FLAG_MORE_SLICES;
            }
            input.request = self.request.as_raw_fd();
            input.seconds = (time / 1_000_000_000).cast_signed();
            input.micros = (time % 1_000_000_000 / 1000).cast_signed();
            device.exchange(QUEUE, input, slice.data.len())?;
            if i == 0 {
                self.queue(device, target)?;
            }
            request(&self.request, REQUEST_QUEUE, &mut 0)?;
            if !poll(
                self.request.as_raw_fd(),
                libc::POLLPRI,
                Some(Duration::from_millis(500)),
            )? {
                return Err(bad("the video decoder hangs"));
            }
            let input = device.buffer(Queue::Output, 0);
            device.exchange(DEQUEUE, input, 0)?;
            request(&self.request, REQUEST_REINIT, &mut 0)?;
        }
        let output = device.buffer(Queue::Capture, 0);
        let (_, _, flags) = device.exchange(DEQUEUE, output, 0)?;
        let capture = self.captures.get_mut(target);
        let capture = capture.ok_or_else(|| bad("invalid buffer"))?;
        capture.queued = false;
        capture.time = Some(time);
        if flags & FLAG_ERROR != 0 {
            // Later pictures build on this one, so it is shown nevertheless.
            eprintln!("the decoder reports damaged video");
        }
        Ok(())
    }

    fn queue(&mut self, device: &Device, target: usize) -> Result<()> {
        let capture = self.captures.get_mut(target);
        let capture = capture.ok_or_else(|| bad("invalid buffer"))?;
        // After an earlier failure the driver may still have it.
        if !capture.queued {
            device.exchange(QUEUE, device.buffer(Queue::Capture, target), 0)?;
            capture.queued = true;
        }
        Ok(())
    }
}

/// Decodes a stream straight to the display.
pub struct Decoder {
    device: Device,
    view: View,
    parser: Parser,
    stream: Option<Stream>,
    /// Buffer on screen.
    shown: Option<usize>,
    count: u64,
}

impl Decoder {
    pub fn open(view: View) -> Result<Self> {
        Ok(Self {
            device: Device::open()?,
            view,
            parser: Parser::default(),
            stream: None,
            shown: None,
            count: 0,
        })
    }

    /// Decodes one access unit and puts it on the panel if asked.
    pub fn frame(&mut self, display: &mut Display, data: &[u8], show: bool) -> Result<()> {
        self.count += 1;
        // The kernel identifies references by timestamp, in whole microseconds.
        let time = self.count * 1000;
        let Some(picture) = self.parser.parse(data, time)? else {
            return Ok(());
        };
        let coded = (
            (u32::from(picture.sps.pic_width_in_mbs_minus1) + 1) * 16,
            (u32::from(picture.sps.pic_height_in_map_units_minus1) + 1) * 16,
        );
        let needed = usize::from(picture.sps.max_num_ref_frames.max(1)) + 3;
        let fits = |s: &Stream| s.coded == coded && s.captures.len() >= needed;
        if !self.stream.as_ref().is_some_and(fits) {
            self.close(display)?;
            self.stream = Some(Stream::new(&self.device, display, &picture)?);
        }
        let stream = self.stream.as_mut().ok_or_else(|| bad("no stream"))?;

        // The references of this picture must stay, even those that it drops.
        let used = |time| {
            let in_dpb = |d: &controls::DpbEntry| d.flags != 0 && d.reference_ts == time;
            picture.decode.dpb.iter().any(in_dpb)
        };
        let shown = self.shown;
        let target = stream
            .captures
            .iter()
            .enumerate()
            .position(|(i, c)| Some(i) != shown && !c.time.is_some_and(used));
        let target = target.ok_or_else(|| bad("no free video buffer"))?;
        let result = stream.decode(&self.device, &picture, time, target);
        let fb = stream.captures.get(target).map_or(0, |c| c.fb);
        if let Err(e) = result {
            // The driver's queues are in an unknown state. Start over with the
            // next key frame.
            self.parser.reset();
            self.close(display)?;
            return Err(e);
        }
        if show {
            display.show(fb, self.view.crop(picture.size.0, picture.size.1))?;
            self.shown = Some(target);
        }
        Ok(())
    }

    /// The display no longer shows any buffer, and a new stream may follow.
    pub fn stop(&mut self) {
        self.shown = None;
        self.parser.reset();
    }

    fn close(&mut self, display: &mut Display) -> Result<()> {
        if let Some(stream) = self.stream.take() {
            display.hide()?;
            self.shown = None;
            stream.captures.iter().for_each(|c| display.release(c.fb));
            drop(stream);
            // Closing the node is the simplest way to free all its buffers.
            self.device = Device::open()?;
        }
        Ok(())
    }
}

/// For the comparison with the kernel headers in `ioctl`.
#[cfg(test)]
pub const NUMBERS: &[(&str, u32)] = &[
    ("QUERY_CAPABILITY", QUERY_CAPABILITY),
    ("ENUMERATE_FORMATS", ENUMERATE_FORMATS),
    ("SET_FORMAT", SET_FORMAT),
    ("REQUEST_BUFFERS", REQUEST_BUFFERS),
    ("QUERY_BUFFER", QUERY_BUFFER),
    ("QUEUE", QUEUE),
    ("EXPORT", EXPORT),
    ("DEQUEUE", DEQUEUE),
    ("STREAM_ON", STREAM_ON),
    ("SET_CONTROLS", SET_CONTROLS),
    ("MEDIA_INFO", MEDIA_INFO),
    ("REQUEST_ALLOC", REQUEST_ALLOC),
    ("REQUEST_QUEUE", REQUEST_QUEUE),
    ("REQUEST_REINIT", REQUEST_REINIT),
];
