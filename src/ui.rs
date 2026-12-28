//! Pages, and what a touch does on them.
use crate::clock::Clock;
use crate::draw::{BASE, BODY, BUTTON, Canvas, Color, MINT, SMALL, SOFT, TIMER, TITLE, WHITE};
use crate::phone::{Phone, Receiver};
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
    Display,
    System,
    /// Shows where the panel sees a finger.
    Touch,
    /// Runs a build from an SD card.
    Card,
    Restart,
}

/// What the settings list on the left.
pub const SECTIONS: [(Page, &[u8]); 5] = [
    (Page::Phone, b"Android Auto"),
    (Page::Wifi, b"Wi-Fi"),
    (Page::Sound, b"Sound"),
    (Page::Display, b"Display"),
    (Page::System, b"System"),
];

/// Work for the device.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Action {
    Wifi(Job),
    /// Apply this output's level.
    Volume(usize),
    /// Play a test sound on this output only.
    Chime(usize),
    /// Apply brightness and night mode.
    Light,
    TogglePhone,
    RunCard,
    Restart,
}

/// A level someone can set.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Dial {
    Volume(usize),
    Brightness,
}

impl Dial {
    pub fn max(self) -> u8 {
        match self {
            Self::Volume(i) => OUTPUTS.get(i).map_or(1, |o| o.max),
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

pub struct Output {
    pub label: &'static [u8],
    /// Sound card, volume control and its channels.
    #[cfg_attr(not(target_arch = "arm"), expect(dead_code, reason = "device only"))]
    pub card: &'static core::ffi::CStr,
    #[cfg_attr(not(target_arch = "arm"), expect(dead_code, reason = "device only"))]
    pub control: &'static [u8],
    #[cfg_attr(not(target_arch = "arm"), expect(dead_code, reason = "device only"))]
    pub channels: u32,
    pub max: u8,
    /// The factory's level, used until something is saved.
    #[cfg_attr(not(target_arch = "arm"), expect(dead_code, reason = "device only"))]
    pub preset: u8,
}

pub const OUTPUTS: [Output; 3] = [
    Output {
        label: b"Speaker",
        card: c"V831 Audio Codec",
        control: b"Line Out Playback Volume",
        channels: 1,
        max: 31,
        preset: 26,
    },
    Output {
        label: b"Output 1",
        card: c"ES8388",
        control: b"Output 1 Playback Volume",
        channels: 2,
        max: 36,
        preset: 30,
    },
    Output {
        label: b"Output 2",
        card: c"ES8388",
        control: b"Output 2 Playback Volume",
        channels: 2,
        max: 36,
        preset: 30,
    },
];

pub struct Ui {
    pub page: Page,
    pub clock: Option<Clock>,
    pub wifi: Network,
    pub phone: Phone,
    /// Levels of the outputs that exist.
    pub volume: [Option<u8>; OUTPUTS.len()],
    /// The output that plays the test sound.
    pub chime: Option<usize>,
    /// From 1 to 10, if the backlight can be set.
    pub brightness: Option<u8>,
    pub night: bool,
    pub version: Option<Name>,
    /// Where the finger is on the touch test.
    pub point: Option<(i32, i32)>,
    /// The SD card holds a build.
    pub card: bool,
}

impl Default for Ui {
    fn default() -> Self {
        Self {
            page: Page::Home,
            clock: None,
            wifi: Network::default(),
            phone: Phone::default(),
            volume: [None; OUTPUTS.len()],
            chime: None,
            brightness: None,
            night: false,
            version: None,
            point: None,
            card: false,
        }
    }
}

impl Ui {
    pub fn paint(&self, frame: &mut [Color]) {
        self.show(&mut View::Paint(Canvas(frame)));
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
                let lost = network.ip.is_none() && network.is_empty() && !network.busy;
                return (page == Page::Wifi && lost).then_some(Action::Wifi(Job::Scan));
            }
            Tap::Do(action) => return Some(action),
            Tap::Set(dial, level) => return self.set(dial, level),
            Tap::Slide(dial) => return self.slide(dial, area, x),
            Tap::Night => {
                self.night = !self.night;
                return Some(Action::Light);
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
            Dial::Volume(i) => (self.volume.get_mut(i)?, level, Action::Volume(i)),
            // Never so dark that nobody finds the way back.
            Dial::Brightness => (&mut self.brightness, level.max(1), Action::Light),
        };
        let changed = now.is_some_and(|now| now != level);
        changed.then(|| {
            *now = Some(level);
            action
        })
    }

    fn show(&self, v: &mut View<'_>) {
        if let Some(name) = self.wifi.edit {
            self.wifi.keyboard(v, name);
            return;
        }
        match self.page {
            Page::Home => self.home(v),
            Page::Touch => self.touch(v),
            Page::Card => self.card(v),
            Page::Restart => Self::restart(v),
            section => self.settings(v, section),
        }
    }

    fn home(&self, v: &mut View<'_>) {
        v.draw(|c| {
            scene::paint(c);
            icons::mountains(c, 77, 58, MINT);
            c.text(&BODY, 113, 67, b"car.rs", WHITE);
        });
        if let Some(clock) = self.clock {
            v.text(&TIMER, 50, 250, clock.time().bytes(), WHITE);
            v.text(&BODY, 57, 300, clock.date().bytes(), SOFT);
        } else {
            v.text(&TITLE, 55, 226, b"Hello", WHITE);
            v.text(&BODY, 57, 274, b"The time comes with Wi-Fi", SOFT);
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
        // Spaces make room for the icons.
        v.button(area(56, 452, 296, 88), b"     Android Auto", look, tap);
        v.draw(|c| icons::arrow(c, 106, 496, front));
        let settings = Tap::Go(Page::Phone);
        v.button(
            area(376, 452, 220, 88),
            b"     Settings",
            Look::Plain,
            settings,
        );
        v.draw(|c| icons::sliders(c, 426, 496, WHITE));
        v.corner(self.wifi.ip.is_some(), self.brightness.map(|_| self.night));
    }

    /// One line about the phone, if there is something to say.
    const fn phone_state(&self) -> Option<(Color, &'static [u8])> {
        let phone = &self.phone;
        Some(if phone.requested {
            (AMBER, b"Android Auto starts as soon as Wi-Fi is free")
        } else if phone.error {
            (AMBER, b"Something went wrong, please try again")
        } else if phone.connected.is_some() {
            (MINT, b"Your phone is here")
        } else if phone.selected.is_some() {
            (SOFT, b"Waiting for your phone")
        } else {
            return None;
        })
    }

    fn settings(&self, v: &mut View<'_>, section: Page) {
        v.draw(|c| {
            c.0.fill(BASE);
            c.text(&TITLE, 112, 72, b"Settings", WHITE);
            c.card(304, 112, 696, 464, 28, PANEL);
        });
        v.back(Page::Home);
        v.corner(self.wifi.ip.is_some(), self.brightness.map(|_| self.night));
        for (y, (page, label)) in (112..).step_by(95).zip(SECTIONS) {
            v.draw(|c| {
                let here = page == section;
                let back = if here { BUTTON } else { BASE };
                let colour = if here { MINT } else { SOFT };
                c.card(24, y, 256, 84, 24, back);
                let (x, y) = (62, y + 42);
                match page {
                    Page::Phone => icons::arrow(c, x, y, colour),
                    Page::Wifi => icons::wifi(c, x, y, colour),
                    Page::Sound => icons::sound(c, x, y, colour),
                    Page::Display => icons::sun(c, x, y, colour),
                    _ => icons::sliders(c, x, y, colour),
                }
                c.text(&BODY, 98, y + 9, label, if here { WHITE } else { SOFT });
            });
            v.touch(area(24, y, 256, 84), Tap::Go(page));
        }
        match section {
            Page::Wifi => self.wifi.show(v),
            Page::Sound => self.sound(v),
            Page::Display => self.display(v),
            Page::System => self.system(v),
            _ => self.android_auto(v),
        }
    }

    fn android_auto(&self, v: &mut View<'_>) {
        match self.phone.receiver {
            Receiver::Ready => {}
            Receiver::Missing => {
                v.row(
                    120,
                    b"Not installed",
                    b"This system has no Android Auto program.",
                );
                return;
            }
            Receiver::NeedsCertificate => {
                v.row(
                    120,
                    b"Certificate missing",
                    b"Phones only talk to a display with a head unit certificate.",
                );
                return;
            }
        }
        let target = self.phone.target();
        let state: &[u8] = match (self.phone.connected, target) {
            (Some(_), _) => b"Connected over Bluetooth",
            (None, Some(_)) => b"Not nearby",
            _ => b"Open Android Auto to pair one, or bring a paired phone",
        };
        v.row(
            120,
            if target.is_some() {
                b"Your phone"
            } else {
                b"No phone"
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
                b"Start by itself",
                b"Whenever this phone is nearby",
                on,
                toggle,
            );
        } else {
            v.row(
                236,
                b"Start by itself",
                b"Available once a phone is connected",
            );
        }
        v.rule(344);
        v.button(
            area(LEFT, 376, 340, 72),
            b"Open Android Auto",
            Look::Primary,
            Tap::Project,
        );
        v.text(
            &SMALL,
            LEFT,
            492,
            b"To come back, hold three fingers on the screen.",
            SOFT,
        );
        if self.phone.requested || self.phone.error {
            let (colour, text) = self.phone_state().unwrap_or((SOFT, b""));
            v.text(&SMALL, LEFT, 530, text, colour);
        }
    }

    fn sound(&self, v: &mut View<'_>) {
        for (i, (output, level)) in OUTPUTS.iter().zip(self.volume).enumerate() {
            let y = 118 + i32::try_from(i).unwrap_or(0) * 152;
            if i > 0 {
                v.rule(y);
            }
            v.text(&BODY, LEFT, y + 48, output.label, WHITE);
            let Some(level) = level else {
                v.text(&SMALL, LEFT, y + 90, b"Not available", SOFT);
                continue;
            };
            v.draw(|c| {
                let mut text = Line::default();
                text.number(u32::from(level) * 100 / u32::from(output.max));
                text.add(b" %");
                c.text(&SMALL, LEFT + 130, y + 47, text.bytes(), SOFT);
            });
            let test = area(RIGHT - 130, y + 14, 130, 52);
            match self.chime {
                Some(playing) if playing == i => {
                    v.draw(|c| c.center(&BODY, test.x + 65, y + 49, b"Playing", MINT));
                }
                Some(_) => {}
                None => v.button(test, b"Test", Look::Plain, Tap::Do(Action::Chime(i))),
            }
            v.slider(y + 80, Dial::Volume(i), level);
        }
    }

    fn display(&self, v: &mut View<'_>) {
        if let Some(level) = self.brightness {
            v.row(116, b"Brightness", b"");
            v.slider(180, Dial::Brightness, level);
            v.rule(264);
            let detail = b"Darker, also in Android Auto";
            v.switch(272, b"Night mode", detail, self.night, Tap::Night);
            v.rule(380);
        }
        v.row(
            388,
            b"Touch test",
            b"Shows where the screen feels your finger",
        );
        let open = area(RIGHT - 130, 412, 130, 60);
        v.button(open, b"Open", Look::Plain, Tap::Go(Page::Touch));
    }

    fn system(&self, v: &mut View<'_>) {
        let version = self.version.unwrap_or_default();
        v.row(116, b"Version", version.bytes());
        v.rule(224);
        let title = b"SSH over Wi-Fi";
        match (&self.wifi, self.wifi.ip) {
            (Network { busy: true, .. }, _) => v.row(230, title, self.wifi.status),
            (Network { ssh: true, .. }, _) => {
                let close = Tap::Do(Action::Wifi(Job::CloseSsh));
                v.switch(
                    230,
                    title,
                    b"Port 2222, keys only, until the next start",
                    true,
                    close,
                );
            }
            (_, Some(_)) => {
                let open = Tap::Do(Action::Wifi(Job::OpenSsh));
                v.switch(230, title, b"To update without a cable", false, open);
            }
            _ => v.row(230, title, b"Needs a Wi-Fi connection. USB always works."),
        }
        v.rule(338);
        v.row(344, b"SD card", b"Try a build from a card");
        let right = |y| area(RIGHT - 130, y, 130, 60);
        v.button(right(366), b"Open", Look::Plain, Tap::Go(Page::Card));
        v.rule(452);
        v.row(458, b"Restart", b"Takes half a minute");
        v.button(right(480), b"Restart", Look::Plain, Tap::Go(Page::Restart));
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
        Self::dialog(v, b"Touch test", Page::Display);
        v.draw(|c| {
            for y in (144..600).step_by(48) {
                for x in (32..1024).step_by(48) {
                    c.dot(x, y, 1, 0x0032_5464);
                }
            }
            let Some((x, y)) = self.point else {
                c.center(&BODY, 512, 320, b"Touch or drag anywhere", WHITE);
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
        Self::dialog(v, b"SD card", Page::System);
        let lines: [&[u8]; 2] = if self.card {
            [
                b"The card holds a build of car-rs.",
                b"It runs with all rights. Only start your own.",
            ]
        } else {
            [
                b"Waiting for a card with a build.",
                b"Copy car-rs to the top level of a FAT32 card and insert it.",
            ]
        };
        for (y, line) in (190..).step_by(44).zip(lines) {
            v.text(&BODY, 112, y, line, SOFT);
        }
        if self.card && !self.wifi.busy {
            let run = Tap::Do(Action::RunCard);
            v.button(area(112, 300, 220, 72), b"Run it", Look::Primary, run);
        }
    }

    fn restart(v: &mut View<'_>) {
        Self::dialog(v, b"Restart now?", Page::System);
        v.text(
            &BODY,
            112,
            190,
            b"The display is back in half a minute.",
            SOFT,
        );
        let restart = Tap::Do(Action::Restart);
        v.button(area(112, 256, 220, 72), b"Restart", Look::Primary, restart);
        v.button(
            area(356, 256, 220, 72),
            b"Cancel",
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
            volume: [Some(31), Some(25), Some(0)],
            brightness: Some(8),
            card: true,
            ..Ui::default()
        };
        ui.phone.receiver = Receiver::Ready;
        ui.phone.snapshot(b"12:34:56:78:9A:BC");
        ui.wifi.ip = Name::new(b"192.0.2.1");
        ui.wifi.saved = Name::new(b"Home");
        ui.wifi.results(b"One\nTwo\nThree\nFour\nFive");
        ui
    }

    const PAGES: [Page; 9] = [
        Page::Home,
        Page::Phone,
        Page::Wifi,
        Page::Sound,
        Page::Display,
        Page::System,
        Page::Touch,
        Page::Card,
        Page::Restart,
    ];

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
        ui.wifi.edit = Name::new(b"Home");
        (0..8).for_each(|_| ui.wifi.password.push(b'x'));
        check(&ui, "keyboard");
    }

    #[test]
    fn every_page_paints_and_leads_home() {
        let mut frame = vec![0; W * H];
        for mut ui in [Ui::default(), full()] {
            for page in PAGES {
                ui.page = page;
                ui.paint(&mut frame);
                for _ in 0..2 {
                    ui.tap(56, 56);
                }
                assert_eq!(ui.page, Page::Home, "{page:?}");
            }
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
        // Already at its highest level
        assert_eq!(press(&mut ui, Tap::Set(Dial::Volume(0), 31)), None);
        let step = Tap::Set(Dial::Volume(1), 24);
        assert_eq!(press(&mut ui, step), Some(Action::Volume(1)));
        assert_eq!(ui.volume[1], Some(24));
        let bar = |ui: &Ui| {
            let slide = Tap::Slide(Dial::Volume(1));
            controls(ui).iter().find(|(_, t)| *t == slide).unwrap().0
        };
        let from = (bar(&ui).x, bar(&ui).y + 20);
        assert_eq!(ui.drag(from, (1023, 0)), Some(Action::Volume(1)));
        assert_eq!(ui.volume[1], Some(36));
        assert_eq!(ui.drag(from, (1023, 0)), None);
        assert_eq!(ui.drag(from, (0, 0)), Some(Action::Volume(1)));
        assert_eq!(ui.volume[1], Some(0));
        // A finger that came down elsewhere does nothing.
        assert_eq!(ui.drag((10, 590), from), None);
        ui.volume[1] = None;
        assert!(!offers(&ui, Tap::Slide(Dial::Volume(1))));

        ui.page = Page::Display;
        ui.brightness = Some(2);
        let darker = Tap::Set(Dial::Brightness, 1);
        assert_eq!(press(&mut ui, darker), Some(Action::Light));
        assert_eq!(press(&mut ui, Tap::Set(Dial::Brightness, 0)), None);
        assert_eq!(ui.brightness, Some(1));
        assert_eq!(press(&mut ui, Tap::Night), Some(Action::Light));
        assert!(ui.night);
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
    fn a_card_runs_only_when_it_holds_a_build() {
        let mut ui = full();
        ui.page = Page::Card;
        let run = Tap::Do(Action::RunCard);
        assert_eq!(press(&mut ui, run), Some(Action::RunCard));
        ui.card = false;
        assert!(!offers(&ui, run));
    }
}
