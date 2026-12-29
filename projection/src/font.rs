//! Pages shown before and between sessions, in the style of the launcher. Its
//! drawing code, landscape and font are shared rather than copied.
use crate::draw::{BASE, BODY, BUTTON, Canvas, H, MINT, SOFT, TIMER, TITLE, W, WHITE};
use crate::number;

const LEFT: i32 = 56;
/// Buttons stand side by side at the lower left, (x, width).
const BUTTONS: [(i32, i32); 2] = [(55, 250), (325, 170)];
const TOP: i32 = 392;
const HEIGHT: i32 = 70;

/// A headline, some lines of text and up to two buttons, the first one
/// highlighted. A headline of digits is a number to compare.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Page {
    pub lines: Vec<String>,
    pub buttons: [&'static str; 2],
}

impl Page {
    /// The button at a point on a panel of `size`.
    pub fn button(&self, (x, y): (u32, u32), (width, height): (u32, u32)) -> Option<&'static str> {
        let scale = |at: u32, full: usize, size: u32| {
            i32::try_from(at * number::size(full) / size.max(1)).unwrap_or(0)
        };
        let (x, y) = (scale(x, W, width), scale(y, H, height));
        // A generous border, since a car moves.
        let near = |from: i32, size: i32, at: i32| (from - 9..from + size + 9).contains(&at);
        self.buttons
            .iter()
            .zip(BUTTONS)
            .find(|(name, (left, width))| {
                !name.is_empty() && near(*left, *width, x) && near(TOP, HEIGHT, y)
            })
            .map(|(name, _)| *name)
    }

    fn paint(&self, c: &mut Canvas<'_>) {
        c.0.fill(BASE);
        crate::scene::paint(c);
        let mountain = [(0, 13), (15, -13), (23, 1), (29, -9), (42, 13)];
        c.path(LEFT, 58, &mountain, 3, MINT);
        c.text(&BODY, 113, 67, b"car.rs", WHITE);

        let mut lines = self.lines.iter();
        let title = lines.next().map_or("", |t| t.as_str());
        if !title.is_empty() && title.bytes().all(|b| b.is_ascii_digit()) {
            c.text(&TIMER, LEFT - 6, 240, title.as_bytes(), WHITE);
        } else {
            c.text(&TITLE, LEFT - 2, 218, title.as_bytes(), WHITE);
        }
        // One sentence per line stays off the bright part of the picture.
        let sentences = lines.flat_map(|line| line.split_inclusive(". "));
        for (y, line) in (278..).step_by(38).zip(sentences) {
            c.text(&BODY, LEFT, y, line.as_bytes(), SOFT);
        }
        for (i, (name, (x, width))) in self.buttons.iter().zip(BUTTONS).enumerate() {
            if !name.is_empty() {
                let (back, front) = if i == 0 {
                    (MINT, BASE)
                } else {
                    (BUTTON, WHITE)
                };
                c.pill(x, TOP, width, HEIGHT, back);
                c.center(&BODY, x + width / 2, TOP + 44, name.as_bytes(), front);
            }
        }
    }
}

/// Copies the page to a 32 bit panel, as far as it fits.
pub fn draw(pixels: &mut [u8], pitch: usize, size: (u32, u32), page: &Page) {
    let mut picture = vec![0; W * H];
    page.paint(&mut Canvas(&mut picture));
    if pitch == 0 {
        return;
    }
    let rows = pixels.chunks_mut(pitch).take(number::index(size.1));
    for (row, line) in rows.zip(picture.chunks(W)) {
        let row = row.as_chunks_mut().0.iter_mut().take(number::index(size.0));
        for (to, colour) in row.zip(line) {
            *to = (colour | 0xff00_0000).to_le_bytes();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn draws_inside_the_panel_and_finds_buttons() {
        let page = Page {
            lines: vec!["Phone \u{e9}".into(), "x".repeat(500), "y".into()],
            buttons: ["Pair", "Exit"],
        };
        for size in [(1024, 600), (100, 50), (1, 1)] {
            let mut pixels = vec![0; number::index(size.0 * size.1 * 4)];
            draw(&mut pixels, number::index(size.0) * 4, size, &page);
            assert!(pixels.chunks(4).all(|p| p[3] == 0xff));
        }
        let panel = (1024, 600);
        assert_eq!(page.button((60, 400), panel), Some("Pair"));
        assert_eq!(page.button((400, 455), panel), Some("Exit"));
        assert_eq!(page.button((1000, 300), panel), None);
        assert_eq!(page.button((60, 100), panel), None);
        assert_eq!(Page::default().button((60, 400), panel), None);
    }

    /// `PAGES=directory cargo test pages` writes pictures to look at.
    #[test]
    fn pages_can_be_written_as_pictures() {
        let Some(directory) = std::env::var_os("PAGES") else {
            return;
        };
        for (name, page) in crate::receiver::example_pages() {
            let page = crate::german::translate(page, crate::language::Language::German);
            let mut picture = vec![0; W * H];
            page.paint(&mut Canvas(&mut picture));
            let mut file = format!("P6\n{W} {H}\n255\n").into_bytes();
            for p in picture {
                file.extend_from_slice(&p.to_be_bytes()[1..]);
            }
            let path = std::path::Path::new(&directory).join(format!("{name}.ppm"));
            std::fs::write(path, file).unwrap();
        }
    }
}
