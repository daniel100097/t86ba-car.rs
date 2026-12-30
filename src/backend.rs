//! What the pages show and set on the display. Slow work runs in programs of
//! its own, so that touch always answers.
use crate::clock::Clock;
use crate::fm::Transmitter;
use crate::language::{Both, Language};
use crate::light::Light;
use crate::os::{self, Child, File};
use crate::phone::{Phone, Receiver};
use crate::release::Release;
use crate::sound::{Output, Sound};
use crate::sun::Place;
use crate::text::{Line, Name};
use crate::ui::{Page, Ui};
use crate::wifi::{Job, saved_name};
use core::ffi::CStr;

const SOUND: &CStr = c"/etc/car-sound";
const BRIGHTNESS: &CStr = c"/etc/car-brightness";
const PLACE: &CStr = c"/etc/car-place";
const LANGUAGE: &CStr = c"/etc/car-language";
const PHONE: &CStr = c"/etc/car-phone";
const PROFILE: &CStr = c"/etc/car-wifi.conf";
const DIRECTORY: &CStr = c"/tmp/car-net";
/// What car-projection says about updates.
const UPDATE: &CStr = c"/tmp/car-net/update";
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
    pub const BOOLEAN: u32 = 1;
    pub const INTEGER: u32 = 2;
    pub const INFO: u32 = 0xc110_5511;
    pub const READ: u32 = 0xc2c8_5512;
    pub const WRITE: u32 = 0xc2c8_5513;
    /// The numbers contain the sizes.
    const _: () = assert!(size_of::<Info>() == 0x110 && size_of::<Value>() == 0x2c8);
}

/// A control of the sound chip.
pub struct Control {
    name: &'static [u8],
    kind: u32,
    channels: u32,
    max: u8,
}

const fn level(name: &'static [u8], max: u8) -> Control {
    Control {
        name,
        kind: alsa::INTEGER,
        channels: 2,
        max,
    }
}

/// The speaker and the AUX socket.
pub const MAIN: Control = level(b"Output 2 Playback Volume", 36);
/// The FM transmitter.
pub const RADIO: Control = level(b"Output 1 Playback Volume", 36);
/// In front of both. The chip starts with it at zero, which is silence.
const DIGITAL: Control = level(b"PCM Volume", 192);
/// The amplifier of the built-in speaker.
pub const SPEAKER: Control = Control {
    name: b"Speaker Switch",
    kind: alsa::BOOLEAN,
    channels: 1,
    max: 1,
};

/// Reads a control, after setting it if there is a new value.
pub fn mixer(control: &Control, new: Option<u8>) -> Option<u8> {
    let mut id = alsa::Id {
        number: 0,
        interface: alsa::MIXER,
        device: 0,
        subdevice: 0,
        name: [0; 44],
        index: 0,
    };
    let name = id.name.get_mut(..control.name.len())?;
    name.copy_from_slice(control.name);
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
            let expected = (control.kind, control.channels, 0, control.max.into());
            found && (info.kind, info.count, info.min, info.max) == expected
        })?;
    let mut value = alsa::Value {
        id,
        indirect: 0,
        padding: 0,
        levels: [new.unwrap_or(0).min(control.max).into(); 128],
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
    u8::try_from(level).ok().filter(|&n| n <= control.max)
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
    transmitter: Option<Transmitter>,
    /// Looks for a newer release or installs it.
    update: Option<Child>,
    /// When to look for one, in seconds since the start.
    search: u32,
    /// Asks where the display is, and when to do that next.
    locator: Option<Child>,
    locate: u32,
    /// Seconds until the saved network is joined.
    reconnect: Option<u8>,
    /// Levels changed, and when that was.
    unsaved: Option<u32>,
}

impl Backend {
    pub fn init(&mut self, ui: &mut Ui) {
        // The sound chip and the transmitter forget everything without power.
        ui.sound = Sound::from_bytes(os::read(SOUND, &mut [0; 8])).unwrap_or_default();
        ui.found.mixer = mixer(&DIGITAL, Some(DIGITAL.max)).is_some();
        self.transmitter = Transmitter::find();
        self.apply(ui);
        ui.clock = Clock::new(os::unix_time());
        if os::exists(BACKLIGHT) {
            ui.light = Some(Light::from_bytes(os::read(BRIGHTNESS, &mut [0; 8])));
            ui.place = Place::new(os::read(PLACE, &mut [0; 16])).unwrap_or_default();
            ui.follow();
            Self::light(ui);
        }
        let mut text = [0; 32];
        ui.version = Name::new(os::read(c"/usr/lib/car/version", &mut text).trim_ascii());
        let country = &mut [0; 4];
        let country = os::read(c"/etc/car-country", country);
        ui.language = Language::new(os::read(LANGUAGE, &mut [0; 4]), country);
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
        self.locate(ui, now);
        // All have to run.
        self.time(ui, now) | Self::refresh(ui) | self.phones(ui, now) | self.releases(ui, now)
    }

    /// Follows the clock and the sun, and saves what changed a moment ago. Goes
    /// on during Android Auto.
    fn time(&mut self, ui: &mut Ui, now: u32) -> bool {
        let clock = Clock::new(os::unix_time());
        let minute = clock != ui.clock;
        ui.clock = clock;
        let night = ui.follow();
        if night {
            self.brightness(ui, now);
        }
        if self
            .unsaved
            .is_some_and(|since| now.wrapping_sub(since) >= 2)
        {
            self.save(ui);
        }
        night || minute && matches!(ui.page, Page::Home | Page::Display)
    }

    /// Finds out once a day where the display is, if night mode needs that.
    fn locate(&mut self, ui: &mut Ui, now: u32) {
        if let Some(locator) = &self.locator {
            let Some(success) = locator.poll() else {
                return;
            };
            self.locator = None;
            let found = &mut [0; 16];
            let found = os::read(c"/tmp/car-net/place", found);
            match Place::new(found).filter(|_| success) {
                Some(place) if place != ui.place => {
                    ui.place = place;
                    os::replace(PLACE, c"/etc/car-place.next", found);
                }
                Some(_) => {}
                None => self.locate = now + 10 * 60,
            }
        } else if now >= self.locate
            && ui.light.is_some_and(|light| light.automatic)
            // Certificates need the time, which comes with the network.
            && ui.clock.is_some()
            && ui.wifi.ip.is_some()
            && os::private_directory(DIRECTORY)
        {
            let ask = c"exec car-projection place > /tmp/car-net/place 2>> /tmp/car-place.log";
            self.locator = Child::start([c"/bin/sh", c"-c", ask]);
            self.locate = now + 24 * 60 * 60;
        }
    }

    /// Looks for a newer release once a day, and shows how far one is installed.
    fn releases(&mut self, ui: &mut Ui, now: u32) -> bool {
        let before = ui.release;
        match before {
            Release::Installing(_) => {
                ui.release = Release::progress(os::read(UPDATE, &mut [0; 1024]));
            }
            Release::Searching | Release::Newer(_) => {}
            // Certificates need the time, which comes with the network.
            _ if now >= self.search && ui.wifi.ip.is_some() && ui.clock.is_some() => {
                self.update(ui, now, false);
            }
            _ => {}
        }
        ui.release != before
    }

    /// Looks for a newer release, or installs it.
    pub fn update(&mut self, ui: &mut Ui, now: u32, install: bool) {
        if self.update.is_some() || ui.wifi.ip.is_none() {
            return;
        }
        let script = if install {
            c"exec car-projection update install > /tmp/car-net/update 2>> /tmp/car-update.log"
        } else {
            c"exec car-projection update > /tmp/car-net/update 2>> /tmp/car-update.log"
        };
        if os::private_directory(DIRECTORY) {
            self.update = Child::start([c"/bin/sh", c"-c", script]);
        }
        ui.release = match self.update {
            None => Release::Failed,
            Some(_) if install => Release::Installing(0),
            Some(_) => Release::Searching,
        };
        self.search = now + 24 * 60 * 60;
    }

    fn update_ended(&mut self, ui: &mut Ui) -> bool {
        let Some(success) = self.update.as_ref().and_then(Child::poll) else {
            return false;
        };
        self.update = None;
        ui.release = match ui.release {
            Release::Installing(_) if success => {
                // An interface from update-ui would hide the new one.
                os::remove(c"/etc/car-rs");
                self.release(ui);
                os::restart();
                Release::Installing(100)
            }
            Release::Searching if success => Release::found(os::read(UPDATE, &mut [0; 1024])),
            // Nobody asked, so nobody has to know.
            Release::Searching if ui.page != Page::Update => {
                self.search = os::uptime() + 10 * 60;
                Release::Unknown
            }
            _ => Release::Failed,
        };
        true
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

    /// Keeps the language, for Android Auto's pages as well.
    pub fn language(ui: &Ui) {
        let mut codes = Language::CODES.into_iter();
        if let Some((code, _)) = codes.find(|(_, language)| *language == ui.language) {
            os::replace(LANGUAGE, c"/etc/car-language.next", code);
        }
    }

    /// Takes over the sound settings.
    pub fn sound(&mut self, ui: &mut Ui, now: u32) {
        self.apply(ui);
        self.unsaved = Some(now);
    }

    fn apply(&mut self, ui: &mut Ui) {
        // Both outputs carry the same sound, so a test silences the other one.
        let level = |output, level| match ui.chime {
            Some(playing) if playing != output => 0,
            _ => level,
        };
        let main = level(Output::Main, ui.sound.main);
        mixer(&MAIN, Some(main));
        mixer(&RADIO, Some(level(Output::Radio, ui.sound.radio)));
        // The amplifier hisses even without sound.
        mixer(&SPEAKER, Some(u8::from(ui.sound.speaker && main > 0)));
        let transmitter = self.transmitter.as_mut();
        ui.found.transmitter = transmitter.is_some_and(|t| t.apply(ui.sound));
    }

    pub fn brightness(&mut self, ui: &Ui, now: u32) {
        Self::light(ui);
        self.unsaved = Some(now);
    }

    fn light(ui: &Ui) {
        let Some(light) = ui.light else { return };
        let mut text = Line::default();
        text.number(backlight(light.level())).add(b"\n");
        if let Some(file) = File::open_for_both(BACKLIGHT) {
            file.write(text.bytes());
        }
    }

    /// Writes changed levels. Later than each change, to spare the flash.
    fn save(&mut self, ui: &Ui) {
        self.unsaved = None;
        let sound = ui.sound.to_bytes();
        if os::read(SOUND, &mut [0; 8]) != sound {
            os::replace(SOUND, c"/etc/car-sound.next", &sound);
        }
        if let Some(light) = ui.light.map(Light::to_bytes)
            && os::read(BRIGHTNESS, &mut [0; 8]) != light
        {
            os::replace(BRIGHTNESS, c"/etc/car-brightness.next", &light);
        }
    }

    /// Plays the test sound on one output.
    pub fn chime(&mut self, ui: &mut Ui, output: Output) {
        if self.chime.is_none() {
            ui.chime = Some(output);
            self.apply(ui);
            self.chime = Child::start([PROJECTION, c"chime", c"ES8388"]);
        }
    }

    fn chime_ended(&mut self, ui: &mut Ui) -> bool {
        if ui.chime.is_none() || self.chime.as_ref().is_some_and(|c| c.poll().is_none()) {
            return false;
        }
        self.chime = None;
        ui.chime = None;
        self.apply(ui);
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
        ui.phone.error = !session.is_some_and(|session| {
            loop {
                if let Some(success) = session.poll() {
                    return success;
                }
                // The sun may set on the way.
                self.time(ui, os::uptime());
                os::pause(100);
            }
        });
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
            _ if !ui.wifi.busy => Both("Wi-Fi does not start", "WLAN startet nicht"),
            Job::Scan => Both("Looking for networks", "Suche nach Netzwerken"),
            Job::Disconnect => Both("Disconnecting", "Wird getrennt"),
            Job::OpenSsh | Job::CloseSsh => Both("One moment", "Einen Moment"),
            Job::Join | Job::Reconnect => Both("Connecting", "Wird verbunden"),
        };
    }

    /// Notices the end of what was started. Call often.
    pub fn poll(&mut self, ui: &mut Ui) -> bool {
        let chime = self.chime_ended(ui) | self.update_ended(ui);
        let Some((job, success)) = self.job.as_ref().and_then(|(c, j)| Some((*j, c.poll()?)))
        else {
            return chime;
        };
        self.job = None;
        ui.wifi.busy = false;
        Self::refresh(ui);
        ui.wifi.status = match job {
            _ if !success => Both(
                "That did not work. Check signal and password.",
                "Das hat nicht geklappt. Empfang und Passwort prüfen.",
            ),
            Job::Scan => {
                let mut names = [0; 4096];
                ui.wifi
                    .results(os::read(c"/tmp/car-net/networks", &mut names));
                if ui.wifi.is_empty() {
                    Both("No WPA2 networks found", "Keine WPA2-Netzwerke gefunden")
                } else {
                    Both("Choose a network to join", "Wähle ein Netzwerk aus")
                }
            }
            Job::Disconnect => Both(
                "Disconnected until the next start",
                "Getrennt bis zum nächsten Start",
            ),
            _ => Both::default(),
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
