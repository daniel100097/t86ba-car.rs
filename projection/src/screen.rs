//! What the receiver draws on: the panel with the hardware decoder, or a file
//! for tests on machines without either.
use crate::{Result, config::View, drm::Display, font::Page, number, v4l2::Decoder};
use std::{
    fs::File,
    io::Write,
    sync::mpsc::Receiver,
    time::{Duration, Instant},
};

pub trait Screen {
    /// Panel size in pixels.
    fn size(&self) -> (u32, u32);
    /// Shows text instead of the video.
    fn page(&mut self, page: &Page) -> Result<()>;
    /// Decodes one H.264 access unit in Annex B form, and shows it unless a
    /// newer one is already waiting.
    fn video(&mut self, view: View, data: &[u8], show: bool) -> Result<()>;
}

pub struct Panel {
    display: Display,
    decoder: Option<Decoder>,
}

impl Panel {
    pub fn open() -> Result<Self> {
        Ok(Self {
            display: Display::open()?,
            decoder: None,
        })
    }
}

impl Screen for Panel {
    fn size(&self) -> (u32, u32) {
        self.display.size
    }

    fn page(&mut self, page: &Page) -> Result<()> {
        self.display.page(page)?;
        if let Some(decoder) = &mut self.decoder {
            decoder.stop();
        }
        Ok(())
    }

    fn video(&mut self, view: View, data: &[u8], show: bool) -> Result<()> {
        let decoder = match &mut self.decoder {
            Some(decoder) => decoder,
            none => none.insert(Decoder::open(view)?),
        };
        decoder.frame(&mut self.display, data, show)
    }
}

/// Writes the received stream to a file that video players understand.
pub struct Dump(File);

impl Dump {
    pub fn create(path: &str) -> Result<Self> {
        File::create(path).map(Self)
    }
}

impl Screen for Dump {
    fn size(&self) -> (u32, u32) {
        (1024, 600)
    }

    fn page(&mut self, page: &Page) -> Result<()> {
        eprintln!("screen: {} {:?}", page.lines.join(" / "), page.buttons);
        Ok(())
    }

    fn video(&mut self, _: View, data: &[u8], _: bool) -> Result<()> {
        self.0.write_all(data)
    }
}

pub enum Command {
    Page(Page),
    Video(Vec<u8>),
}

/// Logged every ten seconds, to tell a slow radio from a slow decoder.
#[derive(Default)]
struct Statistics {
    start: Option<Instant>,
    last: Option<Instant>,
    frames: u32,
    skipped: u32,
    bytes: u128,
    busy: Duration,
    slowest: Duration,
    gap: Duration,
}

impl Statistics {
    fn add(&mut self, bytes: usize, shown: bool, busy: Duration) {
        let now = Instant::now();
        let start = *self.start.get_or_insert(now);
        if let Some(last) = self.last.replace(now) {
            self.gap = self.gap.max(now - last);
        }
        self.frames += 1;
        self.skipped += u32::from(!shown);
        self.bytes += u128::from(number::size(bytes));
        self.busy += busy;
        self.slowest = self.slowest.max(busy);
        let time = now - start;
        if time >= Duration::from_secs(10) {
            eprintln!(
                "video: {:.1} fps, {} skipped, {} kbit/s, {} ms each, at most {} ms, longest gap {} ms",
                number::rounded(self.frames) / time.as_secs_f32(),
                self.skipped,
                self.bytes.saturating_mul(8) / time.as_millis(),
                self.busy.as_millis() / u128::from(self.frames),
                self.slowest.as_millis(),
                self.gap.as_millis(),
            );
            *self = Self {
                last: self.last,
                ..Self::default()
            };
        }
    }
}

/// Draws until `commands` closes. `done` runs after every access unit and gets
/// an error message once the video cannot be shown at all.
pub fn draw(
    screen: &mut dyn Screen,
    view: View,
    commands: &Receiver<Command>,
    mut done: impl FnMut(Option<String>),
) {
    let mut failures = 0;
    let mut pending = None;
    let mut statistics = Statistics::default();
    while let Some(command) = pending.take().or_else(|| commands.recv().ok()) {
        match command {
            Command::Page(page) => {
                if let Err(e) = screen.page(&page) {
                    eprintln!("display: {e}");
                }
            }
            Command::Video(data) => {
                // Every picture has to be decoded, but waiting for the panel
                // with an old one would only add delay.
                pending = commands.try_recv().ok();
                let show = !matches!(pending, Some(Command::Video(_)));
                let start = Instant::now();
                let result = screen.video(view, &data, show);
                statistics.add(data.len(), show, start.elapsed());
                // Single failures heal with the next key frame.
                failures = if result.is_ok() { 0 } else { failures + 1 };
                let mut fatal = None;
                if let Err(e) = result {
                    if failures <= 3 {
                        eprintln!("video: {e}");
                    }
                    if failures == 60 {
                        fatal = Some(e.to_string());
                    }
                }
                done(fatal);
            }
        }
    }
}
