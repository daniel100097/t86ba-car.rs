//! German for the pages. The program itself only knows the English texts, and so
//! does the Bluetooth daemon, which keeps running when the language changes.
use crate::{font::Page, language::Language};

const TEXTS: &[(&str, &str)] = &[
    ("Waiting for your phone", "Warte auf dein Handy"),
    (
        "The connection failed. Is a VPN running on the phone?",
        "Die Verbindung ist gescheitert. Läuft ein VPN auf dem Handy?",
    ),
    (
        "Connection lost, waiting for your phone",
        "Verbindung verloren, warte auf dein Handy",
    ),
    ("Connecting to your phone", "Verbinde mit deinem Handy"),
    ("Paused by your phone", "Von deinem Handy angehalten"),
    ("Pair a phone", "Handy koppeln"),
    ("Stop pairing", "Koppeln beenden"),
    ("Exit", "Beenden"),
    ("Yes, pair", "Ja, koppeln"),
    ("No", "Nein"),
    ("Pairing", "Wird gekoppelt"),
    (
        "Does your phone show the same number?",
        "Zeigt dein Handy dieselbe Nummer?",
    ),
    (
        "Open the Bluetooth settings on your phone",
        "Öffne die Bluetooth-Einstellungen am Handy",
    ),
    (
        "Bluetooth is not available",
        "Bluetooth ist nicht verfügbar",
    ),
    (
        "Cannot save the pairing",
        "Die Kopplung lässt sich nicht speichern",
    ),
    (
        "Pairing failed, please try again",
        "Koppeln gescheitert, bitte noch einmal",
    ),
    (
        "The Wi-Fi network is not ready",
        "Das WLAN ist noch nicht bereit",
    ),
    ("Phone found", "Handy gefunden"),
    (
        "Your phone joins the Wi-Fi network",
        "Dein Handy verbindet sich mit dem WLAN",
    ),
    (
        "Your phone is connected, starting",
        "Dein Handy ist verbunden, es geht los",
    ),
    ("Bluetooth error", "Bluetooth-Fehler"),
];

fn exact(text: &str) -> Option<&'static str> {
    let mut texts = TEXTS.iter();
    texts.find(|(english, _)| *english == text).map(|t| t.1)
}

fn line(text: &str) -> Option<String> {
    if let Some(german) = exact(text) {
        return Some(german.into());
    }
    if let Some(name) = text.strip_prefix("and choose ") {
        return Some(format!("und wähle {name}"));
    }
    let status = text.strip_prefix("Your phone could not connect (")?;
    let (status, _) = status.split_once(')')?;
    Some(format!(
        "Dein Handy kam nicht ins WLAN ({status}). Schalte sein VPN aus."
    ))
}

/// The page as people see it. Its buttons keep their English names inside.
pub fn translate(mut page: Page, language: Language) -> Page {
    if language == Language::German {
        for text in &mut page.lines {
            if let Some(german) = line(text) {
                *text = german;
            }
        }
        page.buttons = page.buttons.map(|name| exact(name).unwrap_or(name));
    }
    page
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_page_and_message_is_translated() {
        let daemon = include_str!("bluetooth/daemon.rs");
        let messages = daemon.split("\"status ").skip(1);
        let messages: Vec<_> = messages.filter_map(|m| m.split('"').next()).collect();
        assert!(messages.len() > 5);
        for text in messages {
            assert!(line(text).is_some(), "{text}");
        }
        for (name, page) in crate::receiver::example_pages() {
            let same = translate(page.clone(), Language::English);
            assert_eq!(same, page);
            let german = translate(page.clone(), Language::German);
            for (from, to) in page.lines.iter().zip(&german.lines) {
                let kept = from == "Android Auto" || from.bytes().all(|b| b.is_ascii_digit());
                assert!(kept || from != to, "{name}: {from}");
            }
            for (from, to) in page.buttons.iter().zip(german.buttons) {
                assert!(from.is_empty() || *from != to, "{name}: {from}");
            }
        }
    }
}
