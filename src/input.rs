//! Linux evdev events of single-touch panels and both multitouch protocols.
pub const SYN: u16 = 0;
pub const KEY: u16 = 1;
pub const ABS: u16 = 3;

pub const ABS_X: u16 = 0;
pub const ABS_Y: u16 = 1;
pub const MT_X: u16 = 53;
pub const MT_Y: u16 = 54;
const MT_SLOT: u16 = 47;
const MT_TRACKING_ID: u16 = 57;
pub const BTN_TOUCH: u16 = 330;

const REPORT: u16 = 0;
const MT_REPORT: u16 = 2;
const DROPPED: u16 = 3;

/// Follows the first finger.
#[derive(Default)]
pub struct Touch {
    x: Option<i32>,
    y: Option<i32>,
    slot: i32,
    down: bool,
    /// Protocol A, which ends a touch with an empty report.
    unslotted: bool,
    reported: bool,
    /// Where the finger came down.
    start: Option<(i32, i32)>,
}

#[derive(Debug, PartialEq, Eq)]
pub enum Event {
    /// The finger came down here and is now there.
    Drag((i32, i32), (i32, i32)),
    Tap(i32, i32),
}

impl Touch {
    pub fn feed(&mut self, kind: u16, code: u16, value: i32) -> Option<Event> {
        match (kind, code) {
            (SYN, DROPPED) => *self = Self::default(),
            (SYN, MT_REPORT) => self.unslotted = true,
            (SYN, REPORT) => return self.report(),
            (KEY, BTN_TOUCH) => self.down = value != 0,
            (ABS, MT_SLOT) => self.slot = value,
            (ABS, MT_TRACKING_ID) if self.slot == 0 => self.down = value >= 0,
            (ABS, MT_X) if self.slot == 0 => {
                self.x = Some(value);
                self.reported = true;
            }
            (ABS, MT_Y) if self.slot == 0 => {
                self.y = Some(value);
                self.reported = true;
            }
            (ABS, ABS_X) => self.x = Some(value),
            (ABS, ABS_Y) => self.y = Some(value),
            _ => {}
        }
        None
    }

    fn report(&mut self) -> Option<Event> {
        if self.unslotted {
            self.down = self.reported;
        }
        self.reported = false;
        let point = (self.x?, self.y?);
        if self.down {
            let start = *self.start.get_or_insert(point);
            return Some(Event::Drag(start, point));
        }
        let start = self.start.take()?;
        let near = start.0.abs_diff(point.0) < 24 && start.1.abs_diff(point.1) < 24;
        near.then_some(Event::Tap(point.0, point.1))
    }
}

/// From the range of a touchscreen to pixels.
#[cfg(any(test, target_arch = "arm"))]
pub fn scale(value: i32, (min, max): (i32, i32), size: i32) -> i32 {
    (value.clamp(min, max) - min) * (size - 1) / (max - min)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn slotted_release_only_taps_once() {
        let mut t = Touch::default();
        for (code, v) in [(MT_SLOT, 0), (MT_TRACKING_ID, 42), (MT_X, 131), (MT_Y, 355)] {
            t.feed(ABS, code, v);
        }
        let point = (131, 355);
        assert_eq!(t.feed(SYN, REPORT, 0), Some(Event::Drag(point, point)));
        t.feed(ABS, MT_TRACKING_ID, -1);
        assert_eq!(t.feed(SYN, REPORT, 0), Some(Event::Tap(131, 355)));
        assert_eq!(t.feed(SYN, REPORT, 0), None);
    }

    #[test]
    fn type_a_and_single_touch() {
        let mut t = Touch::default();
        t.feed(ABS, MT_X, 5);
        t.feed(ABS, MT_Y, 10);
        t.feed(SYN, MT_REPORT, 0);
        let point = (5, 10);
        assert_eq!(t.feed(SYN, REPORT, 0), Some(Event::Drag(point, point)));
        t.feed(SYN, MT_REPORT, 0);
        assert_eq!(t.feed(SYN, REPORT, 0), Some(Event::Tap(5, 10)));
        let mut t = Touch::default();
        t.feed(KEY, BTN_TOUCH, 1);
        t.feed(ABS, ABS_X, 7);
        t.feed(ABS, ABS_Y, 9);
        assert_eq!(t.feed(SYN, REPORT, 0), Some(Event::Drag((7, 9), (7, 9))));
        // Too far for a tap
        t.feed(ABS, ABS_X, 103);
        assert_eq!(t.feed(SYN, REPORT, 0), Some(Event::Drag((7, 9), (103, 9))));
        t.feed(KEY, BTN_TOUCH, 0);
        assert_eq!(t.feed(SYN, REPORT, 0), None);
    }

    #[test]
    fn lost_events_end_the_touch() {
        let mut t = Touch::default();
        for (code, v) in [(MT_TRACKING_ID, 1), (MT_X, 1), (MT_Y, 1)] {
            t.feed(ABS, code, v);
        }
        assert!(t.feed(SYN, REPORT, 0).is_some());
        t.feed(SYN, DROPPED, 0);
        assert_eq!(t.feed(SYN, REPORT, 0), None);
    }

    #[test]
    fn ranges_clamp() {
        assert_eq!(scale(4095, (0, 4095), 1024), 1023);
        assert_eq!(scale(-1, (0, 599), 600), 0);
    }
}
