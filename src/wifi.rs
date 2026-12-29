//! The Wi-Fi settings and the keyboard for passwords. Only the device backend
//! talks to the network.
use crate::draw::{BASE, BODY, BUTTON, Canvas, MINT, SMALL, SOFT, WHITE};
use crate::icons;
use crate::language::{Both, Language};
use crate::text::Name;
use crate::ui::{Action, Tap};
use crate::view::{LEFT, Look, RIGHT, View, area};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Job {
    Scan,
    Join,
    Reconnect,
    Disconnect,
    OpenSsh,
    CloseSsh,
}

/// Networks shown at once.
const SHOWN: usize = 4;

#[derive(Default)]
pub struct Network {
    /// What a scan found, filled from the front.
    found: [Option<Name>; 24],
    first: usize,
    /// How the last job went, or what the current one does.
    pub status: Both,
    pub ip: Option<Name>,
    pub saved: Option<Name>,
    pub busy: bool,
    /// SSH also listens on Wi-Fi.
    pub ssh: bool,
    /// The network whose password is being typed.
    pub edit: Option<Name>,
    pub password: Password,
}

/// Wiped when it goes away.
pub struct Secret<const N: usize> {
    bytes: [u8; N],
    len: usize,
}

impl<const N: usize> Default for Secret<N> {
    fn default() -> Self {
        Self {
            bytes: [0; N],
            len: 0,
        }
    }
}

impl<const N: usize> Secret<N> {
    pub fn add(&mut self, text: &[u8]) {
        for &byte in text {
            if let Some(free) = self.bytes.get_mut(self.len) {
                *free = byte;
                self.len += 1;
            }
        }
    }

    /// Lets `read` fill it and tell how much there is.
    #[cfg(target_arch = "arm")]
    pub fn fill(&mut self, read: impl FnOnce(&mut [u8]) -> usize) -> &[u8] {
        self.len = read(&mut self.bytes);
        self.bytes()
    }

    pub fn bytes(&self) -> &[u8] {
        self.bytes.get(..self.len).unwrap_or_default()
    }
}

impl<const N: usize> Drop for Secret<N> {
    fn drop(&mut self) {
        for byte in &mut self.bytes {
            // SAFETY: a plain write to our own byte, which the compiler may not
            // leave out although nobody reads it again.
            unsafe { core::ptr::write_volatile(byte, 0) }
        }
    }
}

const ENGLISH: [&[u8; 10]; 4] = [b"1234567890", b"qwertyuiop", b"asdfghjkl.", b"zxcvbnm-_@"];
const GERMAN: [&[u8; 10]; 4] = [b"1234567890", b"qwertzuiop", b"asdfghjkl.", b"yxcvbnm-_@"];
const SYMBOLS: [&[u8; 10]; 4] = [b"!@#$%^&*()", b"~`|\\/:;?\"'", b"+-=_,.<>[]", b"{}01234567"];

#[derive(Default)]
pub struct Password {
    typed: Secret<63>,
    pub shift: bool,
    pub symbols: bool,
}

impl Password {
    const fn keys(&self, language: Language) -> [&'static [u8; 10]; 4] {
        match language {
            _ if self.symbols => SYMBOLS,
            Language::English => ENGLISH,
            Language::German => GERMAN,
        }
    }

    pub fn push(&mut self, key: u8) {
        self.typed.add(&[key]);
    }

    pub const fn erase(&mut self) {
        self.typed.len = self.typed.len.saturating_sub(1);
    }

    /// WPA2 asks for at least eight characters.
    const fn is_complete(&self) -> bool {
        self.typed.len >= 8
    }

    /// An entry for `wpa_supplicant`.
    #[cfg(any(target_arch = "arm", test))]
    pub fn profile(&self, name: Name) -> Option<Secret<200>> {
        if !self.is_complete() {
            return None;
        }
        let mut out = Secret::default();
        out.add(b"network={\n ssid=");
        for &byte in name.bytes() {
            for digit in [byte >> 4, byte & 15] {
                out.add(&[digit + if digit < 10 { b'0' } else { b'a' - 10 }]);
            }
        }
        // wpa_supplicant takes all bytes between the first and final quotes.
        // The on-screen keys cannot insert newlines, control bytes or NULs.
        out.add(b"\n psk=\"");
        out.add(self.typed.bytes());
        out.add(b"\"\n key_mgmt=WPA-PSK\n}\n");
        Some(out)
    }
}

/// The network's name in an entry for `wpa_supplicant`.
#[cfg(any(target_arch = "arm", test))]
pub fn saved_name(profile: &[u8]) -> Option<Name> {
    let mut lines = profile.split(|&b| b == b'\n').map(<[u8]>::trim_ascii);
    let value = lines.find_map(|line| line.strip_prefix(b"ssid="))?;
    if let Some(quoted) = value.strip_prefix(b"\"") {
        return Name::new(quoted.strip_suffix(b"\"")?);
    }
    let mut name = Secret::<32>::default();
    let (pairs, []) = value.as_chunks::<2>() else {
        return None;
    };
    for pair in pairs {
        let digits = core::str::from_utf8(pair).ok()?;
        name.add(&[u8::from_str_radix(digits, 16).ok()?]);
    }
    Name::new(name.bytes())
}

impl Network {
    /// Takes the names of a scan, one per line.
    pub fn results(&mut self, scan: &[u8]) {
        self.found = Default::default();
        self.first = 0;
        for line in scan.split(|&v| v == b'\n') {
            // wpa_cli escapes arbitrary bytes. Never join a literal escape.
            let name = Name::new(line).filter(|_| !line.contains(&b'\\'));
            if name.is_none() || self.found.contains(&name) {
                continue;
            }
            let Some(free) = self.found.iter_mut().find(|n| n.is_none()) else {
                break;
            };
            *free = name;
        }
    }

    pub fn is_empty(&self) -> bool {
        self.found.iter().all(Option::is_none)
    }

    fn count(&self) -> usize {
        self.found.iter().flatten().count()
    }

    pub fn more(&mut self) {
        self.first += SHOWN;
        if self.first >= self.count() {
            self.first = 0;
        }
    }

    pub fn cancel(&mut self) {
        self.password = Password::default();
        self.edit = None;
    }

    pub fn show(&self, v: &mut View<'_>, language: Language) {
        let t = |english, german| language.of(Both(english, german));
        let status = language.of(self.status);
        let (title, detail): (&[u8], &[u8]) = match (&self.ip, &self.saved) {
            (Some(ip), Some(saved)) => (saved.bytes(), ip.bytes()),
            (Some(ip), None) => (t("Connected", "Verbunden"), ip.bytes()),
            (None, _) => (t("Not connected", "Nicht verbunden"), status),
        };
        v.row(120, title, if self.busy { status } else { detail });
        let right = area(RIGHT - 190, 144, 190, 60);
        match (self.busy, self.ip, self.saved) {
            (true, ..) => {}
            (_, Some(_), _) => v.button(
                right,
                t("Disconnect", "Trennen"),
                Look::Plain,
                Tap::Do(Action::Wifi(Job::Disconnect)),
            ),
            (_, None, Some(_)) => v.button(
                right,
                t("Reconnect", "Verbinden"),
                Look::Plain,
                Tap::Do(Action::Wifi(Job::Reconnect)),
            ),
            _ => {}
        }
        v.rule(228);
        if self.is_empty() {
            let hint: &[u8] = if self.busy {
                t("One moment", "Einen Moment")
            } else {
                t(
                    "Scan to see the networks nearby",
                    "Suche nach Netzwerken in der Nähe",
                )
            };
            v.draw(|c| c.center(&BODY, i32::midpoint(LEFT, RIGHT), 360, hint, SOFT));
        }
        let shown = self.found.iter().flatten().skip(self.first).take(SHOWN);
        for (y, name) in (232..).step_by(62).zip(shown) {
            v.draw(|c| {
                icons::wifi(c, LEFT + 20, y + 31, SOFT);
                c.text(&BODY, LEFT + 60, y + 40, name.bytes(), WHITE);
                icons::chevron(c, RIGHT - 12, y + 31, SOFT);
            });
            // Not while a job uses the same files.
            if !self.busy {
                v.touch(area(LEFT, y + 5, RIGHT - LEFT, 52), Tap::Edit(*name));
            }
        }
        if !self.busy {
            v.button(
                area(LEFT, 496, 160, 60),
                t("Scan", "Suchen"),
                Look::Plain,
                Tap::Do(Action::Wifi(Job::Scan)),
            );
        }
        if self.count() > SHOWN {
            let more = area(RIGHT - 160, 496, 160, 60);
            v.button(more, t("More", "Mehr"), Look::Plain, Tap::More);
        }
    }

    pub fn keyboard(&self, v: &mut View<'_>, name: Name, language: Language) {
        let t = |english, german| language.of(Both(english, german));
        let typed = self.password.typed.bytes();
        v.draw(|c| {
            c.0.fill(BASE);
            c.text(&SMALL, 40, 44, t("Password for", "Passwort für"), SOFT);
            c.text(&BODY, 40, 82, name.bytes(), WHITE);
            // Only the last character shows, to check what was hit.
            if let Some((last, rest)) = typed.split_last() {
                let mut x = 40;
                for _ in rest {
                    c.dot(x + 4, 111, 3, MINT);
                    x += 13;
                }
                c.text(&BODY, x, 121, &[*last], MINT);
            }
        });
        v.button(
            area(828, 34, 160, 60),
            t("Cancel", "Abbrechen"),
            Look::Plain,
            Tap::Cancel,
        );
        for (y, row) in (136..).step_by(84).zip(self.password.keys(language)) {
            for (x, key) in (32..).step_by(96).zip(row) {
                let key = if self.password.shift {
                    key.to_ascii_uppercase()
                } else {
                    *key
                };
                v.draw(|c| label(c, (x + 4, y, 88), &[key], false));
                v.touch(area(x + 5, y + 5, 86, 74), Tap::Key(key));
            }
        }
        let symbols: &[u8] = if self.password.symbols {
            b"ABC"
        } else {
            b"#+="
        };
        for (x, w, name, on, tap) in [
            (36, 130, &b"Shift"[..], self.password.shift, Tap::Shift),
            (182, 126, symbols, false, Tap::Symbols),
            (324, 256, t("Space", "Leertaste"), false, Tap::Key(b' ')),
            (596, 144, t("Delete", "Löschen"), false, Tap::Erase),
        ] {
            v.draw(|c| label(c, (x, 490, w), name, on));
            v.touch(area(x, 490, w, 76), tap);
        }
        let ready = self.password.is_complete();
        v.draw(|c| label(c, (756, 490, 232), t("Join", "Verbinden"), ready));
        if ready {
            v.touch(area(756, 490, 232, 76), Tap::Do(Action::Wifi(Job::Join)));
        }
    }
}

fn label(c: &mut Canvas<'_>, (x, y, w): (i32, i32, i32), text: &[u8], on: bool) {
    let (back, front) = if on { (MINT, BASE) } else { (BUTTON, WHITE) };
    c.card(x, y, w, 76, 18, back);
    c.center(&BODY, x + w / 2, y + 47, text, front);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scans_skip_escapes_and_repetitions() {
        let mut wifi = Network::default();
        wifi.results(b"\nA$B\nA$B\nBad\\x00\n");
        assert_eq!(wifi.count(), 1);
        let many: Vec<_> = (0..40).map(|i| format!("net {i}\n")).collect();
        wifi.results(many.concat().as_bytes());
        assert_eq!(wifi.count(), 24);
        for _ in 0..5 {
            wifi.more();
        }
        assert_eq!(wifi.first, 20);
        wifi.more();
        assert_eq!(wifi.first, 0);
    }

    #[test]
    fn profiles_keep_untrusted_text_out_of_the_syntax() {
        let name = Name::new(b"A$B").unwrap();
        let mut password = Password::default();
        for key in b"a$# \"12" {
            password.push(*key);
        }
        assert!(password.profile(name).is_none());
        password.push(b'3');
        password.push(b'x');
        password.erase();
        let profile = password.profile(name).unwrap();
        assert_eq!(
            profile.bytes(),
            b"network={\n ssid=412442\n psk=\"a$# \"123\"\n key_mgmt=WPA-PSK\n}\n"
        );
        assert_eq!(saved_name(profile.bytes()), Some(name));
        let quoted = b"network={\n\tssid=\"Some \"net\"\n\tpsk=x\n}";
        assert_eq!(saved_name(quoted), Name::new(b"Some \"net"));
        for bad in [&b""[..], b"ssid=4", b"ssid=zz", b"ssid=\"x", b"ssid=0a"] {
            assert!(saved_name(bad).is_none());
        }
    }

    #[test]
    fn the_longest_profile_fits() {
        let mut password = Password::default();
        (0..70).for_each(|_| password.push(b'"'));
        let profile = password.profile(Name::new(&[b'n'; 32]).unwrap()).unwrap();
        assert!(profile.bytes().ends_with(b"\"\n key_mgmt=WPA-PSK\n}\n"));
    }

    #[test]
    fn every_printable_ascii_key_is_available() {
        for letters in [ENGLISH, GERMAN] {
            let rows = letters.into_iter().chain(SYMBOLS).flatten();
            let keys: Vec<_> = rows
                .flat_map(|k| [*k, k.to_ascii_uppercase()])
                .chain(*b" ")
                .collect();
            assert!((b' '..=b'~').all(|key| keys.contains(&key)));
        }
    }
}
