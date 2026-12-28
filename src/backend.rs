//! What the pages show and set on the display. Slow work runs in programs of
//! its own, so that touch always answers.
use crate::os::{self, Child, File};
use crate::phone::{Phone, Receiver};
use crate::text::{Line, Name};
use crate::ui::{OUTPUTS, Output, Ui};
use crate::wifi::{Job, saved_name};
use core::ffi::CStr;

const VOLUME: &CStr = c"/etc/car-volume";
const BRIGHTNESS: &CStr = c"/etc/car-brightness";
const PHONE: &CStr = c"/etc/car-phone";
const PROFILE: &CStr = c"/etc/car-wifi.conf";
const DIRECTORY: &CStr = c"/tmp/car-net";
const BACKLIGHT: &CStr = c"/sys/class/backlight/backlight/brightness";
const PROJECTION: &CStr = c"/usr/bin/car-projection";

/// Runs one [`Job`], see deploy/wifi.sh.
const SCRIPT: &CStr = {
    let text = concat!(include_str!("../deploy/wifi.sh"), "\0");
    match CStr::from_bytes_with_nul(text.as_bytes()) {
        Ok(script) => script,
        Err(_) => c"exit 1",
    }
};

/// Structures of uapi/sound/asound.h on 32 bit ARM.
mod alsa {
    #[repr(C)]
    #[derive(Clone, Copy)]
    pub struct Id {
        /// Zero finds the control by its name.
        pub number: u32,
        pub interface: u32,
        pub device: u32,
        pub subdevice: u32,
        pub name: [u8; 44],
        pub index: u32,
    }

    #[repr(C)]
    pub struct Info {
        pub id: Id,
        pub kind: u32,
        pub access: u32,
        pub count: u32,
        pub owner: i32,
        pub min: u32,
        pub max: u32,
        pub step: u32,
        pub rest: [u8; 180],
    }

    #[repr(C, align(8))]
    pub struct Value {
        pub id: Id,
        pub indirect: u32,
        /// In front of a union of numbers up to 64 bit.
        pub padding: u32,
        pub levels: [u32; 128],
        pub rest: [u8; 128],
    }

    pub const MIXER: u32 = 2;
    pub const INTEGER: u32 = 2;
    pub const INFO: u32 = 0xc110_5511;
    pub const READ: u32 = 0xc2c8_5512;
    pub const WRITE: u32 = 0xc2c8_5513;
    /// The numbers contain the sizes.
    const _: () = assert!(size_of::<Info>() == 0x110 && size_of::<Value>() == 0x2c8);
}

/// Reads an output's level, after setting it if there is a new one.
pub fn volume(output: &Output, new: Option<u8>) -> Option<u8> {
    let mut id = alsa::Id {
        number: 0,
        interface: alsa::MIXER,
        device: 0,
        subdevice: 0,
        name: [0; 44],
        index: 0,
    };
    let name = id.name.get_mut(..output.control.len())?;
    name.copy_from_slice(output.control);
    // The order of the cards depends on which one starts first.
    let cards = [
        c"/dev/snd/controlC0",
        c"/dev/snd/controlC1",
        c"/dev/snd/controlC2",
    ];
    let card = cards
        .into_iter()
        .filter_map(File::open_for_both)
        .find(|card| {
            let mut info = alsa::Info {
                id,
                kind: 0,
                access: 0,
                count: 0,
                owner: 0,
                min: 0,
                max: 0,
                step: 0,
                rest: [0; 180],
            };
            // SAFETY: `Info` is the structure of this request.
            let found = unsafe { card.control(alsa::INFO, &mut info) };
            let expected = (alsa::INTEGER, output.channels, 0, u32::from(output.max));
            found && (info.kind, info.count, info.min, info.max) == expected
        })?;
    let mut value = alsa::Value {
        id,
        indirect: 0,
        padding: 0,
        levels: [new.unwrap_or(0).min(output.max).into(); 128],
        rest: [0; 128],
    };
    // SAFETY: `Value` is the structure of this request.
    if new.is_some() && !unsafe { card.control(alsa::WRITE, &mut value) } {
        return None;
    }
    // SAFETY: `Value` is the structure of this request.
    if !unsafe { card.control(alsa::READ, &mut value) } {
        return None;
    }
    let [level, ..] = value.levels;
    u8::try_from(level).ok().filter(|&n| n <= output.max)
}

/// The address of the Wi-Fi client while it is connected.
fn address() -> Option<Name> {
    let mut state = [0; 16];
    if os::read(c"/sys/class/net/wlan0/operstate", &mut state).trim_ascii() != b"up" {
        return None;
    }
    let [first, rest @ ..] = os::address(b"wlan0")?;
    let mut text = Line::default();
    text.number(first.into());
    for part in rest {
        text.add(b".").number(part.into());
    }
    Name::new(text.bytes())
}

/// Hands the typed password to the script.
fn request(ui: &Ui) -> bool {
    let profile = ui.wifi.edit.and_then(|name| ui.wifi.password.profile(name));
    let Some(profile) = profile else {
        return false;
    };
    let file = File::create(c"/tmp/car-net/request");
    file.is_some_and(|file| file.write(profile.bytes()))
}

fn start(job: Job) -> Option<Child> {
    let argument = match job {
        Job::Scan => c"scan",
        Job::OpenSsh => c"lan-start",
        Job::CloseSsh => c"lan-stop",
        Job::Join => c"save",
        Job::Reconnect => c"boot",
        Job::Disconnect => c"stop",
    };
    Child::start([c"/bin/sh", c"-c", SCRIPT, c"car-wifi", argument])
}

/// The backlight's value for a level from 1 to 10. Eyes notice small steps more
/// in the dark. Even the lowest one stays readable.
fn backlight(level: u8) -> u32 {
    let level = u32::from(level.clamp(1, 10));
    26 + level * level * 229 / 100
}

#[derive(Default)]
pub struct Backend {
    job: Option<(Child, Job)>,
    /// Asks the Bluetooth daemon for phones.
    question: Option<Child>,
    chime: Option<Child>,
    /// Seconds until the saved network is joined.
    reconnect: Option<u8>,
    /// Levels changed, and when that was.
    unsaved: Option<u32>,
}

impl Backend {
    pub fn init(&mut self, ui: &mut Ui) {
        let mut saved = [0; 4];
        let saved = os::read(VOLUME, &mut saved);
        for (i, (level, output)) in ui.volume.iter_mut().zip(&OUTPUTS).enumerate() {
            // The sound cards forget their levels without power.
            let known = saved.get(i).filter(|&&n| n <= output.max);
            *level = volume(output, Some(*known.unwrap_or(&output.preset)));
        }
        if os::exists(BACKLIGHT) {
            let mut saved = [0; 1];
            let saved = os::read(BRIGHTNESS, &mut saved).first().copied();
            ui.brightness = Some(saved.filter(|n| (1..=10).contains(n)).unwrap_or(9));
            Self::light(ui);
        }
        let mut text = [0; 32];
        ui.version = Name::new(os::read(c"/usr/lib/car/version", &mut text).trim_ascii());
        ui.phone.selected = Phone::address(os::read(PHONE, &mut [0; 18]));
        Self::refresh(ui);
        // One radio: when a phone may start Android Auto by itself, it goes
        // first, and the home network follows if none shows up.
        let phone = ui.phone.receiver == Receiver::Ready && ui.phone.selected.is_some();
        self.reconnect = Some(if phone { 20 } else { 0 });
    }

    /// Work that is due every second. Tells whether something changed.
    pub fn second(&mut self, ui: &mut Ui, now: u32) -> bool {
        self.network(ui);
        if self
            .unsaved
            .is_some_and(|since| now.wrapping_sub(since) >= 2)
        {
            self.save(ui);
        }
        // Both have to run.
        Self::refresh(ui) | self.phones(ui, now)
    }

    /// Joins the saved network once its time has come.
    fn network(&mut self, ui: &mut Ui) {
        self.reconnect = match self.reconnect {
            Some(0) => {
                if ui.wifi.saved.is_some() && ui.wifi.ip.is_none() {
                    self.start(ui, Job::Reconnect);
                }
                None
            }
            // Keep out of the way while someone types or a job runs.
            Some(n) if ui.wifi.busy || ui.wifi.edit.is_some() => Some(n),
            Some(n) => Some(n - 1),
            None => None,
        };
    }

    /// Asks the Bluetooth daemon which phones are ready.
    fn phones(&mut self, ui: &mut Ui, now: u32) -> bool {
        if ui.phone.receiver != Receiver::Ready {
            return false;
        }
        if let Some(question) = &self.question {
            let Some(success) = question.poll() else {
                return false;
            };
            self.question = None;
            if success {
                let before = ui.phone.connected;
                let mut list = [0; 1024];
                ui.phone
                    .snapshot(os::read(c"/tmp/car-net/phones", &mut list));
                return ui.phone.connected != before;
            }
        }
        // Automatic start should not wait for a leisurely check.
        let hurry = ui.phone.selected.is_some() && ui.phone.connected.is_none();
        if (hurry || now.is_multiple_of(3)) && os::private_directory(DIRECTORY) {
            let ask = c"exec /usr/bin/car-projection phones > /tmp/car-net/phones";
            self.question = Child::start([c"/bin/sh", c"-c", ask]);
        }
        false
    }

    pub fn volume(&mut self, ui: &mut Ui, output: usize, now: u32) {
        if let (Some(level), Some(output)) = (ui.volume.get_mut(output), OUTPUTS.get(output)) {
            *level = volume(output, *level);
            self.unsaved = Some(now);
        }
    }

    pub fn brightness(&mut self, ui: &Ui, now: u32) {
        Self::light(ui);
        self.unsaved = Some(now);
    }

    fn light(ui: &Ui) {
        let Some(level) = ui.brightness else { return };
        let mut text = Line::default();
        text.number(backlight(if ui.night { 1 } else { level }));
        if let Some(file) = File::open_for_both(BACKLIGHT) {
            file.write(text.bytes());
        }
    }

    /// Writes changed levels. Later than each change, to spare the flash.
    fn save(&mut self, ui: &Ui) {
        self.unsaved = None;
        let mut saved = [0; 4];
        let saved = os::read(VOLUME, &mut saved);
        let mut text = Line::default();
        for (i, (level, output)) in ui.volume.iter().zip(&OUTPUTS).enumerate() {
            text.add(&[level.or(saved.get(i).copied()).unwrap_or(output.preset)]);
        }
        if text.bytes() != saved {
            os::replace(VOLUME, c"/etc/car-volume.next", text.bytes());
        }
        if let Some(level) = ui.brightness
            && os::read(BRIGHTNESS, &mut [0; 2]) != [level]
        {
            os::replace(BRIGHTNESS, c"/etc/car-brightness.next", &[level]);
        }
    }

    /// Plays the test sound on one output.
    pub fn chime(&mut self, ui: &mut Ui, output: usize) {
        let Some(this) = OUTPUTS.get(output).filter(|_| self.chime.is_none()) else {
            return;
        };
        // Outputs of one card carry the same sound, so silence the others.
        for (i, other) in OUTPUTS.iter().enumerate() {
            if i != output && other.card == this.card {
                volume(other, Some(0));
            }
        }
        self.chime = Child::start([PROJECTION, c"chime", this.card]);
        ui.chime = Some(output);
    }

    fn chime_ended(&mut self, ui: &mut Ui) -> bool {
        if ui.chime.is_none() || self.chime.as_ref().is_some_and(|c| c.poll().is_none()) {
            return false;
        }
        self.chime = None;
        ui.chime = None;
        for (level, output) in ui.volume.iter().zip(&OUTPUTS) {
            volume(output, *level);
        }
        true
    }

    /// Switches automatic start for the phone that is connected.
    pub fn toggle(ui: &mut Ui) {
        let next = if ui.phone.selected.is_some() {
            None
        } else {
            ui.phone.connected
        };
        let done = match next {
            None => os::remove(PHONE),
            Some(name) => os::replace(PHONE, c"/etc/car-phone.next", name.bytes()),
        };
        ui.phone.error = !done;
        if done {
            ui.phone.selected = next;
        }
    }

    /// Android Auto owns the panel and touchscreen until it ends. It gets the
    /// radio to itself, a searching Wi-Fi client would interrupt the video.
    pub fn project(&mut self, ui: &mut Ui) {
        self.release(ui);
        let session = Child::start([c"/usr/lib/car/project"]);
        ui.phone.error = !session.is_some_and(Child::succeeds);
        if ui.wifi.saved.is_some() {
            self.start(ui, Job::Reconnect);
        }
    }

    /// Looks at everything that changes without us.
    pub fn refresh(ui: &mut Ui) -> bool {
        let ip = address();
        let ssh = os::exists(c"/tmp/car-net/lan.pid");
        // Holds the password, so only the name leaves this block.
        let mut profile = crate::wifi::Secret::<256>::default();
        let saved = profile.fill(|buf| os::read(PROFILE, buf).len());
        let saved =
            (!saved.is_empty()).then(|| saved_name(saved).or_else(|| Name::new(b"Saved network")));
        let receiver = if !os::exists(PROJECTION) {
            Receiver::Missing
        } else if os::exists(c"/etc/car-projection.pem") {
            Receiver::Ready
        } else {
            Receiver::NeedsCertificate
        };
        let next = (ip, ssh, saved.flatten(), receiver);
        let changed = next != (ui.wifi.ip, ui.wifi.ssh, ui.wifi.saved, ui.phone.receiver);
        (ui.wifi.ip, ui.wifi.ssh, ui.wifi.saved, ui.phone.receiver) = next;
        changed
    }

    pub fn start(&mut self, ui: &mut Ui, job: Job) {
        if self.job.is_some() {
            return;
        }
        let ready = os::private_directory(DIRECTORY) && (job != Job::Join || request(ui));
        ui.wifi.cancel();
        self.job = if ready { start(job) } else { None }.map(|child| (child, job));
        ui.wifi.busy = self.job.is_some();
        ui.wifi.status = match job {
            _ if !ui.wifi.busy => b"Wi-Fi does not start",
            Job::Scan => b"Looking for networks",
            Job::Disconnect => b"Disconnecting",
            Job::OpenSsh | Job::CloseSsh => b"One moment",
            Job::Join | Job::Reconnect => b"Connecting",
        };
    }

    /// Notices the end of what was started. Call often.
    pub fn poll(&mut self, ui: &mut Ui) -> bool {
        let chime = self.chime_ended(ui);
        let Some((job, success)) = self.job.as_ref().and_then(|(c, j)| Some((*j, c.poll()?)))
        else {
            return chime;
        };
        self.job = None;
        ui.wifi.busy = false;
        Self::refresh(ui);
        ui.wifi.status = match job {
            _ if !success => b"That did not work. Check signal and password.",
            Job::Scan => {
                let mut names = [0; 4096];
                ui.wifi
                    .results(os::read(c"/tmp/car-net/networks", &mut names));
                if ui.wifi.is_empty() {
                    b"No WPA2 networks found"
                } else {
                    b"Choose a network to join"
                }
            }
            Job::Disconnect => b"Disconnected until the next start",
            _ => b"",
        };
        true
    }

    /// Finishes what must not be interrupted and frees the radio.
    pub fn release(&mut self, ui: &mut Ui) {
        self.save(ui);
        if !os::exists(c"/tmp/car-net/ctrl/wlan0") {
            return;
        }
        self.start(ui, Job::Disconnect);
        while self.job.is_some() {
            self.poll(ui);
            os::pause(25);
        }
    }
}
