//! Every page is described once. The same description paints it and tells which
//! control is under a finger, so the two cannot disagree.
use crate::draw::{BASE, BODY, BUTTON, Canvas, Color, Font, MINT, SMALL, SOFT, WHITE};
use crate::icons;
use crate::ui::{Dial, Page, Tap};

/// Behind groups of settings.
pub const PANEL: Color = 0x000f_2130;
pub const RULE: Color = 0x0026_3e50;
pub const AMBER: Color = 0x00ff_c68b;
/// Edges of a settings group's content.
pub const LEFT: i32 = 336;
pub const RIGHT: i32 = 968;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Area {
    pub x: i32,
    pub y: i32,
    pub w: i32,
    pub h: i32,
}

pub const fn area(x: i32, y: i32, w: i32, h: i32) -> Area {
    Area { x, y, w, h }
}

impl Area {
    /// Includes a small border, because cars shake.
    pub fn contains(self, (x, y): (i32, i32)) -> bool {
        (self.x - 5..self.x + self.w + 5).contains(&x)
            && (self.y - 5..self.y + self.h + 5).contains(&y)
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Look {
    /// The one thing to do here.
    Primary,
    Plain,
}

pub enum View<'a> {
    Paint(Canvas<'a>),
    /// Called with every control and what it does.
    Touch(&'a mut dyn FnMut(Area, Tap)),
}

impl View<'_> {
    pub fn draw(&mut self, paint: impl FnOnce(&mut Canvas<'_>)) {
        if let View::Paint(canvas) = self {
            paint(canvas);
        }
    }

    pub fn touch(&mut self, area: Area, tap: Tap) {
        if let View::Touch(found) = self {
            found(area, tap);
        }
    }

    pub fn text(&mut self, font: &Font, x: i32, y: i32, text: &[u8], c: Color) {
        self.draw(|canvas| canvas.text(font, x, y, text, c));
    }

    pub fn button(&mut self, a: Area, label: &[u8], look: Look, tap: Tap) {
        let (back, front) = match look {
            Look::Primary => (MINT, BASE),
            Look::Plain => (BUTTON, WHITE),
        };
        debug_assert!(BODY.width(label) <= a.w - 20, "{}", label.escape_ascii());
        self.draw(|c| {
            c.pill(a.x, a.y, a.w, a.h, back);
            c.center(&BODY, a.x + a.w / 2, a.y + a.h / 2 + 9, label, front);
        });
        self.touch(a, tap);
    }

    /// Leads back from the upper left corner.
    pub fn back(&mut self, to: Page) {
        self.draw(|c| {
            c.dot(56, 56, 32, BUTTON);
            c.path(52, 56, &[(6, -11), (-5, 0), (6, 11)], 2, WHITE);
        });
        self.touch(area(16, 16, 80, 80), Tap::Go(to));
    }

    /// A setting's name and what it means, 100 pixels high.
    pub fn row(&mut self, y: i32, title: &[u8], detail: &[u8]) {
        self.text(&BODY, LEFT, y + 45, title, WHITE);
        self.text(&SMALL, LEFT, y + 75, detail, SOFT);
    }

    pub fn rule(&mut self, y: i32) {
        self.draw(|c| c.rect(LEFT, y, RIGHT - LEFT, 1, RULE));
    }

    /// The whole row switches.
    pub fn switch(&mut self, y: i32, title: &[u8], detail: &[u8], on: bool, tap: Tap) {
        self.row(y, title, detail);
        self.draw(|c| {
            let (back, x) = if on { (MINT, 942) } else { (BUTTON, 906) };
            c.pill(880, y + 28, 88, 48, back);
            c.dot(x, y + 52, 18, if on { BASE } else { SOFT });
        });
        self.touch(area(LEFT, y + 8, RIGHT - LEFT, 84), tap);
    }

    /// Steps at both ends, and a bar to tap or drag.
    pub fn slider(&mut self, y: i32, dial: Dial, level: u8) {
        let bar = area(434, y + 5, 434, 50);
        self.draw(|c| {
            for x in [LEFT + 30, RIGHT - 30] {
                c.dot(x, y + 30, 29, BUTTON);
                c.rect(x - 9, y + 29, 19, 3, WHITE);
            }
            c.rect(RIGHT - 31, y + 21, 3, 19, WHITE);
            let full = i32::from(dial.max());
            let x = bar.x + bar.w * i32::from(level) / full;
            c.pill(bar.x - 4, y + 26, bar.w + 8, 8, BUTTON);
            c.pill(bar.x - 4, y + 26, x - bar.x + 8, 8, MINT);
            c.dot(x, y + 30, 14, MINT);
        });
        self.touch(
            area(LEFT, y, 60, 60),
            Tap::Set(dial, level.saturating_sub(1)),
        );
        self.touch(bar, Tap::Slide(dial));
        let more = level.saturating_add(1).min(dial.max());
        self.touch(area(RIGHT - 60, y, 60, 60), Tap::Set(dial, more));
    }

    /// Wi-Fi state and night mode in the upper right corner.
    pub fn corner(&mut self, online: bool, night: Option<bool>) {
        self.draw(|c| {
            icons::wifi(c, 872, 58, if online { MINT } else { SOFT });
            if !online {
                c.line((858, 72), (886, 44), 1, SOFT);
            }
            if let Some(night) = night {
                c.dot(956, 56, 32, BUTTON);
                if night {
                    icons::sun(c, 956, 56, WHITE);
                } else {
                    icons::moon(c, 956, 56, WHITE, BUTTON);
                }
            }
        });
        self.touch(area(832, 16, 80, 80), Tap::Go(Page::Wifi));
        if night.is_some() {
            self.touch(area(922, 16, 80, 80), Tap::Night);
        }
    }
}
