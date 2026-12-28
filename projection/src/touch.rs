//! Multitouch panels through evdev.
use crate::{
    Result, bad, ioctl,
    net::poll,
    number,
    session::{Action, Touch},
};
use std::{
    fs::{File, OpenOptions},
    io::Read,
    os::fd::AsRawFd,
    time::{Duration, Instant},
};

const SYN: u16 = 0;
const SYN_REPORT: u16 = 0;
const SYN_DROPPED: u16 = 3;
const ABS: u16 = 3;
const MT_SLOT: u16 = 0x2f;
const MT_X: u16 = 0x35;
const MT_Y: u16 = 0x36;
const MT_ID: u16 = 0x39;

/// How long three fingers must rest on the panel to leave.
const HOLD: Duration = Duration::from_millis(700);
const EVENT: usize = 2 * size_of::<usize>() + 8;
const GRAB: u32 = ioctl::write::<i32>(b'E', 0x90);

#[derive(Debug, PartialEq, Eq)]
pub enum Input {
    /// Fingers in panel pixels.
    Touch(Touch),
    /// The gesture that returns to the launcher.
    Leave,
}

#[derive(Clone, Copy, Default, PartialEq)]
struct Finger {
    down: bool,
    x: i32,
    y: i32,
}

/// Turns kernel events into Android's idea of touch events.
#[derive(Default)]
struct Tracker {
    slot: usize,
    fingers: [Finger; 10],
    reported: [Finger; 10],
}

impl Tracker {
    fn event(&mut self, kind: u16, code: u16, value: i32, report: impl FnMut(Touch)) {
        match (kind, code) {
            (ABS, MT_SLOT) => self.slot = usize::try_from(value).unwrap_or(usize::MAX),
            (ABS, _) => {
                if let Some(finger) = self.fingers.get_mut(self.slot) {
                    match code {
                        MT_X => finger.x = value,
                        MT_Y => finger.y = value,
                        MT_ID => finger.down = value >= 0,
                        _ => {}
                    }
                }
            }
            (SYN, SYN_REPORT) => self.report(report),
            (SYN, SYN_DROPPED) => {
                // Events are missing. Fingers count again once they move away.
                self.fingers = Default::default();
                self.report(report);
            }
            _ => {}
        }
    }

    fn report(&mut self, mut report: impl FnMut(Touch)) {
        let pixel = |n: i32| u32::try_from(n).unwrap_or(0);
        let mut touch = |state: &[Finger; 10], changed: usize, action| {
            let down = || state.iter().enumerate().filter(|(_, f)| f.down);
            report(Touch {
                action,
                // An index beyond the listed fingers makes the phone ignore the
                // whole event.
                changed: down().take_while(|&(id, _)| id < changed).count(),
                fingers: down()
                    .map(|(id, f)| (number::size(id), pixel(f.x), pixel(f.y)))
                    .collect(),
            });
        };
        let mut state = self.reported;
        let mut moved = false;
        for (old, new) in state.iter_mut().zip(self.fingers) {
            if old.down && new.down && *old != new {
                *old = new;
                moved = true;
            }
        }
        if moved {
            touch(&state, 0, Action::Move);
        }
        for (id, new) in self.fingers.iter().enumerate() {
            let count = state.iter().filter(|f| f.down).count();
            let Some(old) = state.get_mut(id) else {
                continue;
            };
            if old.down == new.down {
                continue;
            }
            if new.down {
                *old = *new;
                let action = if count == 0 {
                    Action::Down
                } else {
                    Action::PointerDown
                };
                touch(&state, id, action);
            } else {
                let action = if count == 1 {
                    Action::Up
                } else {
                    Action::PointerUp
                };
                touch(&state, id, action);
                if let Some(old) = state.get_mut(id) {
                    old.down = false;
                }
            }
        }
        self.reported = state;
    }

    fn count(&self) -> usize {
        self.reported.iter().filter(|f| f.down).count()
    }
}

pub struct Panel {
    file: File,
    /// Smallest and largest raw coordinate of both axes.
    range: [(i32, i32); 2],
}

fn range(file: &File, axis: u16) -> Option<(i32, i32)> {
    // struct input_absinfo: value, minimum, maximum, fuzz, flat, resolution
    let mut info = [0i32; 6];
    let request = ioctl::read::<[i32; 6]>(b'E', 0x40 + number::low(axis.into()));
    // SAFETY: the structure consists of six integers.
    unsafe { ioctl::call(file.as_raw_fd(), request, &mut info) }.ok()?;
    let [_, min, max, ..] = info;
    (min < max && min > -65536 && max < 65536).then_some((min, max))
}

impl Panel {
    pub fn open() -> Result<Self> {
        for i in 0..16 {
            let path = format!("/dev/input/event{i}");
            let Ok(file) = OpenOptions::new().read(true).open(path) else {
                continue;
            };
            if let (Some(x), Some(y)) = (range(&file, MT_X), range(&file, MT_Y)) {
                // The launcher must not see these touches when it resumes.
                // SAFETY: takes an integer, by value despite the pointer.
                unsafe { libc::ioctl(file.as_raw_fd(), ioctl::request(GRAB), 1) };
                return Ok(Self {
                    file,
                    range: [x, y],
                });
            }
        }
        Err(bad("no touch panel"))
    }

    /// Reports touches in pixels of a panel of `size` while `send` returns
    /// true.
    pub fn run(mut self, size: (u32, u32), mut send: impl FnMut(Input) -> bool) -> Result<()> {
        let [x, y] = self.range;
        let scale = |value: i32, (min, max): (i32, i32), size: u32| {
            let value = i64::from(value.clamp(min, max) - min);
            i32::try_from(value * i64::from(size - 1) / i64::from(max - min)).unwrap_or(0)
        };
        let mut tracker = Tracker::default();
        let mut held: Option<Instant> = None;
        let mut buffer = [0; EVENT * 64];
        let mut open = true;
        while open {
            let limit = held.map(|since| HOLD.saturating_sub(since.elapsed()));
            if limit.is_some_and(|limit| limit.is_zero()) {
                held = None;
                open = send(Input::Leave);
                continue;
            }
            if !poll(self.file.as_raw_fd(), libc::POLLIN, limit)? {
                continue;
            }
            let n = self.file.read(&mut buffer)?;
            for event in buffer.get(..n).unwrap_or_default().as_chunks::<EVENT>().0 {
                let Some(&[k0, k1, c0, c1, v0, v1, v2, v3]) = event.last_chunk() else {
                    continue;
                };
                let code = u16::from_ne_bytes([c0, c1]);
                let raw = i32::from_ne_bytes([v0, v1, v2, v3]);
                let value = match code {
                    MT_X => scale(raw, x, size.0),
                    MT_Y => scale(raw, y, size.1),
                    _ => raw,
                };
                let kind = u16::from_ne_bytes([k0, k1]);
                tracker.event(kind, code, value, |touch| open &= send(Input::Touch(touch)));
            }
            held = if tracker.count() < 3 {
                None
            } else {
                held.or_else(|| Some(Instant::now()))
            };
        }
        Ok(())
    }
}

/// For the comparison with the kernel headers in `ioctl`.
#[cfg(test)]
pub const NUMBERS: &[(&str, u32)] = &[("GRAB", GRAB)];

#[cfg(test)]
mod tests {
    use super::*;

    fn feed(tracker: &mut Tracker, events: &[(u16, i32)]) -> Vec<(Action, usize, usize)> {
        let mut out = Vec::new();
        let events = events.iter().map(|&(code, value)| (ABS, code, value));
        for (kind, code, value) in events.chain([(SYN, SYN_REPORT, 0)]) {
            tracker.event(kind, code, value, |t| {
                out.push((t.action, t.changed, t.fingers.len()));
            });
        }
        out
    }

    #[test]
    fn reports_android_actions() {
        use Action::*;
        let mut t = Tracker::default();
        assert_eq!(
            feed(&mut t, &[(MT_ID, 7), (MT_X, 10), (MT_Y, 20)]),
            [(Down, 0, 1)]
        );
        assert_eq!(feed(&mut t, &[]), []);
        assert_eq!(feed(&mut t, &[(MT_X, 11)]), [(Move, 0, 1)]);
        // A second finger lands while the first moves.
        let second = [(MT_X, 12), (MT_SLOT, 1), (MT_ID, 8), (MT_X, 90), (MT_Y, 5)];
        assert_eq!(feed(&mut t, &second), [(Move, 0, 1), (PointerDown, 1, 2)]);
        // Two fingers move together, as for zooming.
        let pinch = [(MT_SLOT, 0), (MT_X, 5), (MT_SLOT, 1), (MT_X, 99)];
        assert_eq!(feed(&mut t, &pinch), [(Move, 0, 2)]);
        // The first finger lifts and is still listed.
        assert_eq!(
            feed(&mut t, &[(MT_SLOT, 0), (MT_ID, -1)]),
            [(PointerUp, 0, 2)]
        );
        assert_eq!(feed(&mut t, &[(MT_SLOT, 1), (MT_ID, -1)]), [(Up, 0, 1)]);
        // Slots outside the supported range are ignored.
        assert_eq!(feed(&mut t, &[(MT_SLOT, 40), (MT_ID, 1)]), []);
        assert_eq!(feed(&mut t, &[(MT_SLOT, -1), (MT_ID, 1)]), []);
        // Lost events lift every finger.
        feed(
            &mut t,
            &[(MT_SLOT, 0), (MT_ID, 1), (MT_SLOT, 1), (MT_ID, 2)],
        );
        assert_eq!(t.count(), 2);
        let mut lifted = 0;
        t.event(SYN, SYN_DROPPED, 0, |_| lifted += 1);
        assert_eq!((lifted, t.count()), (2, 0));
    }
}
