use crate::draw::{Canvas, W};

/// Differences between neighbouring pixels, see landscape.rs.
static LANDSCAPE: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/landscape"));

/// Fills the screen with mountains, sun and road.
pub fn paint(c: &mut Canvas<'_>) {
    let rows = LANDSCAPE.as_chunks::<3>().0.as_chunks::<W>().0;
    for (row, from) in c.0.as_chunks_mut::<W>().0.iter_mut().zip(rows) {
        let mut pixel = [0u8; 3];
        for (to, step) in row.iter_mut().zip(from) {
            for (value, by) in pixel.iter_mut().zip(step) {
                *value = value.wrapping_add(*by);
            }
            let [r, g, b] = pixel;
            *to = u32::from_be_bytes([0, r, g, b]);
        }
    }
}
