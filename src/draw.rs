//! Drawing primitives, also used by the pages of projection/.
use core::ops::Range;

pub const W: usize = 1024;
pub const H: usize = 600;
/// `0x00RRGGBB`, converted to the panel's format on presentation.
pub type Color = u32;
pub struct Canvas<'a>(pub &'a mut [Color]);

pub const WHITE: Color = 0x00f0_f6f7;
pub const MINT: Color = 0x007b_e6cf;
pub const SOFT: Color = 0x00a2_b9c9;
pub const BASE: Color = 0x000a_1724;
pub const BUTTON: Color = 0x0020_3446;

/// `b` over `a`, with an opacity from 0 to 256.
const fn mix(a: Color, b: Color, opacity: u32) -> Color {
    let rb = 0x00ff_00ff;
    let g = 0x0000_ff00;
    let rest = 256 - opacity;
    ((((a & rb) * rest + (b & rb) * opacity) >> 8) & rb)
        | ((((a & g) * rest + (b & g) * opacity) >> 8) & g)
}

/// The part of `from..to` that exists on a side of this length.
fn clip(from: i32, to: i32, limit: usize) -> Range<usize> {
    let within = |v: i32| usize::try_from(v).unwrap_or(0).min(limit);
    within(from)..within(to)
}

/// The characters of UTF-8 text as Latin-1. The fonts have no others.
fn characters(text: &[u8]) -> impl Iterator<Item = u8> {
    let mut lead = 0;
    text.iter().filter_map(move |&byte| {
        let before = core::mem::replace(&mut lead, byte);
        match (before, byte) {
            (_, ..0x80) | (0xc2, 0x80..0xc0) => Some(byte),
            (0xc3, 0x80..0xc0) => Some(byte + 0x40),
            _ => None,
        }
    })
}

/// Rasterized by build.rs.
pub struct Font {
    /// Nine bytes per character: offset in `pixels`, left, top, width, height
    /// and advance.
    table: &'static [u8],
    pixels: &'static [u8],
    first: u8,
    /// Digits share one width, so that a clock does not move.
    digits: Option<i32>,
}

macro_rules! font {
    ($name:literal, $first:expr, $digits:expr) => {
        Font {
            table: include_bytes!(concat!(env!("OUT_DIR"), "/", $name, ".idx")),
            pixels: include_bytes!(concat!(env!("OUT_DIR"), "/", $name, ".alpha")),
            first: $first,
            digits: $digits,
        }
    };
}
pub static BODY: Font = font!("body", b' ', None);
pub static TITLE: Font = font!("title", b' ', None);
pub static SMALL: Font = font!("small", b' ', None);
/// Only digits and the colon.
pub static TIMER: Font = font!("timer", b'0', Some(69));

struct Glyph {
    left: i32,
    top: i32,
    width: usize,
    height: usize,
    advance: i32,
    pixels: &'static [u8],
}

impl Font {
    fn glyph(&self, character: u8) -> Option<Glyph> {
        let index = usize::from(character.checked_sub(self.first)?) * 9;
        let &[a, b, c, d, left, top, width, height, advance] =
            self.table.get(index..)?.first_chunk()?;
        let start = usize::try_from(u32::from_le_bytes([a, b, c, d])).ok()?;
        let own = i32::from(advance);
        let advance = match self.digits {
            Some(shared) if character != b':' => shared,
            _ => own,
        };
        Some(Glyph {
            left: i32::from(left.cast_signed()) + (advance - own) / 2,
            top: i32::from(top.cast_signed()),
            width: width.into(),
            height: height.into(),
            advance,
            pixels: self.pixels.get(start..)?,
        })
    }

    pub fn width(&self, text: &[u8]) -> i32 {
        let glyphs = characters(text).filter_map(|c| self.glyph(c));
        glyphs.map(|g| g.advance).sum()
    }
}

impl Canvas<'_> {
    fn rows(&mut self, rows: Range<usize>) -> &mut [[Color; W]] {
        self.0.as_chunks_mut().0.get_mut(rows).unwrap_or_default()
    }

    pub fn rect(&mut self, x: i32, y: i32, w: i32, h: i32, c: Color) {
        let columns = clip(x, x + w, W);
        for row in self.rows(clip(y, y + h, H)) {
            if let Some(part) = row.get_mut(columns.clone()) {
                part.fill(c);
            }
        }
    }

    pub fn dot(&mut self, x: i32, y: i32, r: i32, c: Color) {
        self.line((x, y), (x, y), r, c);
    }

    pub fn pill(&mut self, x: i32, y: i32, w: i32, h: i32, c: Color) {
        let r = h / 2;
        self.line((x + r, y + r), (x + w - r, y + r), r, c);
    }

    /// A rectangle with round corners.
    pub fn card(&mut self, x: i32, y: i32, w: i32, h: i32, r: i32, c: Color) {
        self.pill(x, y, w, 2 * r, c);
        self.pill(x, y + h - 2 * r, w, 2 * r, c);
        self.rect(x, y + r, w + 1, h - 2 * r, c);
    }

    /// A stroke with round ends and smooth edges. Distances count sixteenths of
    /// a pixel, since the device build has no floating point square root.
    pub fn line(&mut self, a: (i32, i32), b: (i32, i32), r: i32, c: Color) {
        let (dx, dy) = ((b.0 - a.0) * 16, (b.1 - a.1) * 16);
        let length = (dx * dx + dy * dy).max(1);
        let shift = 12u32.saturating_sub(length.leading_zeros());
        let limit = r * 16 + 16;
        // Opacity of the pixel at a distance from `a`.
        let cover = |x: i32, y: i32| {
            let (px, py) = (x * 16, y * 16);
            // The nearest point of the stroke in 2048ths, without the 64 bit
            // division that the device build cannot link.
            let along = (px * dx + py * dy).clamp(0, length);
            let t = ((along >> shift) << 11) / (length >> shift).max(1);
            let (ex, ey) = (px - ((t * dx) >> 11), py - ((t * dy) >> 11));
            let square = ex * ex + ey * ey;
            if square >= limit * limit {
                return 0;
            }
            let edge = limit - square.max(0).isqrt();
            edge.clamp(0, 16).cast_unsigned() * 16
        };
        let (left, right) = (a.0.min(b.0), a.0.max(b.0));
        let (first, last) = ((left - r - 1).max(0), right + r + 2);
        let (top, bottom) = ((a.1.min(b.1) - r - 1).max(0), a.1.max(b.1) + r + 2);
        for (y, row) in (top..).zip(self.rows(clip(top, bottom, H))) {
            let mut stroke = |from: i32, to: i32| {
                let pixels = row.get_mut(clip(from, to, W)).unwrap_or_default();
                for (x, pixel) in (from.max(0)..).zip(pixels) {
                    *pixel = mix(*pixel, c, cover(x - a.0, y - a.1));
                }
            };
            // Everything between the ends of a horizontal stroke is inside.
            if dy == 0 && (y - a.1).abs() <= r {
                stroke(first, left);
                stroke(right, last);
                if let Some(inside) = row.get_mut(clip(left, right, W)) {
                    inside.fill(c);
                }
            } else {
                stroke(first, last);
            }
        }
    }

    /// Connected strokes around a common origin.
    pub fn path(&mut self, x: i32, y: i32, points: &[(i32, i32)], r: i32, c: Color) {
        for pair in points.windows(2) {
            if let &[a, b] = pair {
                self.line((x + a.0, y + a.1), (x + b.0, y + b.1), r, c);
            }
        }
    }

    /// Text on the baseline `y`.
    pub fn text(&mut self, font: &Font, mut x: i32, y: i32, text: &[u8], c: Color) {
        for glyph in characters(text).filter_map(|c| font.glyph(c)) {
            let (left, top) = (x + glyph.left, y + glyph.top);
            x += glyph.advance;
            if glyph.width == 0 {
                continue;
            }
            let rows = glyph.pixels.chunks_exact(glyph.width).take(glyph.height);
            for (y, row) in (top..).zip(rows) {
                let Ok(y) = usize::try_from(y) else { continue };
                let Some(line) = self.rows(y..y + 1).first_mut() else {
                    break;
                };
                for (x, &opacity) in (left..).zip(row).filter(|(_, o)| **o != 0) {
                    let at = usize::try_from(x).ok().and_then(|x| line.get_mut(x));
                    if let Some(pixel) = at {
                        *pixel = mix(*pixel, c, u32::from(opacity) + 1);
                    }
                }
            }
        }
    }

    pub fn center(&mut self, font: &Font, x: i32, y: i32, text: &[u8], c: Color) {
        self.text(font, x - font.width(text) / 2, y, text, c);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn umlauts_have_one_glyph_each() {
        let text = "A\u{e4}\u{df}\u{20ac}z\u{a0}".as_bytes();
        let codes: Vec<_> = characters(text).collect();
        // The euro sign is not in Latin-1.
        assert_eq!(codes, [b'A', 0xe4, 0xdf, b'z', 0xa0]);
        for font in [&BODY, &SMALL, &TITLE] {
            assert!("äöüÄÖÜß".chars().all(|c| {
                let mut buffer = [0; 4];
                font.width(c.encode_utf8(&mut buffer).as_bytes()) > 5
            }));
        }
    }
}
