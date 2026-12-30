//! When the sun rises and sets, from the time and a rough position.

/// In tenths of a degree, about 10 km. Sunset moves by less than a minute there.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Place {
    north: i16,
    east: i16,
}

impl Default for Place {
    /// The middle of Germany, half an hour off at most in its corners.
    fn default() -> Self {
        Self {
            north: 512,
            east: 104,
        }
    }
}

// Part of every C library. The display has no standard library with them.
unsafe extern "C" {
    safe fn sin(angle: f64) -> f64;
    safe fn cos(angle: f64) -> f64;
}

impl Place {
    /// Reads what car-projection prints, such as "481 116".
    #[cfg(any(test, target_arch = "arm"))]
    pub fn new(text: &[u8]) -> Option<Self> {
        let text = core::str::from_utf8(text.trim_ascii()).ok()?;
        let (north, east) = text.split_once(' ')?;
        let (north, east) = (north.parse().ok()?, east.parse().ok()?);
        let valid = (-900..=900).contains(&north) && (-1800..=1800).contains(&east);
        valid.then_some(Self { north, east })
    }

    /// Whether the sun is below the horizon. After the approximate solar
    /// coordinates of the US Naval Observatory.
    #[cfg_attr(
        not(target_arch = "arm"),
        expect(
            clippy::suboptimal_flops,
            reason = "the display has no combined operation without the standard library"
        )
    )]
    pub fn is_dark(self, unix: u32) -> bool {
        // Since noon on 1 January 2000.
        let days = f64::from(unix) / 86_400.0 - 10_957.5;
        let angle = |start: f64, daily: f64| (start + daily * days).to_radians();
        let anomaly = angle(357.529, 0.985_600_28);
        let bend = 1.915 * sin(anomaly) + 0.020 * sin(2.0 * anomaly);
        let sun = angle(280.459 + bend, 0.985_647_36);
        let tilt = 23.439_f64.to_radians();
        let north = (f64::from(self.north) / 10.0).to_radians();
        // The direction of this place among the stars.
        let east = angle(280.460_618 + f64::from(self.east) / 10.0, 360.985_647_366);
        let turned = cos(sun) * cos(east) + cos(tilt) * sin(sun) * sin(east);
        let height = sin(north) * sin(tilt) * sin(sun) + cos(north) * turned;
        // The sun has a size, and the air bends its light: 0.833 degrees.
        height < -0.014_538
    }

    /// The next sunrise or sunset, to the minute. Far north there may be none.
    pub fn next(self, unix: u32) -> Option<u32> {
        let dark = self.is_dark(unix);
        let mut minutes = (1..=24 * 60).filter_map(|minute| unix.checked_add(minute * 60));
        minutes.find(|&later| self.is_dark(later) != dark)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn place(text: &str) -> Place {
        Place::new(text.as_bytes()).unwrap()
    }

    /// Checked with the formulas of the NOAA solar calculator.
    #[test]
    fn finds_sunrise_and_sunset() {
        for (at, rise, set) in [
            ("536 100", 1_798_616_210, 1_798_643_297), // Hamburg in winter,
            ("536 100", 1_782_010_200, 1_782_071_617), // in summer
            ("536 100", 1_805_520_198, 1_805_563_967), // and in spring
            ("481 116", 1_798_614_226, 1_798_644_512), // Munich
            ("-339 1512", 1_798_569_950, 1_798_621_741), // Sydney
            ("387 -91", 1_822_372_317, 1_822_414_782), // Lisbon
        ] {
            let place = place(at);
            for (time, dark) in [(rise, false), (set, true)] {
                assert_eq!(place.is_dark(time - 60), !dark, "{at} {time}");
                assert_eq!(place.is_dark(time + 60), dark, "{at} {time}");
                let next = place.next(time - 3600).unwrap();
                assert!(next.abs_diff(time) <= 60, "{at} {time} {next}");
            }
        }
        // Midsummer at the North Cape
        assert_eq!(place("712 258").next(1_782_010_200), None);
        // The clock may be wrong, but nothing may overflow.
        assert_eq!(Place::default().next(u32::MAX), None);
    }

    #[test]
    fn takes_only_places_on_earth() {
        assert_eq!(place("-900 1800\n").north, -900);
        assert_eq!(place("-0 0").north, 0);
        for wrong in [
            "",
            "481",
            "481 1801",
            "901 0",
            "48.1 11.6",
            "NaN 1",
            "1 2 3",
        ] {
            assert_eq!(Place::new(wrong.as_bytes()), None, "{wrong}");
        }
    }
}
