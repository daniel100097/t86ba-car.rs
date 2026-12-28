//! The panel through kernel mode setting: text on the primary plane and
//! decoded pictures on an overlay plane that scales NV12.
use crate::{
    Result, bad,
    font::{self, Page},
    ioctl,
    net::Map,
    number::{address, index, size},
};
use std::{
    fs::{File, OpenOptions},
    os::fd::AsRawFd,
};

#[repr(C)]
#[derive(Clone, Copy, Default)]
struct ModeInfo {
    clock: u32,
    hdisplay: u16,
    hsync: [u16; 4],
    vdisplay: u16,
    vsync: [u16; 4],
    vrefresh: u32,
    flags: u32,
    kind: u32,
    name: [u8; 32],
}

#[repr(C)]
#[derive(Default)]
struct Resources {
    fbs: u64,
    crtcs: u64,
    connectors: u64,
    encoders: u64,
    count_fbs: u32,
    count_crtcs: u32,
    count_connectors: u32,
    count_encoders: u32,
    limits: [u32; 4],
}

#[repr(C)]
#[derive(Default)]
struct Connector {
    encoders: u64,
    modes: u64,
    props: u64,
    prop_values: u64,
    count_modes: u32,
    count_props: u32,
    count_encoders: u32,
    encoder: u32,
    id: u32,
    kind: [u32; 2],
    connection: u32,
    millimetres: [u32; 2],
    subpixel: u32,
    pad: u32,
}

#[repr(C)]
#[derive(Default)]
struct Encoder {
    id: u32,
    kind: u32,
    crtc: u32,
    possible_crtcs: u32,
    possible_clones: u32,
}

#[repr(C)]
#[derive(Default)]
struct Crtc {
    connectors: u64,
    count_connectors: u32,
    id: u32,
    fb: u32,
    x: u32,
    y: u32,
    gamma_size: u32,
    mode_valid: u32,
    mode: ModeInfo,
}

#[repr(C)]
#[derive(Default)]
struct PlaneResources {
    planes: u64,
    count: u32,
}

#[repr(C)]
#[derive(Default)]
struct Plane {
    id: u32,
    crtc: u32,
    fb: u32,
    possible_crtcs: u32,
    gamma_size: u32,
    count_formats: u32,
    formats: u64,
}

#[repr(C)]
#[derive(Default)]
struct SetPlane {
    plane: u32,
    crtc: u32,
    fb: u32,
    flags: u32,
    crtc_x: i32,
    crtc_y: i32,
    crtc_w: u32,
    crtc_h: u32,
    src_x: u32,
    src_y: u32,
    src_h: u32,
    src_w: u32,
}

#[repr(C)]
#[derive(Default)]
struct CreateDumb {
    height: u32,
    width: u32,
    bpp: u32,
    flags: u32,
    handle: u32,
    pitch: u32,
    size: u64,
}

#[repr(C)]
#[derive(Default)]
struct MapDumb {
    handle: u32,
    pad: u32,
    offset: u64,
}

#[repr(C)]
#[derive(Default)]
struct AddFb {
    id: u32,
    width: u32,
    height: u32,
    format: u32,
    flags: u32,
    handles: [u32; 4],
    pitches: [u32; 4],
    offsets: [u32; 4],
    modifiers: [u64; 4],
}

#[repr(C)]
#[derive(Default)]
struct Prime {
    handle: u32,
    flags: u32,
    fd: i32,
}

#[repr(C)]
struct GemClose {
    handle: u32,
    pad: u32,
}

const GEM_CLOSE: u32 = ioctl::write::<GemClose>(b'd', 0x09);
const PRIME_IMPORT: u32 = ioctl::both::<Prime>(b'd', 0x2e);
const GET_RESOURCES: u32 = ioctl::both::<Resources>(b'd', 0xa0);
const SET_CRTC: u32 = ioctl::both::<Crtc>(b'd', 0xa2);
const GET_ENCODER: u32 = ioctl::both::<Encoder>(b'd', 0xa6);
const GET_CONNECTOR: u32 = ioctl::both::<Connector>(b'd', 0xa7);
const REMOVE_FB: u32 = ioctl::both::<u32>(b'd', 0xaf);
const DIRTY_FB: u32 = ioctl::both::<[u32; 6]>(b'd', 0xb1);
const CREATE_DUMB: u32 = ioctl::both::<CreateDumb>(b'd', 0xb2);
const MAP_DUMB: u32 = ioctl::both::<MapDumb>(b'd', 0xb3);
const GET_PLANES: u32 = ioctl::both::<PlaneResources>(b'd', 0xb5);
const GET_PLANE: u32 = ioctl::both::<Plane>(b'd', 0xb6);
const SET_PLANE: u32 = ioctl::both::<SetPlane>(b'd', 0xb7);
const ADD_FB: u32 = ioctl::both::<AddFb>(b'd', 0xb8);

pub const NV12: u32 = u32::from_le_bytes(*b"NV12");
const ARGB: u32 = u32::from_le_bytes(*b"AR24");
const XRGB: u32 = u32::from_le_bytes(*b"XR24");

/// Room for every object a small display driver has.
const MANY: usize = 32;

/// Issues a request whose pointer fields, if any, refer to live buffers of the
/// announced size.
fn request<T>(card: &File, number: u32, value: &mut T) -> Result<()> {
    // SAFETY: every `number` above is built from the type it takes. Callers
    // keep the arrays behind pointer fields alive for the call.
    unsafe { ioctl::call(card.as_raw_fd(), number, value) }?;
    Ok(())
}

/// A framebuffer in the form the overlay plane takes.
pub struct Buffer {
    pub width: u32,
    pub height: u32,
    pub pitch: u32,
    /// Where the interleaved colour plane starts.
    pub chroma: u32,
}

pub struct Display {
    card: File,
    crtc: u32,
    overlay: u32,
    pub size: (u32, u32),
    pitch: usize,
    canvas: Map,
    canvas_fb: u32,
    opaque: bool,
}

impl Display {
    pub fn open() -> Result<Self> {
        let mut error = bad("no display");
        for i in 0..4 {
            let path = format!("/dev/dri/card{i}");
            match OpenOptions::new().read(true).write(true).open(path) {
                Ok(card) => match Self::with(card) {
                    Ok(display) => return Ok(display),
                    Err(e) => error = e,
                },
                Err(_) => break,
            }
        }
        Err(error)
    }

    fn with(card: File) -> Result<Self> {
        let (mut crtcs, mut connectors) = ([0u32; MANY], [0u32; MANY]);
        let mut resources = Resources {
            crtcs: address(crtcs.as_mut_ptr()),
            connectors: address(connectors.as_mut_ptr()),
            count_crtcs: size(MANY),
            count_connectors: size(MANY),
            ..Resources::default()
        };
        request(&card, GET_RESOURCES, &mut resources)?;
        let crtcs = crtcs.get(..index(resources.count_crtcs)).unwrap_or(&[]);
        let connectors = connectors
            .get(..index(resources.count_connectors))
            .unwrap_or(&[]);

        for &id in connectors {
            let mut connector = Connector {
                id,
                ..Connector::default()
            };
            // Only counts at first. The kernel fills in lists that are large
            // enough and leaves others alone.
            request(&card, GET_CONNECTOR, &mut connector)?;
            let mut modes = vec![ModeInfo::default(); index(connector.count_modes)];
            let mut encoders = vec![0u32; index(connector.count_encoders)];
            connector.modes = address(modes.as_mut_ptr());
            connector.encoders = address(encoders.as_mut_ptr());
            connector.count_props = 0;
            request(&card, GET_CONNECTOR, &mut connector)?;
            if connector.connection != 1 || connector.count_modes == 0 {
                continue;
            }
            let mut encoder = Encoder {
                id: encoders.into_iter().find(|&e| e != 0).unwrap_or(0),
                ..Encoder::default()
            };
            request(&card, GET_ENCODER, &mut encoder)?;
            // Keep the pipe the console uses, so the panel does not restart.
            let position = crtcs
                .iter()
                .position(|&c| c == encoder.crtc)
                .unwrap_or_else(|| index(encoder.possible_crtcs.trailing_zeros()));
            let Some(&crtc) = crtcs.get(position) else {
                continue;
            };
            let mode = modes.into_iter().find(|m| m.hdisplay != 0);
            let mode = mode.ok_or_else(|| bad("the panel has no mode"))?;
            return Self::on(card, id, crtc, position, mode);
        }
        Err(bad("no connected panel"))
    }

    fn on(card: File, connector: u32, crtc: u32, position: usize, mode: ModeInfo) -> Result<Self> {
        let overlay = overlay(&card, position)?;
        let size = (u32::from(mode.hdisplay), u32::from(mode.vdisplay));
        let mut dumb = CreateDumb {
            width: size.0,
            height: size.1,
            bpp: 32,
            ..CreateDumb::default()
        };
        request(&card, CREATE_DUMB, &mut dumb)?;
        let mut map = MapDumb {
            handle: dumb.handle,
            ..MapDumb::default()
        };
        request(&card, MAP_DUMB, &mut map)?;
        let mut canvas = Map::new(
            card.as_raw_fd(),
            usize::try_from(dumb.size).map_err(bad)?,
            map.offset,
        )?;
        opaque_black(canvas.bytes());

        // With alpha the overlay shows through, even if it lies underneath.
        let mut fb = AddFb {
            width: size.0,
            height: size.1,
            format: ARGB,
            handles: [dumb.handle, 0, 0, 0],
            pitches: [dumb.pitch, 0, 0, 0],
            ..AddFb::default()
        };
        let connectors = [connector];
        let mut pipe = Crtc {
            connectors: address(connectors.as_ptr()),
            count_connectors: 1,
            id: crtc,
            mode_valid: 1,
            mode,
            ..Crtc::default()
        };
        let mut show = |format| {
            fb.format = format;
            request(&card, ADD_FB, &mut fb)?;
            pipe.fb = fb.id;
            request(&card, SET_CRTC, &mut pipe)
        };
        show(ARGB).or_else(|_| show(XRGB))?;
        Ok(Self {
            crtc,
            overlay,
            size,
            pitch: index(dumb.pitch),
            canvas,
            canvas_fb: fb.id,
            opaque: true,
            card,
        })
    }

    /// Shows a page of text instead of the video.
    pub fn page(&mut self, page: &Page) -> Result<()> {
        self.hide()?;
        let canvas = self.canvas.bytes();
        opaque_black(canvas);
        font::draw(canvas, self.pitch, self.size, page);
        self.opaque = true;
        self.flush();
        Ok(())
    }

    fn flush(&self) {
        // Drivers with a shadow buffer need this, the others refuse it.
        let mut dirty = [self.canvas_fb, 0, 0, 0, 0, 0];
        let _ = request(&self.card, DIRTY_FB, &mut dirty);
    }

    /// Makes a decoder's buffer available to [`Display::show`].
    pub fn import(&self, dmabuf: i32, buffer: &Buffer) -> Result<u32> {
        let mut prime = Prime {
            fd: dmabuf,
            ..Prime::default()
        };
        request(&self.card, PRIME_IMPORT, &mut prime)?;
        let mut fb = AddFb {
            width: buffer.width,
            height: buffer.height,
            format: NV12,
            handles: [prime.handle, prime.handle, 0, 0],
            pitches: [buffer.pitch, buffer.pitch, 0, 0],
            offsets: [0, buffer.chroma, 0, 0],
            ..AddFb::default()
        };
        let result = request(&self.card, ADD_FB, &mut fb);
        // The framebuffer keeps the memory alive.
        let mut close = GemClose {
            handle: prime.handle,
            pad: 0,
        };
        request(&self.card, GEM_CLOSE, &mut close)?;
        result.map(|()| fb.id)
    }

    pub fn release(&self, mut fb: u32) {
        let _ = request(&self.card, REMOVE_FB, &mut fb);
    }

    /// Scales part of a buffer to the whole panel. Returns once the previous
    /// buffer is no longer read, which also limits the rate to the panel's.
    pub fn show(&mut self, fb: u32, (x, y, w, h): (u32, u32, u32, u32)) -> Result<()> {
        let mut plane = SetPlane {
            plane: self.overlay,
            crtc: self.crtc,
            fb,
            crtc_w: self.size.0,
            crtc_h: self.size.1,
            src_x: x << 16,
            src_y: y << 16,
            src_w: w << 16,
            src_h: h << 16,
            ..SetPlane::default()
        };
        request(&self.card, SET_PLANE, &mut plane)?;
        if self.opaque {
            self.canvas.bytes().fill(0);
            self.opaque = false;
            self.flush();
        }
        Ok(())
    }

    pub fn hide(&mut self) -> Result<()> {
        let mut plane = SetPlane {
            plane: self.overlay,
            ..SetPlane::default()
        };
        request(&self.card, SET_PLANE, &mut plane)
    }
}

fn opaque_black(canvas: &mut [u8]) {
    canvas.as_chunks_mut().0.fill([0, 0, 0, 0xff]);
}

/// An overlay plane for NV12. Primary planes are not listed unless a program
/// asks for them.
fn overlay(card: &File, position: usize) -> Result<u32> {
    let mut planes = [0u32; MANY];
    let mut list = PlaneResources {
        planes: address(planes.as_mut_ptr()),
        count: size(MANY),
    };
    request(card, GET_PLANES, &mut list)?;
    for id in planes.into_iter().take(index(list.count)) {
        let mut formats = [0u32; 128];
        let mut plane = Plane {
            id,
            count_formats: size(formats.len()),
            formats: address(formats.as_mut_ptr()),
            ..Plane::default()
        };
        request(card, GET_PLANE, &mut plane)?;
        let formats = formats.iter().take(index(plane.count_formats));
        if plane.possible_crtcs >> position & 1 == 1 && formats.into_iter().any(|&f| f == NV12) {
            return Ok(id);
        }
    }
    Err(bad("no overlay plane that shows NV12"))
}

/// For the comparison with the kernel headers in `ioctl`.
#[cfg(test)]
pub const NUMBERS: &[(&str, u32)] = &[
    ("GEM_CLOSE", GEM_CLOSE),
    ("PRIME_IMPORT", PRIME_IMPORT),
    ("GET_RESOURCES", GET_RESOURCES),
    ("SET_CRTC", SET_CRTC),
    ("GET_ENCODER", GET_ENCODER),
    ("GET_CONNECTOR", GET_CONNECTOR),
    ("REMOVE_FB", REMOVE_FB),
    ("DIRTY_FB", DIRTY_FB),
    ("CREATE_DUMB", CREATE_DUMB),
    ("MAP_DUMB", MAP_DUMB),
    ("GET_PLANES", GET_PLANES),
    ("GET_PLANE", GET_PLANE),
    ("SET_PLANE", SET_PLANE),
    ("ADD_FB", ADD_FB),
];
