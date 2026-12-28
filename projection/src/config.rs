//! /etc/car-projection.conf: `name = value` lines. It holds the Wi-Fi key, so
//! it must not be readable by others and is never taken from the command line.
use crate::{Result, bad};
use std::{fs, os::unix::fs::MetadataExt, path::Path};

pub const PATH: &str = "/etc/car-projection.conf";

/// A sound card by its name, because card numbers depend on the start order.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Pcm {
    pub card: String,
    pub device: u32,
}

impl Pcm {
    /// The first device of a card.
    pub fn card(name: &str) -> Self {
        Self {
            card: name.into(),
            device: 0,
        }
    }
}

/// Has no `Debug`, to keep the key out of messages.
#[derive(Clone)]
#[expect(clippy::struct_excessive_bools, reason = "independent settings")]
pub struct Config {
    /// Access point the phone is sent to. The address and BSSID are read from
    /// `interface` when a phone connects.
    pub ssid: String,
    pub key: String,
    pub interface: String,
    pub port: u16,
    /// PEM file with the head unit's certificate and RSA key.
    pub identity: String,
    /// Bluetooth name, also shown by the phone for this head unit.
    pub name: String,
    pub hci: u16,
    /// 1280x720 instead of 800x480.
    pub hd: bool,
    pub fps60: bool,
    pub dpi: u32,
    /// Everything plays on all of these. Their levels are up to the launcher.
    pub speakers: Vec<Pcm>,
    /// Records speech.
    pub microphone: Option<Pcm>,
    /// Tells the phone that no driving restrictions apply.
    pub parked: bool,
    pub night: bool,
    pub right_hand_drive: bool,
    /// Also look for phones on a USB host port.
    pub usb: bool,
    /// Write the H.264 stream to this file instead of using the display.
    pub dump: Option<String>,
    #[cfg(feature = "mock")]
    pub test_root: Option<String>,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            ssid: String::new(),
            key: String::new(),
            interface: "wlan1".into(),
            port: 5288,
            identity: "/etc/car-projection.pem".into(),
            name: "car.rs".into(),
            hci: 0,
            hd: true,
            fps60: true,
            dpi: 0,
            speakers: vec![Pcm::card("ES8388"), Pcm::card("V831 Audio Codec")],
            microphone: None,
            parked: false,
            night: false,
            right_hand_drive: false,
            usb: false,
            dump: None,
            #[cfg(feature = "mock")]
            test_root: None,
        }
    }
}

impl Config {
    pub fn load(path: &Path) -> Result<Self> {
        let text = private_file(path)?;
        Self::parse(&text)
    }

    pub fn parse(text: &str) -> Result<Self> {
        let mut config = Self::default();
        for (number, line) in text.lines().enumerate() {
            let line = line.trim();
            if line.is_empty() || line.starts_with('#') {
                continue;
            }
            // Name the line, but never quote it: it may hold the key.
            config
                .set(line)
                .ok_or_else(|| bad(format!("invalid line {} in the configuration", number + 1)))?;
        }
        if config.dpi == 0 {
            // About 170 dpi on a 7 inch panel, scaled to the video size.
            config.dpi = if config.hd { 160 } else { 140 };
        }
        Ok(config)
    }

    fn set(&mut self, line: &str) -> Option<()> {
        let (name, value) = line.split_once('=')?;
        let value = value.trim();
        match name.trim() {
            "ssid" => self.ssid = text(value, 1, 32)?,
            "key" => {
                self.key = text(value, 8, 63).filter(|v| v.is_ascii())?;
            }
            "interface" => self.interface = text(value, 1, 15)?,
            "port" => self.port = value.parse().ok().filter(|&p| p != 0)?,
            "identity" => self.identity = text(value, 1, 255)?,
            "name" => self.name = text(value, 1, 64)?,
            "hci" => self.hci = value.parse().ok()?,
            "resolution" => self.hd = choice(value, "800x480", "1280x720")?,
            "fps" => self.fps60 = choice(value, "30", "60")?,
            "dpi" => {
                self.dpi = value.parse().ok().filter(|d| (80..=400).contains(d))?;
            }
            "speaker" => self.speakers = devices(value)?,
            "microphone" => self.microphone = devices(value)?.pop(),
            "parked" => self.parked = choice(value, "no", "yes")?,
            "night" => self.night = choice(value, "no", "yes")?,
            "right_hand_drive" => self.right_hand_drive = choice(value, "no", "yes")?,
            "usb" => self.usb = choice(value, "no", "yes")?,
            "dump" => self.dump = Some(text(value, 1, 255)?),
            #[cfg(feature = "mock")]
            "test_root" => self.test_root = Some(text(value, 1, 255)?),
            _ => return None,
        }
        Some(())
    }
}

fn text(value: &str, min: usize, max: usize) -> Option<String> {
    ((min..=max).contains(&value.len()) && !value.contains('\0')).then(|| value.into())
}

fn choice(value: &str, no: &str, yes: &str) -> Option<bool> {
    (value == yes || value == no).then_some(value == yes)
}

/// `none`, or `CARD` or `CARD,DEVICE` and more of them after a `+`.
fn devices(value: &str) -> Option<Vec<Pcm>> {
    if value == "none" {
        return Some(Vec::new());
    }
    let device = |value: &str| {
        let (card, device) = value.rsplit_once(',').unwrap_or((value, "0"));
        Some(Pcm {
            card: text(card.trim(), 1, 32)?,
            device: device.trim().parse().ok()?,
        })
    };
    value.split('+').map(device).collect()
}

/// Reads a small file that only its owner may access.
pub fn private_file(path: &Path) -> Result<String> {
    let name = path.display();
    let meta = fs::metadata(path)
        .map_err(|e| std::io::Error::new(e.kind(), format!("cannot open {name}: {e}")))?;
    if meta.mode() & 0o077 != 0 {
        return Err(bad(format!("{name} must have mode 600")));
    }
    if meta.len() > 64 << 10 {
        return Err(bad(format!("{name} is too large")));
    }
    fs::read_to_string(path)
}

/// Where the phone's picture sits in the video frame. The phone keeps the
/// margins empty, so the rest fills the panel without distortion.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct View {
    pub width: u32,
    pub height: u32,
    pub margin_x: u32,
    pub margin_y: u32,
}

impl View {
    pub const fn new(hd: bool, panel: (u32, u32)) -> Self {
        let (width, height) = if hd { (1280, 720) } else { (800, 480) };
        // A smaller panel gets a part of its own size, pixel for pixel.
        if panel.0 <= width && panel.1 <= height && (width - panel.0).is_multiple_of(4) {
            return Self {
                width,
                height,
                margin_x: width - panel.0,
                margin_y: height - panel.1,
            };
        }
        let (mut margin_x, mut margin_y) = (0, 0);
        // Multiples of 4, so half a margin is an even offset, as NV12 needs.
        if width * panel.1 > height * panel.0 {
            margin_x = width - (height * panel.0 / panel.1) / 4 * 4;
        } else {
            margin_y = height - (width * panel.1 / panel.0) / 4 * 4;
        }
        Self {
            width,
            height,
            margin_x,
            margin_y,
        }
    }

    /// The part of the frame the phone draws, and the size of its touchscreen.
    pub const fn visible(&self) -> (u32, u32) {
        (self.width - self.margin_x, self.height - self.margin_y)
    }

    /// Source rectangle (x, y, width, height) for a decoded picture. A picture
    /// with unexpected dimensions is shown whole.
    pub fn crop(&self, width: u32, height: u32) -> (u32, u32, u32, u32) {
        if (width, height) == (self.width, self.height) {
            let (w, h) = self.visible();
            (self.margin_x / 2, self.margin_y / 2, w, h)
        } else {
            (0, 0, width, height)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_and_validates() {
        let text = "# comment\n ssid = Car = 1\nkey=correct horse\nresolution = 1280x720\n\
                    speaker = V831 Audio Codec + ES8388, 2\nmicrophone=ES8388,1\nparked = yes\n";
        let config = Config::parse(text).unwrap();
        assert_eq!(config.ssid, "Car = 1");
        assert_eq!(config.key, "correct horse");
        assert_eq!((config.hd, config.dpi), (true, 160));
        let pcm = |device| Pcm {
            card: "ES8388".into(),
            device,
        };
        assert_eq!(config.speakers, [Pcm::card("V831 Audio Codec"), pcm(2)]);
        assert_eq!(config.microphone, Some(pcm(1)));
        assert_eq!(Config::parse("speaker=none").unwrap().speakers, []);
        assert!(config.parked);
        // Nothing claims to be parked unless the file says so.
        assert!(!Config::parse("").unwrap().parked);
        for wrong in [
            "key=short",
            "parked=1",
            "fps=50",
            "what=1",
            "ssid",
            "port=0",
            "speaker=ES8388+",
        ] {
            let error = Config::parse(wrong).err().unwrap().to_string();
            assert_eq!(error, "invalid line 1 in the configuration");
        }
        #[cfg(not(feature = "mock"))]
        assert!(Config::parse("test_root=/tmp/root.pem").is_err());
    }

    #[test]
    fn the_example_shows_the_defaults() {
        let example = include_str!("../car-projection.conf.example");
        // Prose starts with "# ", settings with "#" alone.
        let all: Vec<_> = example
            .lines()
            .filter(|line| !line.starts_with("# "))
            .map(|line| line.trim_start_matches('#'))
            .collect();
        let all = Config::parse(&all.join("\n")).unwrap();
        let short = Config::parse(example).unwrap();
        assert_eq!(
            (all.ssid.as_str(), all.interface.as_str()),
            ("car", "wlan1")
        );
        assert_eq!(
            (all.hd, all.fps60, all.dpi),
            (short.hd, short.fps60, short.dpi)
        );
        assert_eq!((all.port, &all.name), (short.port, &short.name));
        assert_eq!(
            (all.identity, all.speakers),
            (short.identity, short.speakers)
        );
        assert_eq!(all.microphone, short.microphone);
        assert_eq!((all.parked, all.night, all.usb), (false, false, false));
    }

    #[test]
    fn views_match_the_panel_shape() {
        let sd = View::new(false, (1024, 600));
        assert_eq!(
            (sd.margin_x, sd.margin_y, sd.visible()),
            (0, 12, (800, 468))
        );
        assert_eq!(sd.crop(800, 480), (0, 6, 800, 468));
        let hd = View::new(true, (1024, 600));
        assert_eq!(
            (hd.margin_x, hd.margin_y, hd.visible()),
            (256, 120, (1024, 600))
        );
        assert_eq!(hd.crop(1280, 720), (128, 60, 1024, 600));
        assert_eq!(hd.crop(640, 480), (0, 0, 640, 480));
    }
}
