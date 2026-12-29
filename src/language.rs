//! The languages of the display, shared with projection/.

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Language {
    #[default]
    English,
    German,
}

/// A text in English and in German.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Both(pub &'static str, pub &'static str);

impl Language {
    pub const CODES: [(&'static [u8], Self); 2] = [(b"en", Self::English), (b"de", Self::German)];

    /// What was chosen, or else what they speak in the country of the radio.
    pub fn new(saved: &[u8], country: &[u8]) -> Self {
        let mut known = Self::CODES.into_iter();
        if let Some((_, language)) = known.find(|(code, _)| *code == saved.trim_ascii()) {
            return language;
        }
        match country.trim_ascii() {
            b"DE" | b"AT" => Self::German,
            _ => Self::English,
        }
    }

    pub const fn of(self, text: Both) -> &'static [u8] {
        match self {
            Self::English => text.0.as_bytes(),
            Self::German => text.1.as_bytes(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_choice_beats_the_country() {
        assert_eq!(Language::new(b"", b"DE\n"), Language::German);
        assert_eq!(Language::new(b"en\n", b"DE"), Language::English);
        assert_eq!(Language::new(b"de", b"US"), Language::German);
        assert_eq!(Language::new(b"xx", b""), Language::English);
    }
}
