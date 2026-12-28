use crate::text::Name;

/// The Android Auto program.
#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub enum Receiver {
    #[default]
    Missing,
    /// Phones ask for the certificate of a head unit.
    NeedsCertificate,
    Ready,
}

/// A saved address is a selector. The Bluetooth daemon must still report that
/// phone as ready. Only a disconnect arms the next automatic start.
#[derive(Default)]
pub struct Phone {
    pub receiver: Receiver,
    pub selected: Option<Name>,
    pub connected: Option<Name>,
    /// Someone pressed the button.
    pub requested: bool,
    launched: bool,
    pub error: bool,
}

impl Phone {
    /// A Bluetooth address in its usual notation.
    pub fn address(text: &[u8]) -> Option<Name> {
        let valid = |(i, b): (usize, &u8)| match i % 3 {
            2 => *b == b':',
            _ => b.is_ascii_hexdigit(),
        };
        if text.len() != 17 || !text.iter().enumerate().all(valid) {
            return None;
        }
        Name::new(text)
    }

    /// Takes the daemon's list of phones that are ready.
    pub fn snapshot(&mut self, phones: &[u8]) {
        let mut valid = phones.split(|&v| v == b'\n').filter_map(Self::address);
        self.connected = match self.selected {
            Some(saved) => valid.find(|n| *n == saved),
            None => valid.next(),
        };
        if self.connected.is_none() {
            self.launched = false;
        }
    }

    /// Whether Android Auto should take over the screen now.
    pub fn launch(&mut self, busy: bool) -> bool {
        let arrived = self.selected.is_some() && self.connected == self.selected;
        let wanted = self.requested || (arrived && !self.launched);
        if self.receiver != Receiver::Ready || busy || !wanted {
            return false;
        }
        self.requested = false;
        self.launched = true;
        true
    }

    /// The phone that automatic start is, or would be, about.
    pub fn target(&self) -> Option<Name> {
        self.selected.or(self.connected)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_matching_phone_triggers_once_per_connection() {
        let id = b"00:11:22:33:44:55";
        let mut phone = Phone {
            receiver: Receiver::Ready,
            ..Phone::default()
        };
        phone.snapshot(id);
        assert!(!phone.launch(false));
        phone.selected = Phone::address(id);
        phone.snapshot(b"00:11:22:33:44:56\ninvalid");
        assert!(!phone.launch(false));
        phone.snapshot(b"00:11:22:33:44:56\n00:11:22:33:44:55\n");
        assert!(!phone.launch(true));
        assert!(phone.launch(false));
        phone.snapshot(id);
        assert!(!phone.launch(false));
        phone.snapshot(b"");
        phone.snapshot(id);
        assert!(phone.launch(false));
    }

    #[test]
    fn a_request_waits_for_the_radio_and_a_receiver() {
        let mut phone = Phone {
            requested: true,
            ..Phone::default()
        };
        assert!(!phone.launch(false));
        phone.receiver = Receiver::Ready;
        assert!(!phone.launch(true));
        assert!(phone.launch(false));
        assert!(!phone.launch(false));
    }
}
