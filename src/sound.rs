//! What the sound pages set, and how that is saved.

/// The sockets of the display. Both belong to one chip and carry the same sound.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Output {
    /// The built-in speaker and the AUX socket share a level.
    Main,
    /// The input of the FM transmitter.
    Radio,
}

impl Output {
    /// The highest level the pages offer, of 36. The transmitter distorts loud
    /// music above 21, but quiet sources may need more.
    pub const fn max(self) -> u8 {
        match self {
            Self::Main => 36,
            Self::Radio => 27,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Sound {
    pub main: u8,
    pub radio: u8,
    /// Whether the built-in speaker plays too, and not only the AUX socket.
    pub speaker: bool,
    /// Whether the FM transmitter is on the air.
    pub transmit: bool,
    /// Steps of 0.1 MHz above 87.5 MHz.
    pub channel: u8,
}

impl Default for Sound {
    /// The transmitter starts silent, at the frequency of the factory system.
    fn default() -> Self {
        Self {
            main: 24,
            radio: 21,
            speaker: true,
            transmit: false,
            channel: 185,
        }
    }
}

impl Sound {
    /// Up to 108 MHz, the end of the FM band.
    pub const CHANNELS: u8 = 205;

    /// The carrier in units of 0.1 MHz.
    pub fn frequency(self) -> u16 {
        875 + u16::from(self.channel)
    }

    #[cfg(any(test, target_arch = "arm"))]
    pub fn to_bytes(self) -> [u8; 5] {
        let (speaker, transmit) = (self.speaker.into(), self.transmit.into());
        [self.main, self.radio, speaker, transmit, self.channel]
    }

    /// Anything but a complete and sensible record counts as none.
    #[cfg(any(test, target_arch = "arm"))]
    pub fn from_bytes(saved: &[u8]) -> Option<Self> {
        let &[main, radio, speaker, transmit, channel] = saved else {
            return None;
        };
        let valid = main <= Output::Main.max()
            && radio <= Output::Radio.max()
            && speaker <= 1
            && transmit <= 1
            && channel <= Self::CHANNELS;
        valid.then_some(Self {
            main,
            radio,
            speaker: speaker == 1,
            transmit: transmit == 1,
            channel,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn records_survive_and_damaged_ones_do_not() {
        let sound = Sound {
            transmit: true,
            channel: 3,
            ..Sound::default()
        };
        assert_eq!(Sound::from_bytes(&sound.to_bytes()), Some(sound));
        assert_eq!(sound.frequency(), 878);
        assert_eq!(Sound::default().frequency(), 1060);
        for bad in [
            &[][..],
            &[1, 2, 1, 0],
            &[37, 0, 0, 0, 0],
            &[0, 28, 0, 0, 0],
            &[0, 0, 2, 0, 0],
            &[0, 0, 0, 2, 0],
            &[0, 0, 0, 0, 206],
            &[0; 6],
        ] {
            assert_eq!(Sound::from_bytes(bad), None, "{bad:?}");
        }
    }
}
