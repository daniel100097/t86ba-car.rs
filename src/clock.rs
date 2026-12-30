//! Local time without a time zone database.
use crate::language::{Both, Language};
use crate::text::Line;

/// Seconds east of Greenwich in winter. Summer time follows the rules of the
/// European Union, which hold for every one of its zones.
const ZONE: u32 = 3600;
/// 2026. Before that, the clock has lost its time.
const PLAUSIBLE: u32 = 1_767_225_600;

const DAYS: [Both; 7] = [
    Both("Thursday", "Donnerstag"),
    Both("Friday", "Freitag"),
    Both("Saturday", "Samstag"),
    Both("Sunday", "Sonntag"),
    Both("Monday", "Montag"),
    Both("Tuesday", "Dienstag"),
    Both("Wednesday", "Mittwoch"),
];
const MONTHS: [Both; 12] = [
    Both("March", "März"),
    Both("April", "April"),
    Both("May", "Mai"),
    Both("June", "Juni"),
    Both("July", "Juli"),
    Both("August", "August"),
    Both("September", "September"),
    Both("October", "Oktober"),
    Both("November", "November"),
    Both("December", "Dezember"),
    Both("January", "Januar"),
    Both("February", "Februar"),
];

/// To the minute, which is all the pages show.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Clock {
    /// Seconds since 1970.
    unix: u32,
    minute: u32,
    days: u32,
}

/// Year that starts in March, month from there and day of the month, both from
/// zero. After "chrono-Compatible Low-Level Date Algorithms" by Howard Hinnant.
const fn date(days: u32) -> (u32, u32, u32) {
    let days = days + 719_468;
    let of_era = days % 146_097;
    let year = (of_era - of_era / 1460 + of_era / 36_524 - of_era / 146_096) / 365;
    let of_year = of_era - (365 * year + year / 4 - year / 100);
    let month = (5 * of_year + 2) / 153;
    let start = (153 * month + 2) / 5;
    (year + days / 146_097 * 400, month, of_year - start)
}

/// Summer time runs from the last Sunday of March to the last Sunday of October,
/// at one o'clock in Greenwich.
const fn is_summer(unix: u32) -> bool {
    let hours = unix / 3600;
    // As if every day started at one o'clock.
    let days = (hours - 1) / 24;
    let (_, month, day) = date(days);
    // Days since the last Sunday, which is day 3 of the epoch.
    let since = (days + 4) % 7;
    let changed = day >= since + 24;
    match month {
        0 => changed,
        1..=6 => true,
        7 => !changed,
        _ => false,
    }
}

impl Clock {
    pub fn new(unix: u32) -> Option<Self> {
        if unix < PLAUSIBLE {
            return None;
        }
        let local = unix.checked_add(ZONE + if is_summer(unix) { 3600 } else { 0 })?;
        Some(Self {
            unix: unix / 60 * 60,
            minute: local / 60 % 1440,
            days: local / 86_400,
        })
    }

    pub const fn unix(self) -> u32 {
        self.unix
    }

    pub fn time(self) -> Line {
        let mut line = Line::default();
        line.two(self.minute / 60).add(b":").two(self.minute % 60);
        line
    }

    pub fn date(self, language: Language) -> Line {
        let (_, month, day) = date(self.days);
        let name = |names: &[Both], i: u32| {
            let name = usize::try_from(i).ok().and_then(|i| names.get(i));
            language.of(name.copied().unwrap_or_default())
        };
        let mut line = Line::default();
        line.add(name(&DAYS, self.days % 7)).add(b", ");
        line.number(day + 1);
        line.add(language.of(Both(" ", ". ")));
        line.add(name(&MONTHS, month));
        line
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Checked with `TZ=Europe/Berlin date -d @...`.
    #[test]
    fn local_time_in_both_seasons_and_at_the_changes() {
        for (unix, time, date) in [
            (1_767_225_600, "01:00", "Thursday, 1 January"),
            (1_774_745_999, "01:59", "Sunday, 29 March"),
            (1_774_746_000, "03:00", "Sunday, 29 March"),
            (1_792_889_999, "02:59", "Sunday, 25 October"),
            (1_792_890_000, "02:00", "Sunday, 25 October"),
            (1_798_491_600, "22:00", "Monday, 28 December"),
            (1_835_395_200, "01:00", "Tuesday, 29 February"),
        ] {
            let clock = Clock::new(unix).unwrap();
            assert_eq!(clock.time().bytes(), time.as_bytes(), "{unix}");
            let shown = clock.date(Language::English);
            assert_eq!(shown.bytes(), date.as_bytes(), "{unix}");
        }
        let march = Clock::new(1_774_746_000).unwrap().date(Language::German);
        assert_eq!(march.bytes(), "Sonntag, 29. März".as_bytes());
        assert_eq!(Clock::new(0), None);
        assert_eq!(Clock::new(u32::MAX), None);
    }
}
