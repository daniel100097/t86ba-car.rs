//! Updates from GitHub, as the pages show them. The work happens in
//! projection/src/update.rs.
use crate::draw::{BODY, BUTTON, MINT, SMALL, SOFT, WHITE};
use crate::language::{Both, Language};
use crate::text::Line;
use crate::ui::{Action, Page, Tap};
use crate::view::{Look, View, area};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Release {
    #[default]
    Unknown,
    Searching,
    /// Nothing is newer than this system.
    Latest,
    /// The number of a newer one.
    Newer(u32),
    /// How much is done, in percent.
    Installing(u8),
    Failed,
}

impl Release {
    /// What a search printed: a number, or nothing without a newer release.
    pub fn found(printed: &[u8]) -> Self {
        let printed = printed.trim_ascii();
        let number = core::str::from_utf8(printed).map(str::parse);
        match number {
            _ if printed.is_empty() => Self::Latest,
            Ok(Ok(number)) => Self::Newer(number),
            _ => Self::Failed,
        }
    }

    /// What an installation printed so far: one percentage per line.
    pub fn progress(printed: &[u8]) -> Self {
        let lines = printed.split(|&b| b == b'\n').rev();
        let numbers = lines.filter_map(|line| core::str::from_utf8(line).ok()?.parse().ok());
        // The last line may still be incomplete, which makes it too small.
        let highest = numbers.take(2).max();
        Self::Installing(highest.unwrap_or(0).min(100))
    }

    /// Such as "Version 3 is available".
    pub fn news(self, language: Language) -> Option<Line> {
        let Self::Newer(number) = self else {
            return None;
        };
        let mut line = Line::default();
        line.add(b"Version ").number(number);
        line.add(language.of(Both(" is available", " ist da")));
        Some(line)
    }

    /// Below the headline of a page of its own.
    pub fn show(self, v: &mut View<'_>, online: bool, language: Language) {
        let t = |english, german| language.of(Both(english, german));
        let news = self.news(language);
        let search = Tap::Do(Action::Search);
        let again = t("Look again", "Noch einmal suchen");
        let internet = t(
            "Updates come from GitHub over your Wi-Fi.",
            "Updates kommen über dein WLAN von GitHub.",
        );
        let (state, detail, button): (&[u8], &[u8], _) = match self {
            Self::Installing(percent) => {
                let mut text = Line::default();
                text.number(percent.into()).add(b" %");
                v.draw(|c| {
                    c.pill(112, 296, 800, 16, BUTTON);
                    c.pill(112, 296, 16 + 784 * i32::from(percent) / 100, 16, MINT);
                    c.text(&BODY, 112, 360, text.bytes(), WHITE);
                });
                (
                    t(
                        "The update is being installed",
                        "Das Update wird installiert",
                    ),
                    t(
                        "The display restarts by itself. If the power fails, nothing is lost.",
                        "Das Display startet von selbst neu. Fällt der Strom aus, geht nichts verloren.",
                    ),
                    None,
                )
            }
            _ if !online => (
                t("No connection", "Keine Verbindung"),
                internet,
                Some((t("Wi-Fi", "WLAN"), Look::Primary, Tap::Go(Page::Wifi))),
            ),
            Self::Searching => (
                t("Looking for updates", "Suche nach Updates"),
                internet,
                None,
            ),
            Self::Unknown => (
                t("Not checked yet", "Noch nicht nachgesehen"),
                internet,
                Some((t("Look now", "Jetzt suchen"), Look::Primary, search)),
            ),
            Self::Latest => (
                t("Everything is up to date", "Alles ist aktuell"),
                internet,
                Some((again, Look::Plain, search)),
            ),
            Self::Newer(_) => (
                news.as_ref().map_or(&b""[..], Line::bytes),
                t(
                    "Takes about two minutes, then the display restarts.",
                    "Dauert etwa zwei Minuten, danach startet das Display neu.",
                ),
                Some((
                    t("Install", "Installieren"),
                    Look::Primary,
                    Tap::Do(Action::Install),
                )),
            ),
            Self::Failed => (
                t("That did not work", "Das hat nicht geklappt"),
                t(
                    "Check the internet connection. This system stays as it is.",
                    "Prüfe die Internetverbindung. Dieses System bleibt, wie es ist.",
                ),
                Some((t("Try again", "Noch einmal"), Look::Primary, search)),
            ),
        };
        v.text(&BODY, 112, 190, state, WHITE);
        v.text(&SMALL, 112, 230, detail, SOFT);
        if let Some((label, look, tap)) = button {
            v.button(area(112, 280, BODY.width(label) + 80, 72), label, look, tap);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn understands_what_the_program_prints() {
        assert_eq!(Release::found(b""), Release::Latest);
        assert_eq!(Release::found(b"12\n"), Release::Newer(12));
        assert_eq!(Release::found(b"panic"), Release::Failed);
        assert_eq!(Release::found(&[0xff]), Release::Failed);
        assert_eq!(Release::progress(b""), Release::Installing(0));
        assert_eq!(Release::progress(b"1\n2\n47\n"), Release::Installing(47));
        assert_eq!(Release::progress(b"46\n47\n4"), Release::Installing(47));
        assert_eq!(Release::progress(b"99\n100\n"), Release::Installing(100));
    }
}
