//! The panel, the touchscreen and the main loop on the display.
use crate::{
    backend::{Backend, MAIN, RADIO, SPEAKER, mixer},
    clock::Clock,
    draw::{H, W},
    input::{self, Event, Touch},
    os::{self, File},
    pixel::Format,
    release::Release,
    text::Line,
    ui::{Action, Page, Ui},
    update,
};
use core::{ffi::CStr, mem::zeroed};

#[panic_handler]
fn panic(_: &core::panic::PanicInfo<'_>) -> ! {
    // SAFETY: always sound. The supervisor starts the interface again.
    unsafe { libc::_exit(1) }
}

/// `struct fb_var_screeninfo`
#[repr(C)]
#[derive(Default)]
struct Mode {
    width: u32,
    height: u32,
    virtual_width: u32,
    virtual_height: u32,
    left: u32,
    top: u32,
    bits: u32,
    grayscale: u32,
    /// Offset, length and direction of red, green, blue and transparency.
    colours: [[u32; 3]; 4],
    rest: [u32; 20],
}

/// `struct fb_fix_screeninfo` on 32 bit systems
#[repr(C)]
#[derive(Default)]
struct Memory {
    id: [u8; 16],
    start: u32,
    length: u32,
    kind: u32,
    kind_aux: u32,
    visual: u32,
    steps: [u16; 3],
    stride: u32,
    rest: [u32; 5],
}
const _: () = assert!(size_of::<Mode>() == 160 && size_of::<Memory>() == 68);

const GET_MODE: u32 = 0x4600;
const GET_MEMORY: u32 = 0x4602;
const PAN: u32 = 0x4606;
const BLANK: u32 = 0x4611;

struct Panel {
    file: File,
    mode: Mode,
    format: Format,
    /// From the first visible pixel on.
    memory: &'static mut [u8],
    stride: usize,
}

impl Panel {
    /// Keeps the mode and offsets of the kernel.
    fn open() -> Option<Self> {
        let file = File::open_for_both(c"/dev/fb0")?;
        let (mut mode, mut memory) = (Mode::default(), Memory::default());
        // SAFETY: `Mode` is the structure of this request.
        unsafe { file.control(GET_MODE, &mut mode) }.then_some(())?;
        // SAFETY: `Memory` is the structure of this request.
        unsafe { file.control(GET_MEMORY, &mut memory) }.then_some(())?;
        let size = |v: u32| usize::try_from(v).ok();
        if (size(mode.width)?, size(mode.height)?) != (W, H) {
            return None;
        }
        let format = Format::new(mode.bits, mode.colours)?;
        let stride = size(memory.stride)?;
        let left = size(mode.left)?.checked_mul(format.bytes)?;
        let start = size(mode.top)?.checked_mul(stride)?.checked_add(left)?;
        if stride < W * format.bytes {
            return None;
        }
        let memory = file.map(size(memory.length)?)?.get_mut(start..)?;
        // SAFETY: this request takes a number, 0 turns the panel on.
        unsafe { file.command(BLANK, 0) };
        Some(Self {
            file,
            mode,
            format,
            memory,
            stride,
        })
    }

    fn show(&mut self, frame: &[u32]) {
        let bytes = self.format.bytes;
        let rows = self.memory.chunks_mut(self.stride);
        for (to, from) in rows.zip(frame.as_chunks::<W>().0) {
            for (to, &rgb) in to.chunks_exact_mut(bytes).zip(from) {
                for (to, from) in to.iter_mut().zip(self.format.pack(rgb).to_le_bytes()) {
                    *to = from;
                }
            }
        }
        // Some drivers only show the picture on this request.
        // SAFETY: `Mode` is the structure of this request.
        unsafe { self.file.control(PAN, &mut self.mode) };
    }
}

// The kernel's timestamps have two 32 bit words, even with a 64 bit time_t.
const _: () = assert!(size_of::<libc::input_event>() == 16);

struct Input {
    file: File,
    x: (i32, i32),
    y: (i32, i32),
    touch: Touch,
}

/// The range of an axis.
fn range(file: &File, axis: u16) -> Option<(i32, i32)> {
    // struct input_absinfo: value, minimum, maximum and more
    let mut info = [0i32; 6];
    // SAFETY: the array is laid out like the structure of this request.
    let found = unsafe { file.control(0x8018_4540 + u32::from(axis), &mut info) };
    let [_, min, max, ..] = info;
    // Accelerometers and joysticks have signed axes.
    (found && (0..max).contains(&min) && max <= 65536).then_some((min, max))
}

impl Input {
    fn open() -> Option<Self> {
        (0..16).find_map(|number| {
            let mut path = Line::default();
            path.add(b"/dev/input/event").number(number).add(b"\0");
            let file = File::open(CStr::from_bytes_with_nul(path.bytes()).ok()?)?;
            let axes = [(input::MT_X, input::MT_Y), (input::ABS_X, input::ABS_Y)];
            let (x, y) = axes
                .into_iter()
                .find_map(|(x, y)| Some((range(&file, x)?, range(&file, y)?)))?;
            Some(Self {
                file,
                x,
                y,
                touch: Touch::default(),
            })
        })
    }

    fn feed(&mut self, event: &libc::input_event) -> Option<Event> {
        let value = match (event.type_, event.code) {
            (input::ABS, input::MT_X | input::ABS_X) => input::scale(event.value, self.x, 1024),
            (input::ABS, input::MT_Y | input::ABS_Y) => input::scale(event.value, self.y, 600),
            _ => event.value,
        };
        self.touch.feed(event.type_, event.code, value)
    }
}

const fn no_events() -> [libc::input_event; 32] {
    // SAFETY: a structure of numbers, for which zero is valid.
    unsafe { zeroed() }
}

/// Looks for a build on the SD card.
fn card_present() -> bool {
    let (directory, build) = (c"/tmp/car-sd", c"/tmp/car-sd/car-rs");
    if os::exists(build) {
        return true;
    }
    os::private_directory(directory);
    os::unmount(directory);
    // With and without partitions.
    let devices = [c"/dev/mmcblk0p1", c"/dev/mmcblk0"];
    let found = devices.into_iter().filter(|d| os::exists(d));
    found.into_iter().any(|d| os::mount_card(d, directory)) && os::exists(build)
}

/// Tells init to run the build on the SD card.
const RUN_CARD: i32 = 42;

struct Launcher {
    ui: Ui,
    backend: Backend,
}

impl Launcher {
    fn act(&mut self, action: Action, now: u32) -> Option<i32> {
        let Self { ui, backend } = self;
        match action {
            Action::Wifi(job) => backend.start(ui, job),
            Action::Sound => backend.sound(ui, now),
            Action::Language => Backend::language(ui),
            Action::Chime(output) => backend.chime(ui, output),
            Action::Light => backend.brightness(ui, now),
            Action::TogglePhone => Backend::toggle(ui),
            Action::Search => backend.update(ui, now, false),
            Action::Install => backend.update(ui, now, true),
            Action::RunCard => {
                backend.release(ui);
                return Some(RUN_CARD);
            }
            Action::Restart => {
                backend.release(ui);
                os::restart();
            }
        }
        None
    }
}

/// Runs until a device fails, or the build of an SD card should.
fn run(frame: &mut [u32]) -> Option<i32> {
    let mut panel = Panel::open()?;
    let mut launcher = Launcher {
        ui: Ui::default(),
        backend: Backend::default(),
    };
    launcher.backend.init(&mut launcher.ui);
    launcher.ui.clock = Clock::new(os::unix_time());
    launcher.ui.paint(frame);
    panel.show(frame);
    // The touchscreen may take a moment. Without one, init tries again.
    let mut input = (0..100).find_map(|_| {
        Input::open().or_else(|| {
            os::pause(100);
            None
        })
    })?;

    let mut events = no_events();
    let mut last = os::uptime();
    loop {
        let touched = input.file.wait()?;
        let now = os::uptime();
        let mut dirty = launcher.backend.poll(&mut launcher.ui);
        let second = last != now;
        last = now;
        if second {
            dirty |= launcher.backend.second(&mut launcher.ui, now);
            let clock = Clock::new(os::unix_time());
            dirty |= launcher.ui.clock != clock && launcher.ui.page == Page::Home;
            launcher.ui.clock = clock;
        }
        if touched {
            for event in input.file.events(&mut events)? {
                let action = match input.feed(event) {
                    None => continue,
                    Some(Event::Tap(x, y)) => {
                        dirty = true;
                        launcher.ui.tap(x, y)
                    }
                    Some(Event::Drag(from, to)) => {
                        launcher.ui.point = Some(to);
                        let action = launcher.ui.drag(from, to);
                        dirty |= action.is_some() || launcher.ui.page == Page::Touch;
                        action
                    }
                };
                if let Some(action) = action
                    && let Some(code) = launcher.act(action, now)
                {
                    return Some(code);
                }
            }
        }
        let ui = &mut launcher.ui;
        if ui.page == Page::Card && (second || dirty) {
            let card = card_present();
            dirty |= card != ui.found.card;
            ui.found.card = card;
        }
        let busy = ui.wifi.busy
            || ui.wifi.edit.is_some()
            || ui.chime.is_some()
            || matches!(ui.release, Release::Installing(_));
        if ui.phone.launch(busy) {
            launcher.backend.project(ui);
            // Forget what was meant for Android Auto.
            while input.file.wait()? && !input.file.events(&mut events)?.is_empty() {}
            input.touch = Touch::default();
            dirty = true;
        }
        if dirty {
            launcher.ui.paint(frame);
            panel.show(frame);
        }
    }
}

/// Prints the levels and the address, for scripts.
fn check() -> i32 {
    let mut ui = Ui::default();
    Backend::refresh(&mut ui);
    let mut text = Line::default();
    text.add(b"mixer:");
    for control in [MAIN, RADIO, SPEAKER] {
        text.add(b" ");
        match mixer(&control, None) {
            Some(level) => text.two(level.into()),
            None => text.add(b"--"),
        };
    }
    text.add(b"   wlan0: ");
    text.add(ui.wifi.ip.as_ref().map_or(b"offline", |ip| ip.bytes()));
    text.add(b"\n");
    i32::from(!os::output(text.bytes()))
}

/// Writes the start page as raw pixels.
fn picture(frame: &mut [u32]) -> i32 {
    Ui::default().paint(frame);
    let written = frame.chunks(1024).all(|part| {
        let mut bytes = [0; 4096];
        for (to, from) in bytes.as_chunks_mut().0.iter_mut().zip(part) {
            *to = from.to_ne_bytes();
        }
        os::output(&bytes)
    });
    i32::from(!written)
}

/// # Safety
/// Only the C library calls this, once and with the program's arguments.
#[unsafe(no_mangle)]
unsafe extern "C" fn main(count: i32, arguments: *const *const libc::c_char) -> i32 {
    /// Too large for the stack.
    static mut FRAME: [u32; W * H] = [0; W * H];
    let frame = &raw mut FRAME;
    // SAFETY: `main` runs once, so this is the only reference.
    let frame = unsafe { &mut *frame };
    let argument = |i: i32| {
        if i >= count {
            return None;
        }
        let entry = arguments.wrapping_offset(isize::try_from(i).ok()?);
        // SAFETY: there are `count` entries.
        let text = unsafe { *entry };
        // SAFETY: every entry is a string that lives as long as the program.
        Some(unsafe { CStr::from_ptr(text) })
    };
    let first = argument(1).map(CStr::to_bytes);
    let second = argument(2).map(CStr::to_bytes);
    match (first, second) {
        (None, _) => run(frame).unwrap_or(1),
        (Some(b"--check"), None) => check(),
        (Some(b"--frame"), None) => picture(frame),
        (Some(b"--update"), None) => update::report(update::install(None)),
        (Some(b"--update"), Some(b"a")) => update::report(update::install(Some(0))),
        (Some(b"--update"), Some(b"b")) => update::report(update::install(Some(1))),
        (Some(b"--healthy"), None) => update::report(update::healthy()),
        (Some(b"--unhealthy"), None) => update::report(update::unhealthy()),
        _ => {
            os::say(b"unknown option\n");
            2
        }
    }
}
