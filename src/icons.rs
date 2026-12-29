//! Symbols about 32 pixels wide, around their centre.
use crate::draw::{Canvas, Color};

pub fn mountains(c: &mut Canvas<'_>, x: i32, y: i32, colour: Color) {
    c.path(
        x,
        y,
        &[(-21, 13), (-6, -13), (2, 1), (8, -9), (21, 13)],
        3,
        colour,
    );
}

pub fn wifi(c: &mut Canvas<'_>, x: i32, y: i32, colour: Color) {
    for (r, up) in [(18, -5), (11, 2)] {
        let arc = [
            (-r, 0),
            (-r / 2, -r / 3),
            (0, -r * 2 / 5),
            (r / 2, -r / 3),
            (r, 0),
        ];
        c.path(x, y + up, &arc, 2, colour);
    }
    c.dot(x, y + 10, 3, colour);
}

/// The arrow of a navigation app.
pub fn arrow(c: &mut Canvas<'_>, x: i32, y: i32, colour: Color) {
    c.path(
        x,
        y,
        &[(0, -14), (11, 12), (0, 6), (-11, 12), (0, -14)],
        2,
        colour,
    );
}

pub fn sound(c: &mut Canvas<'_>, x: i32, y: i32, colour: Color) {
    for (at, half) in [(-14, 4), (-7, 10), (0, 15), (7, 8), (14, 4)] {
        c.line((x + at, y - half), (x + at, y + half), 1, colour);
    }
}

/// An antenna with waves on both sides.
pub fn radio(c: &mut Canvas<'_>, x: i32, y: i32, colour: Color) {
    c.line((x, y - 4), (x, y + 15), 1, colour);
    c.dot(x, y - 5, 3, colour);
    for (near, far, high) in [(7, 10, 6), (12, 17, 11)] {
        for side in [-1, 1] {
            let wave = [(near, -high), (far, 0), (near, high)].map(|(x, y)| (x * side, y));
            c.path(x, y - 5, &wave, 1, colour);
        }
    }
}

pub fn sun(c: &mut Canvas<'_>, x: i32, y: i32, colour: Color) {
    c.dot(x, y, 7, colour);
    for (dx, dy) in [(0, 14), (10, 10), (14, 0), (10, -10)] {
        c.dot(x + dx, y + dy, 2, colour);
        c.dot(x - dx, y - dy, 2, colour);
    }
}

pub fn moon(c: &mut Canvas<'_>, x: i32, y: i32, colour: Color, back: Color) {
    c.dot(x - 1, y + 1, 13, colour);
    c.dot(x + 6, y - 6, 12, back);
}

pub fn sliders(c: &mut Canvas<'_>, x: i32, y: i32, colour: Color) {
    for (dy, knob) in [(-10, 6), (0, -7), (10, 3)] {
        c.line((x - 14, y + dy), (x + 14, y + dy), 1, colour);
        c.dot(x + knob, y + dy, 4, colour);
    }
}

pub fn chevron(c: &mut Canvas<'_>, x: i32, y: i32, colour: Color) {
    c.path(x, y, &[(-5, -9), (4, 0), (-5, 9)], 2, colour);
}
