//! Pages, and what a touch does on them.
use crate::clock::Clock;
use crate::draw::{BASE, BODY, BUTTON, Canvas, Color, MINT, SMALL, SOFT, TIMER, TITLE, WHITE};
use crate::language::{Both, Language};
use crate::light::Light;
use crate::phone::{Phone, Receiver};
use crate::release::Release;
use crate::sound::{Output, Sound};
use crate::sun::Place;
use crate::text::{Line, Name};
use crate::view::{AMBER, Area, LEFT, Look, PANEL, RIGHT, View, area};
use crate::wifi::{Job, Network};
use crate::{icons, scene};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Page {
    Home,
    Phone,
    Wifi,
    Sound,
    /// The FM transmitter.
    Radio,
    Display,
    System,
    Update,
    /// Shows where the panel sees a finger.
    Touch,
    /// Runs a build from an SD card.
    Card,
    Restart,
}

/// What the settings list on the left.
pub const SECTIONS: [(Page, Both); 6] = [
    (Page::Phone, Both("Android Auto", "Android Auto")),
    (Page::Wifi, Both("Wi-Fi", "WLAN")),
    (Page::Sound, Both("Sound", "Ton")),
    (Page::Radio, Both("Radio", "Radio")),
    (Page::Display, Both("Display", "Anzeige")),
    (Page::System, Both("System", "System")),
];

/// Work for the device.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Action {
    Wifi(Job),
    /// Apply all sound settings.
    Sound,
    /// Play a test sound on this output only.
    Chime(Output),
    /// Apply brightness and night mode.
    Light,
    TogglePhone,
    /// Keep the language.
    Language,
    /// Look for a newer release.
    Search,
    /// Install it, then restart.
    Install,
    RunCard,
    Restart,
}

/// A level someone can set.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Dial {
    Volume(Output),
    /// Of the FM transmitter.
    Channel,
    Brightness,
}

impl Dial {
    pub const fn max(self) -> u8 {
        match self {
            Self::Volume(output) => output.max(),
            Self::Channel => Sound::CHANNELS,
            Self::Brightness => 10,
        }
    }
}

/// What a control does.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Tap {
    Go(Page),
    Do(Action),
    Set(Dial, u8),
    /// The level depends on where the finger is.
    Slide(Dial),
    Night,
    /// Night mode follows the sun.
    Automatic,
    /// The built-in speaker.
    Speaker,
    Transmit,
    Language,
    Project,
    /// Ask for this network's password.
    Edit(Name),
    /// Next networks of the list.
    More,
    Key(u8),
    Shift,
    Symbols,
    Erase,
    Cancel,
}

/// Hardware that answers.
#[derive(Clone, Copy, Default)]
pub struct Found {
    /// The sound chip.
    pub mixer: bool,
    /// The FM chip.
    pub transmitter: bool,
    /// An SD card that holds a build.
    pub card: bool,
}

pub struct Ui {
    pub page: Page,
    pub language: Language,
    pub clock: Option<Clock>,
    pub wifi: Network,
    pub phone: Phone,
    pub sound: Sound,
    pub found: Found,
    /// The output that plays the test sound.
    pub chime: Option<Output>,
    /// If the backlight can be set.
    pub light: Option<Light>,
    pub place: Place,
    pub version: Option<Name>,
    pub release: Release,
    /// Where the finger is on the touch test.
    pub point: Option<(i32, i32)>,
}

impl Default for Ui {
    fn default() -> Self {
        Self {
            page: Page::Home,
            language: Language::default(),
            clock: None,
            wifi: Network::default(),
            phone: Phone::default(),
            sound: Sound::default(),
            found: Found::default(),
            chime: None,
            light: None,
            place: Place::default(),
            version: None,
            release: Release::Unknown,
            point: None,
        }
    }
}

impl Ui {
    pub fn paint(&self, frame: &mut [Color]) {
        self.show(&mut View::Paint(Canvas(frame)));
    }

    /// Switches night mode with the sun. Tells whether that happened.
    pub fn follow(&mut self) -> bool {
        let (Some(light), Some(clock)) = (&mut self.light, self.clock) else {
            return false;
        };
        light.follow(self.place.is_dark(clock.unix()))
    }

    /// The control at a point.
    fn control(&self, point: (i32, i32)) -> Option<(Area, Tap)> {
        let mut hit = None;
        self.show(&mut View::Touch(&mut |area, tap| {
            if hit.is_none() && area.contains(point) {
                hit = Some((area, tap));
            }
        }));
        hit
    }

    /// Follows a finger that came down at `from`.
    pub fn drag(&mut self, from: (i32, i32), to: (i32, i32)) -> Option<Action> {
        match self.control(from)? {
            (bar, Tap::Slide(dial)) => self.slide(dial, bar, to.0),
            _ => None,
        }
    }

    pub fn tap(&mut self, x: i32, y: i32) -> Option<Action> {
        let (area, tap) = self.control((x, y))?;
        match tap {
            Tap::Go(page) => {
                self.page = page;
                self.point = None;
                let network = &self.wifi;
                let offline = network.ip.is_none();
                let lost = offline && network.is_empty() && !network.busy;
                return match (page, self.release) {
                    (Page::Wifi, _) if lost => Some(Action::Wifi(Job::Scan)),
                    (Page::Update, Release::Unknown | Release::Latest) if !offline => {
                        Some(Action::Search)
                    }
                    _ => None,
                };
            }
            Tap::Do(action) => return Some(action),
            Tap::Set(dial, level) => return self.set(dial, level),
            Tap::Slide(dial) => return self.slide(dial, area, x),
            Tap::Night => {
                self.light.as_mut()?.night ^= true;
                return Some(Action::Light);
            }
            Tap::Automatic => {
                self.light.as_mut()?.toggle_automatic();
                self.follow();
                return Some(Action::Light);
            }
            Tap::Speaker => {
                self.sound.speaker = !self.sound.speaker;
                return Some(Action::Sound);
            }
            Tap::Transmit => {
                self.sound.transmit = !self.sound.transmit;
                return Some(Action::Sound);
            }
            Tap::Language => {
                self.language = match self.language {
                    Language::English => Language::German,
                    Language::German => Language::English,
                };
                return Some(Action::Language);
            }
            Tap::Project => self.phone.requested = true,
            Tap::Edit(name) => self.wifi.edit = Some(name),
            Tap::More => self.wifi.more(),
            Tap::Key(key) => self.wifi.password.push(key),
            Tap::Shift => self.wifi.password.shift ^= true,
            Tap::Symbols => self.wifi.password.symbols ^= true,
            Tap::Erase => self.wifi.password.erase(),
            Tap::Cancel => self.wifi.cancel(),
        }
        None
    }

    fn slide(&mut self, dial: Dial, bar: Area, x: i32) -> Option<Action> {
        let max = i32::from(dial.max());
        let level = ((x - bar.x) * max + bar.w / 2) / bar.w;
        self.set(dial, u8::try_from(level.clamp(0, max)).ok()?)
    }

    fn set(&mut self, dial: Dial, level: u8) -> Option<Action> {
        let (now, level, action) = match dial {
            Dial::Volume(Output::Main) => (&mut self.sound.main, level, Action::Sound),
            Dial::Volume(Output::Radio) => (&mut self.sound.radio, level, Action::Sound),
            Dial::Channel => (&mut self.sound.channel, level, Action::Sound),
            // Never so dark that nobody finds the way back.
            Dial::Brightness => (
                self.light.as_mut()?.level_mut(),
                level.max(1),
                Action::Light,
            ),
        };
        let changed = *now != level;
        *now = level;
        changed.then_some(action)
    }

    fn show(&self, v: &mut View<'_>) {
        if let Some(name) = self.wifi.edit {
            self.wifi.keyboard(v, name, self.language);
            return;
        }
        match self.page {
            Page::Home => self.home(v),
            Page::Touch => self.touch(v),
            Page::Card => self.card(v),
            Page::Restart => self.restart(v),
            Page::Update => {
                Self::dialog(v, b"Update", Page::System);
                self.release.show(v, self.wifi.ip.is_some(), self.language);
            }
            section => self.settings(v, section),
        }
    }

    fn home(&self, v: &mut View<'_>) {
        let t = |english, german| self.language.of(Both(english, german));
        v.draw(|c| {
            scene::paint(c);
            icons::mountains(c, 77, 58, MINT);
            c.text(&BODY, 113, 67, b"car.rs", WHITE);
        });
        if let Some(clock) = self.clock {
            v.text(&TIMER, 50, 250, clock.time().bytes(), WHITE);
            v.text(&BODY, 57, 300, clock.date(self.language).bytes(), SOFT);
        } else {
            v.text(&TITLE, 55, 226, t("Hello", "Hallo"), WHITE);
            v.text(
                &BODY,
                57,
                274,
                t("The time comes with Wi-Fi", "Die Uhrzeit kommt über WLAN"),
                SOFT,
            );
        }
        if let Some((colour, text)) = self.phone_state() {
            v.draw(|c| c.dot(64, 408, 5, colour));
            v.text(&SMALL, 84, 415, text, WHITE);
        }
        let ready = self.phone.receiver == Receiver::Ready;
        let (look, front, tap) = if ready {
            (Look::Primary, BASE, Tap::Project)
        } else {
            (Look::Plain, WHITE, Tap::Go(Page::Phone))
        };
        v.button(area(56, 452, 296, 88), b"", look, tap);
        v.draw(|c| {
            icons::arrow(c, 106, 496, front);
            c.text(&BODY, 140, 505, b"Android Auto", front);
        });
        let label = t("Settings", "Einstellungen");
        let settings = area(376, 452, BODY.width(label) + 120, 88);
        v.button(settings, b"", Look::Plain, Tap::Go(Page::Phone));
        v.draw(|c| {
            icons::sliders(c, 426, 496, WHITE);
            if matches!(self.release, Release::Newer(_)) {
                c.dot(settings.x + settings.w - 24, settings.y + 24, 7, AMBER);
            }
            c.text(&BODY, 460, 505, label, WHITE);
        });
        v.corner(self.wifi.ip.is_some(), self.light.map(|light| light.night));
        if self.found.transmitter && self.sound.transmit {
            let mut text = Line::default();
            text.add(b"FM ").add(self.frequency().bytes());
            v.text(&SMALL, 748, 64, text.bytes(), WHITE);
        }
    }

    /// One line about the phone, if there is something to say.
    fn phone_state(&self) -> Option<(Color, &'static [u8])> {
        let t = |english, german| self.language.of(Both(english, german));
        let phone = &self.phone;
        Some(if phone.requested {
            (
                AMBER,
                t(
                    "Android Auto starts as soon as Wi-Fi is free",
                    "Android Auto startet, sobald das WLAN frei ist",
                ),
            )
        } else if phone.error {
            (
                AMBER,
                t(
                    "Something went wrong, please try again",
                    "Das hat nicht geklappt, bitte noch einmal",
                ),
            )
        } else if phone.connected.is_some() {
            (MINT, t("Your phone is here", "Dein Handy ist da"))
        } else if phone.selected.is_some() {
            (SOFT, t("Waiting for your phone", "Warte auf dein Handy"))
        } else {
            return None;
        })
    }

    fn settings(&self, v: &mut View<'_>, section: Page) {
        let t = |english, german| self.language.of(Both(english, german));
        v.draw(|c| {
            c.0.fill(BASE);
            c.text(&TITLE, 112, 72, t("Settings", "Einstellungen"), WHITE);
            c.card(304, 112, 696, 464, 28, PANEL);
        });
        v.back(Page::Home);
        v.corner(self.wifi.ip.is_some(), self.light.map(|light| light.night));
        for (y, (page, label)) in (112..).step_by(78).zip(SECTIONS) {
            v.draw(|c| {
                let here = page == section;
                let back = if here { BUTTON } else { BASE };
                let colour = if here { MINT } else { SOFT };
                c.card(24, y, 256, 72, 22, back);
                let (x, y) = (62, y + 36);
                match page {
                    Page::Phone => icons::arrow(c, x, y, colour),
                    Page::Wifi => icons::wifi(c, x, y, colour),
                    Page::Sound => icons::sound(c, x, y, colour),
                    Page::Radio => icons::radio(c, x, y, colour),
                    Page::Display => icons::sun(c, x, y, colour),
                    _ => icons::sliders(c, x, y, colour),
                }
                c.text(
                    &BODY,
                    98,
                    y + 9,
                    self.language.of(label),
                    if here { WHITE } else { SOFT },
                );
                if page == Page::System && matches!(self.release, Release::Newer(_)) {
                    c.dot(254, y, 7, AMBER);
                }
            });
            v.touch(area(24, y, 256, 72), Tap::Go(page));
        }
        match section {
            Page::Wifi => self.wifi.show(v, self.language),
            Page::Sound => self.sound(v),
            Page::Radio => self.radio(v),
            Page::Display => self.display(v),
            Page::System => self.system(v),
            _ => self.android_auto(v),
        }
    }

    fn android_auto(&self, v: &mut View<'_>) {
        let t = |english, german| self.language.of(Both(english, german));
        match self.phone.receiver {
            Receiver::Ready => {}
            Receiver::Missing => {
                v.row(
                    120,
                    t("Not installed", "Nicht installiert"),
                    t(
                        "This system has no Android Auto program.",
                        "Dieses System hat kein Android-Auto-Programm.",
                    ),
                );
                return;
            }
            Receiver::NeedsCertificate => {
                v.row(
                    120,
                    t("Certificate missing", "Zertifikat fehlt"),
                    t(
                        "Phones only talk to a display with a head unit certificate.",
                        "Handys verlangen das Zertifikat eines Autoradios.",
                    ),
                );
                return;
            }
        }
        let target = self.phone.target();
        let state: &[u8] = match (self.phone.connected, target) {
            (Some(_), _) => t("Connected over Bluetooth", "Über Bluetooth verbunden"),
            (None, Some(_)) => t("Not nearby", "Nicht in der Nähe"),
            _ => t(
                "Open Android Auto to pair one, or bring a paired phone",
                "Zum Koppeln Android Auto öffnen",
            ),
        };
        v.row(
            120,
            if target.is_some() {
                t("Your phone", "Dein Handy")
            } else {
                t("No phone", "Kein Handy")
            },
            state,
        );
        if let Some(name) = target {
            v.draw(|c| {
                let x = RIGHT - SMALL.width(name.bytes());
                c.text(&SMALL, x, 165, name.bytes(), SOFT);
                let ready = self.phone.connected.is_some();
                c.dot(x - 18, 159, 5, if ready { MINT } else { SOFT });
            });
        }
        v.rule(228);
        if target.is_some() {
            let on = self.phone.selected.is_some();
            let toggle = Tap::Do(Action::TogglePhone);
            v.switch(
                236,
                t("Start by itself", "Automatisch starten"),
                t(
                    "Whenever this phone is nearby",
                    "Sobald dieses Handy in der Nähe ist",
                ),
                on,
                toggle,
            );
        } else {
            v.row(
                236,
                t("Start by itself", "Automatisch starten"),
                t(
                    "Available once a phone is connected",
                    "Geht, sobald ein Handy verbunden ist",
                ),
            );
        }
        v.rule(344);
        v.button(
            area(LEFT, 376, 340, 72),
            t("Open Android Auto", "Android Auto öffnen"),
            Look::Primary,
            Tap::Project,
        );
        v.text(
            &SMALL,
            LEFT,
            492,
            t(
                "To come back, hold three fingers on the screen.",
                "Zurück: drei Finger auf dem Bildschirm halten.",
            ),
            SOFT,
        );
        if self.phone.requested || self.phone.error {
            let (colour, text) = self.phone_state().unwrap_or((SOFT, b""));
            v.text(&SMALL, LEFT, 530, text, colour);
        }
    }

    /// The name of a level, its value and a test sound.
    fn level(&self, v: &mut View<'_>, y: i32, title: &[u8], output: Output, level: u8) {
        let t = |english, german| self.language.of(Both(english, german));
        v.text(&BODY, LEFT, y + 42, title, WHITE);
        v.draw(|c| {
            let mut text = Line::default();
            text.number(u32::from(level) * 100 / u32::from(output.max()));
            text.add(b" %");
            let x = LEFT + BODY.width(title) + 20;
            c.text(&SMALL, x, y + 41, text.bytes(), SOFT);
        });
        let test = area(RIGHT - 130, y + 8, 130, 52);
        match self.chime {
            Some(playing) if playing == output => {
                v.draw(|c| c.center(&BODY, test.x + 65, y + 43, t("Playing", "Läuft"), MINT));
            }
            Some(_) => {}
            None => {
                let chime = Tap::Do(Action::Chime(output));
                v.button(test, b"Test", Look::Plain, chime);
            }
        }
        v.slider(y + 72, Dial::Volume(output), level);
    }

    fn sound(&self, v: &mut View<'_>) {
        let t = |english, german| self.language.of(Both(english, german));
        if !self.found.mixer {
            v.row(
                120,
                t("No sound", "Kein Ton"),
                t(
                    "The sound chip does not answer.",
                    "Der Soundchip antwortet nicht.",
                ),
            );
            return;
        }
        self.level(
            v,
            122,
            t("Volume", "Lautstärke"),
            Output::Main,
            self.sound.main,
        );
        v.rule(272);
        let detail: &[u8] = if self.sound.speaker {
            t(
                "Plays together with the AUX socket",
                "Spielt zusammen mit der AUX-Buchse",
            )
        } else {
            t("Only the AUX socket plays", "Nur die AUX-Buchse spielt")
        };
        let on = self.sound.speaker;
        v.switch(
            280,
            t("Built-in speaker", "Eingebauter Lautsprecher"),
            detail,
            on,
            Tap::Speaker,
        );
        v.rule(388);
        let detail: &[u8] = if self.sound.transmit {
            t(
                "On. Turn the volume down to hear only the radio.",
                "An. Lautstärke auf null, um nur das Radio zu hören.",
            )
        } else {
            t(
                "Sends the sound to the radio of the car",
                "Schickt den Ton an das Autoradio",
            )
        };
        v.row(396, t("FM transmitter", "UKW-Sender"), detail);
        let open = area(RIGHT - 130, 420, 130, 60);
        v.button(open, t("Open", "Öffnen"), Look::Plain, Tap::Go(Page::Radio));
    }

    /// Such as "106.0".
    fn frequency(&self) -> Line {
        let frequency = u32::from(self.sound.frequency());
        let mut line = Line::default();
        line.number(frequency / 10);
        line.add(self.language.of(Both(".", ",")));
        line.number(frequency % 10);
        line
    }

    fn radio(&self, v: &mut View<'_>) {
        let t = |english, german| self.language.of(Both(english, german));
        if !self.found.transmitter {
            v.row(
                120,
                t("No transmitter", "Kein Sender"),
                t(
                    "The FM chip does not answer.",
                    "Der UKW-Chip antwortet nicht.",
                ),
            );
            return;
        }
        let on = self.sound.transmit;
        let detail = t(
            "Your car radio plays the sound of this display",
            "Dein Autoradio spielt den Ton dieses Displays",
        );
        v.switch(
            112,
            t("FM transmitter", "UKW-Sender"),
            detail,
            on,
            Tap::Transmit,
        );
        v.rule(216);
        v.draw(|c| {
            let colour = if on { WHITE } else { SOFT };
            let number = self.frequency();
            c.text(&TITLE, LEFT, 272, number.bytes(), colour);
            let x = LEFT + TITLE.width(number.bytes()) + 12;
            c.text(&BODY, x, 272, b"MHz", colour);
            let hint = t(
                "Tune your radio to this. Pick one without a station.",
                "Stelle dein Radio hierauf ein. Nimm eine freie Frequenz.",
            );
            c.text(&SMALL, LEFT, 306, hint, SOFT);
        });
        v.slider(324, Dial::Channel, self.sound.channel);
        v.rule(404);
        if on {
            self.level(
                v,
                408,
                t("Loudness", "Pegel"),
                Output::Radio,
                self.sound.radio,
            );
        } else {
            v.text(
                &SMALL,
                LEFT,
                452,
                t(
                    "Switch it on to set the loudness and to test it.",
                    "Einschalten, um den Pegel einzustellen und zu testen.",
                ),
                SOFT,
            );
        }
    }

    fn display(&self, v: &mut View<'_>) {
        let t = |english, german| self.language.of(Both(english, german));
        if let Some(light) = self.light {
            let title = if light.night {
                t("Brightness at night", "Helligkeit bei Nacht")
            } else {
                t("Brightness by day", "Helligkeit am Tag")
            };
            v.row(108, title, b"");
            v.slider(168, Dial::Brightness, light.level());
            v.rule(244);
            let detail = t(
                "Darker, also in Android Auto",
                "Dunkler, auch in Android Auto",
            );
            v.switch(
                246,
                t("Night mode", "Nachtmodus"),
                detail,
                light.night,
                Tap::Night,
            );
            v.rule(346);
            let mut detail = Line::default();
            v.draw(|_| self.explain(light, &mut detail));
            v.switch(
                348,
                t("Switch by itself", "Automatisch umschalten"),
                detail.bytes(),
                light.automatic,
                Tap::Automatic,
            );
            v.rule(448);
        }
        v.row(
            450,
            t("Touch test", "Touch-Test"),
            t(
                "Shows where the screen feels your finger",
                "Zeigt, wo der Bildschirm deinen Finger spürt",
            ),
        );
        let open = area(RIGHT - 130, 474, 130, 60);
        v.button(open, t("Open", "Öffnen"), Look::Plain, Tap::Go(Page::Touch));
    }

    /// What automatic night mode does next.
    fn explain(&self, light: Light, line: &mut Line) {
        let t = |english, german| self.language.of(Both(english, german));
        let change = self.clock.map(|clock| self.place.next(clock.unix()));
        match change {
            _ if !light.automatic => {
                line.add(t(
                    "At sunrise and sunset",
                    "Bei Sonnenaufgang und Sonnenuntergang",
                ));
            }
            None => {
                line.add(t(
                    "Waits for the time from Wi-Fi",
                    "Wartet auf die Uhrzeit aus dem WLAN",
                ));
            }
            Some(change) => {
                line.add(t("With the sun", "Mit der Sonne"));
                if let Some(change) = change.and_then(Clock::new) {
                    line.add(t(", next at ", ", das nächste Mal um "));
                    line.add(change.time().bytes());
                }
            }
        }
    }

    fn system(&self, v: &mut View<'_>) {
        let t = |english, german| self.language.of(Both(english, german));
        let right = |y| area(RIGHT - 130, y + 22, 130, 60);
        for y in [202, 294, 386, 478] {
            v.rule(y);
        }
        let version = self.version.unwrap_or_default();
        let news = self.release.news(self.language);
        let detail = news.as_ref().map_or_else(|| version.bytes(), Line::bytes);
        v.row(104, t("Version", "Version"), detail);
        let look = if news.is_some() {
            Look::Primary
        } else {
            Look::Plain
        };
        v.button(right(104), b"Update", look, Tap::Go(Page::Update));
        // Both names in their own language, to find the way back.
        v.row(196, t("Language", "Sprache"), t("English", "Deutsch"));
        v.button(
            right(196),
            t("Deutsch", "English"),
            Look::Plain,
            Tap::Language,
        );
        let title = t("SSH over Wi-Fi", "SSH über WLAN");
        match (&self.wifi, self.wifi.ip) {
            (Network { busy: true, .. }, _) => {
                v.row(288, title, self.language.of(self.wifi.status));
            }
            (Network { ssh: true, .. }, _) => {
                let close = Tap::Do(Action::Wifi(Job::CloseSsh));
                let detail = t(
                    "Port 2222, keys only, until the next start",
                    "Port 2222, nur mit Schlüssel, bis zum Neustart",
                );
                v.switch(288, title, detail, true, close);
            }
            (_, Some(_)) => {
                let open = Tap::Do(Action::Wifi(Job::OpenSsh));
                let detail = t(
                    "For developers, without a cable",
                    "Für Entwickler, ohne Kabel",
                );
                v.switch(288, title, detail, false, open);
            }
            _ => v.row(
                288,
                title,
                t(
                    "Needs a Wi-Fi connection. USB always works.",
                    "Braucht WLAN. Über USB geht es immer.",
                ),
            ),
        }
        let detail = t(
            "Try a build from a card",
            "Eine Version von der Karte testen",
        );
        v.row(380, t("SD card", "SD-Karte"), detail);
        let card = Tap::Go(Page::Card);
        v.button(right(380), t("Open", "Öffnen"), Look::Plain, card);
        let detail = t("Takes half a minute", "Dauert eine halbe Minute");
        v.row(472, t("Restart", "Neustart"), detail);
        let restart = Tap::Go(Page::Restart);
        v.button(right(472), t("Restart", "Neustart"), Look::Plain, restart);
    }

    /// A page of its own with a headline, leading back to a section.
    fn dialog(v: &mut View<'_>, title: &[u8], back: Page) {
        v.draw(|c| {
            c.0.fill(BASE);
            c.text(&TITLE, 112, 72, title, WHITE);
        });
        v.back(back);
    }

    fn touch(&self, v: &mut View<'_>) {
        let t = |english, german| self.language.of(Both(english, german));
        Self::dialog(v, t("Touch test", "Touch-Test"), Page::Display);
        v.draw(|c| {
            for y in (144..600).step_by(48) {
                for x in (32..1024).step_by(48) {
                    c.dot(x, y, 1, 0x0032_5464);
                }
            }
            let Some((x, y)) = self.point else {
                c.center(
                    &BODY,
                    512,
                    320,
                    t("Touch or drag anywhere", "Tippe oder wische irgendwo"),
                    WHITE,
                );
                return;
            };
            c.rect(x, 0, 1, 600, MINT);
            c.rect(0, y, 1024, 1, MINT);
            c.dot(x, y, 20, MINT);
            c.dot(x, y, 17, BASE);
            c.dot(x, y, 5, MINT);
            let mut text = Line::default();
            text.number(x.unsigned_abs()).add(b" , ");
            text.number(y.unsigned_abs());
            c.pill(790, 24, 200, 64, BUTTON);
            c.center(&BODY, 890, 65, text.bytes(), WHITE);
        });
    }

    fn card(&self, v: &mut View<'_>) {
        let t = |english, german| self.language.of(Both(english, german));
        Self::dialog(v, t("SD card", "SD-Karte"), Page::System);
        let lines: [&[u8]; 2] = if self.found.card {
            [
                t(
                    "The card holds a build of car-rs.",
                    "Auf der Karte ist eine Version von car-rs.",
                ),
                t(
                    "It runs with all rights. Only start your own.",
                    "Sie bekommt alle Rechte. Starte nur deine eigene.",
                ),
            ]
        } else {
            [
                t(
                    "Waiting for a card with a build.",
                    "Warte auf eine Karte mit einer Version.",
                ),
                t(
                    "Copy car-rs to the top level of a FAT32 card and insert it.",
                    "Kopiere car-rs direkt auf eine FAT32-Karte und stecke sie ein.",
                ),
            ]
        };
        for (y, line) in (190..).step_by(44).zip(lines) {
            v.text(&BODY, 112, y, line, SOFT);
        }
        if self.found.card && !self.wifi.busy {
            let run = Tap::Do(Action::RunCard);
            v.button(
                area(112, 300, 220, 72),
                t("Run it", "Starten"),
                Look::Primary,
                run,
            );
        }
    }

    fn restart(&self, v: &mut View<'_>) {
        let t = |english, german| self.language.of(Both(english, german));
        Self::dialog(v, t("Restart now?", "Jetzt neu starten?"), Page::System);
        v.text(
            &BODY,
            112,
            190,
            t(
                "The display is back in half a minute.",
                "Das Display ist in einer halben Minute zurück.",
            ),
            SOFT,
        );
        let restart = Tap::Do(Action::Restart);
        v.button(
            area(112, 256, 220, 72),
            t("Restart", "Neustart"),
            Look::Primary,
            restart,
        );
        v.button(
            area(356, 256, 220, 72),
            t("Cancel", "Abbrechen"),
            Look::Plain,
            Tap::Go(Page::System),
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::draw::{H, W};

    /// Everything is available and connected.
    fn full() -> Ui {
        let mut ui = Ui {
            found: Found {
                mixer: true,
                transmitter: true,
                card: true,
            },
            light: Some(Light::default()),
            ..Ui::default()
        };
        ui.phone.receiver = Receiver::Ready;
        ui.phone.snapshot(b"12:34:56:78:9A:BC");
        ui.wifi.ip = Name::new(b"192.0.2.1");
        ui.wifi.saved = Name::new(b"Home");
        ui.wifi.results(b"One\nTwo\nThree\nFour\nFive");
        ui
    }

    const PAGES: [Page; 11] = [
        Page::Home,
        Page::Phone,
        Page::Wifi,
        Page::Sound,
        Page::Radio,
        Page::Display,
        Page::System,
        Page::Update,
        Page::Touch,
        Page::Card,
        Page::Restart,
    ];

    fn releases() -> [Release; 6] {
        [
            Release::Unknown,
            Release::Searching,
            Release::Latest,
            Release::found(b"4000000000.4000000000"),
            Release::Installing(100),
            Release::Failed,
        ]
    }

    fn controls(ui: &Ui) -> Vec<(Area, Tap)> {
        let mut all = Vec::new();
        ui.show(&mut View::Touch(&mut |area, tap| all.push((area, tap))));
        all
    }

    fn find(ui: &Ui, tap: Tap) -> Area {
        let all = controls(ui);
        all.iter().find(|(_, t)| *t == tap).unwrap().0
    }

    /// Taps the middle of the control that does this.
    fn press(ui: &mut Ui, tap: Tap) -> Option<Action> {
        let a = find(ui, tap);
        ui.tap(a.x + a.w / 2, a.y + a.h / 2)
    }

    fn offers(ui: &Ui, tap: Tap) -> bool {
        controls(ui).iter().any(|(_, t)| *t == tap)
    }

    #[test]
    fn controls_are_large_apart_and_on_the_screen() {
        let mut ui = full();
        let check = |ui: &Ui, name: &str| {
            let all = controls(ui);
            for (i, (a, _)) in all.iter().enumerate() {
                assert!(a.w >= 60 && a.h >= 50, "{name} {a:?}");
                assert!(a.x >= 0 && a.x + a.w <= 1024, "{name} {a:?}");
                assert!(a.y >= 0 && a.y + a.h <= 600, "{name} {a:?}");
                for (b, _) in all.iter().take(i) {
                    let apart = a.x + a.w <= b.x
                        || b.x + b.w <= a.x
                        || a.y + a.h <= b.y
                        || b.y + b.h <= a.y;
                    assert!(apart, "{name} {a:?} {b:?}");
                }
            }
        };
        for page in PAGES {
            ui.page = page;
            check(&ui, &format!("{page:?}"));
        }
        ui.sound.transmit = true;
        ui.page = Page::Radio;
        check(&ui, "transmitting");
        ui.page = Page::Update;
        for release in releases() {
            ui.release = release;
            check(&ui, &format!("{release:?}"));
        }
        ui.wifi.edit = Name::new(b"Home");
        (0..8).for_each(|_| ui.wifi.password.push(b'x'));
        check(&ui, "keyboard");
    }

    #[test]
    fn every_page_paints_and_leads_home() {
        let mut frame = vec![0; W * H];
        let german = Ui {
            language: Language::German,
            ..full()
        };
        for mut ui in [Ui::default(), full(), german] {
            for page in PAGES {
                ui.page = page;
                ui.paint(&mut frame);
                for _ in 0..2 {
                    ui.tap(56, 56);
                }
                assert_eq!(ui.page, Page::Home, "{page:?}");
            }
            for release in releases() {
                (ui.page, ui.release) = (Page::Update, release);
                ui.paint(&mut frame);
            }
        }
    }

    #[test]
    fn the_language_switches_both_ways() {
        let mut ui = full();
        ui.page = Page::System;
        for language in [Language::German, Language::English] {
            assert_eq!(press(&mut ui, Tap::Language), Some(Action::Language));
            assert_eq!(ui.language, language);
        }
    }

    #[test]
    fn wifi_jobs_run_one_at_a_time() {
        let mut ui = full();
        let scan = Tap::Do(Action::Wifi(Job::Scan));
        assert_eq!(press(&mut ui, Tap::Go(Page::Wifi)), None);
        assert_eq!(press(&mut ui, scan), Some(Action::Wifi(Job::Scan)));
        ui.wifi.busy = true;
        assert!(!offers(&ui, scan));
        let network = Tap::Edit(Name::new(b"Two").unwrap());
        assert!(!offers(&ui, network));
        ui.wifi.busy = false;
        press(&mut ui, network);
        let join = Tap::Do(Action::Wifi(Job::Join));
        for _ in 0..8 {
            assert!(!offers(&ui, join));
            press(&mut ui, Tap::Key(b'a'));
        }
        assert_eq!(press(&mut ui, join), Some(Action::Wifi(Job::Join)));
        press(&mut ui, Tap::Cancel);
        assert!(ui.wifi.edit.is_none());
        // Without a connection, opening the page looks for one.
        ui = Ui::default();
        let scans = press(&mut ui, Tap::Go(Page::Wifi));
        assert_eq!(scans, Some(Action::Wifi(Job::Scan)));
    }

    #[test]
    fn levels_step_slide_and_stop_at_the_ends() {
        let mut ui = full();
        ui.page = Page::Sound;
        let main = Dial::Volume(Output::Main);
        ui.sound.main = 36;
        // Already at its highest level
        assert_eq!(press(&mut ui, Tap::Set(main, 36)), None);
        assert_eq!(press(&mut ui, Tap::Set(main, 35)), Some(Action::Sound));
        assert_eq!(ui.sound.main, 35);
        let bar = find(&ui, Tap::Slide(main));
        let from = (bar.x, bar.y + 20);
        assert_eq!(ui.drag(from, (1023, 0)), Some(Action::Sound));
        assert_eq!(ui.sound.main, 36);
        assert_eq!(ui.drag(from, (1023, 0)), None);
        assert_eq!(ui.drag(from, (0, 0)), Some(Action::Sound));
        assert_eq!(ui.sound.main, 0);
        // A finger that came down elsewhere does nothing.
        assert_eq!(ui.drag((10, 590), from), None);
        ui.found.mixer = false;
        assert!(!offers(&ui, Tap::Slide(main)));

        ui.page = Page::Display;
        *ui.light.as_mut().unwrap().level_mut() = 2;
        let darker = Tap::Set(Dial::Brightness, 1);
        assert_eq!(press(&mut ui, darker), Some(Action::Light));
        assert_eq!(press(&mut ui, Tap::Set(Dial::Brightness, 0)), None);
        assert_eq!(ui.light.unwrap().level(), 1);
        assert_eq!(press(&mut ui, Tap::Night), Some(Action::Light));
        assert!(ui.light.unwrap().night);
    }

    #[test]
    fn night_mode_comes_with_the_sun_and_can_be_overruled() {
        let mut ui = full();
        ui.page = Page::Display;
        let night = |ui: &Ui| ui.light.unwrap().night;
        assert!(!ui.follow(), "without a clock");
        // 28 December 2026, 22:00
        ui.clock = Clock::new(1_798_491_600);
        assert!(ui.follow() && night(&ui));
        let dim = Tap::Set(Dial::Brightness, 2);
        assert_eq!(press(&mut ui, dim), Some(Action::Light));
        assert_eq!(press(&mut ui, Tap::Night), Some(Action::Light));
        assert!(!ui.follow() && !night(&ui));
        assert_eq!(ui.light.unwrap().level(), 9);
        // Off and on again looks at the sun.
        press(&mut ui, Tap::Automatic);
        assert!(!night(&ui));
        press(&mut ui, Tap::Automatic);
        assert!(night(&ui));
        assert_eq!(ui.light.unwrap().level(), 2);
        ui.light = None;
        assert!(!offers(&ui, Tap::Automatic));
    }

    #[test]
    fn the_transmitter_only_tests_while_it_is_on() {
        let mut ui = full();
        ui.page = Page::Radio;
        let chime = Tap::Do(Action::Chime(Output::Radio));
        assert!(!offers(&ui, chime));
        assert_eq!(press(&mut ui, Tap::Transmit), Some(Action::Sound));
        assert!(ui.sound.transmit);
        assert_eq!(press(&mut ui, chime), Some(Action::Chime(Output::Radio)));
        let up = Tap::Set(Dial::Channel, 186);
        assert_eq!(press(&mut ui, up), Some(Action::Sound));
        assert_eq!(ui.frequency().bytes(), b"106.1");
        ui.sound.channel = 5;
        assert_eq!(ui.frequency().bytes(), b"88.0");
        ui.found.transmitter = false;
        assert!(!offers(&ui, Tap::Transmit));
    }

    #[test]
    fn android_auto_needs_its_receiver() {
        let mut ui = full();
        press(&mut ui, Tap::Project);
        assert!(ui.phone.requested);
        press(&mut ui, Tap::Go(Page::Phone));
        let toggle = Tap::Do(Action::TogglePhone);
        assert_eq!(press(&mut ui, toggle), Some(Action::TogglePhone));
        ui.phone.snapshot(b"");
        assert!(!offers(&ui, toggle));
        ui.phone.receiver = Receiver::NeedsCertificate;
        for page in [Page::Home, Page::Phone] {
            ui.page = page;
            assert!(!offers(&ui, Tap::Project));
        }
    }

    #[test]
    fn an_update_needs_a_newer_release_and_a_network() {
        let mut ui = full();
        ui.page = Page::System;
        let open = Tap::Go(Page::Update);
        let install = Tap::Do(Action::Install);
        assert_eq!(press(&mut ui, open), Some(Action::Search));
        assert!(!offers(&ui, install));
        ui.release = Release::found(b"0.2");
        assert_eq!(press(&mut ui, install), Some(Action::Install));
        // Opening the page again keeps what was found.
        ui.page = Page::System;
        assert_eq!(press(&mut ui, open), None);
        ui.release = Release::Installing(3);
        assert!(!offers(&ui, install));
        ui.release = Release::found(b"0.2");
        ui.wifi.ip = None;
        assert!(!offers(&ui, install));
        ui.release = Release::Unknown;
        ui.page = Page::System;
        assert_eq!(press(&mut ui, open), None);
        assert!(offers(&ui, Tap::Go(Page::Wifi)));
    }

    #[test]
    fn a_card_runs_only_when_it_holds_a_build() {
        let mut ui = full();
        ui.page = Page::Card;
        let run = Tap::Do(Action::RunCard);
        assert_eq!(press(&mut ui, run), Some(Action::RunCard));
        ui.found.card = false;
        assert!(!offers(&ui, run));
    }
}
