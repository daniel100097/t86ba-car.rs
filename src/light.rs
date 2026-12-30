//! Brightness and night mode, and how they are saved.

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Light {
    /// Brightness from 1 to 10, by day and in night mode.
    day: u8,
    dim: u8,
    pub night: bool,
    /// Night mode follows the sun.
    pub automatic: bool,
    /// Whether it was dark outside at the last look.
    dark: Option<bool>,
}

impl Default for Light {
    fn default() -> Self {
        Self {
            day: 9,
            dim: 1,
            night: false,
            automatic: true,
            dark: None,
        }
    }
}

impl Light {
    /// The brightness in use.
    pub const fn level(self) -> u8 {
        if self.night { self.dim } else { self.day }
    }

    pub const fn level_mut(&mut self) -> &mut u8 {
        if self.night {
            &mut self.dim
        } else {
            &mut self.day
        }
    }

    pub const fn toggle_automatic(&mut self) {
        self.automatic = !self.automatic;
        self.dark = None;
    }

    /// Switches at sunrise and sunset. In between, a choice by hand stays, even
    /// over a restart. Tells whether night mode changed.
    pub fn follow(&mut self, dark: bool) -> bool {
        if !self.automatic || self.dark == Some(dark) {
            return false;
        }
        self.dark = Some(dark);
        core::mem::replace(&mut self.night, dark) != dark
    }

    #[cfg(any(test, target_arch = "arm"))]
    pub fn to_bytes(self) -> [u8; 5] {
        let dark = self.dark.map_or(2, u8::from);
        let (night, automatic) = (self.night.into(), self.automatic.into());
        [self.day, self.dim, night, automatic, dark]
    }

    /// Earlier versions only saved the first byte.
    #[cfg(any(test, target_arch = "arm"))]
    pub fn from_bytes(saved: &[u8]) -> Self {
        let valid = |level: &u8| (1..=10).contains(level);
        let new = Self::default();
        match *saved {
            [day] if valid(&day) => Self { day, ..new },
            [day, dim, night @ 0..=1, automatic @ 0..=1, dark @ 0..=2]
                if valid(&day) && valid(&dim) =>
            {
                Self {
                    day,
                    dim,
                    night: night == 1,
                    automatic: automatic == 1,
                    dark: (dark < 2).then_some(dark == 1),
                }
            }
            _ => new,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn restart(light: Light) -> Light {
        let again = Light::from_bytes(&light.to_bytes());
        assert_eq!(again, light);
        again
    }

    #[test]
    fn day_and_night_have_a_brightness_each() {
        let mut light = Light::default();
        *light.level_mut() = 7;
        light.night = true;
        assert_eq!(light.level(), 1);
        *light.level_mut() = 3;
        light = restart(light);
        assert_eq!(light.level(), 3);
        light.night = false;
        assert_eq!(light.level(), 7);
    }

    #[test]
    fn a_choice_stays_until_the_sun_rises_or_sets() {
        let mut light = Light::default();
        assert!(!light.follow(false));
        assert!(light.follow(true) && light.night);
        light.night = false;
        light = restart(light);
        assert!(!light.follow(true) && !light.night);
        // The night ended without power, and the next one has begun.
        light.follow(false);
        light = restart(light);
        assert!(light.follow(true) && light.night);
    }

    #[test]
    fn the_sun_only_matters_when_asked_for() {
        let mut light = Light::default();
        light.toggle_automatic();
        light.night = true;
        light = restart(light);
        assert!(!light.follow(false) && light.night);
        light.toggle_automatic();
        assert!(light.follow(false) && !light.night);
    }

    #[test]
    fn understands_earlier_versions_and_nonsense() {
        let old = Light::from_bytes(&[4]);
        assert_eq!((old.level(), old.night, old.automatic), (4, false, true));
        for wrong in [&[][..], &[0], &[11], &[4, 0, 0, 0, 0], &[4, 1, 2, 0, 0]] {
            assert_eq!(Light::from_bytes(wrong), Light::default(), "{wrong:?}");
        }
    }
}
