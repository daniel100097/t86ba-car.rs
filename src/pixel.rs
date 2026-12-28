//! Converts colours to what the panel wants.

/// Offset, length and direction of red, green, blue and transparency, as in
/// `fb_var_screeninfo`.
pub struct Format {
    pub bytes: usize,
    fields: [[u32; 3]; 4],
}

impl Format {
    pub fn new(bits: u32, fields: [[u32; 3]; 4]) -> Option<Self> {
        let bytes = match bits {
            16 => 2,
            24 => 3,
            32 => 4,
            _ => return None,
        };
        let fits = |[offset, length, reversed]: [u32; 3]| {
            length <= 8 && reversed == 0 && offset < 32 && offset + length <= bits
        };
        let [red, green, blue, _] = fields;
        let visible = [red, green, blue].iter().all(|[_, length, _]| *length > 0);
        (visible && fields.into_iter().all(fits)).then_some(Self { bytes, fields })
    }

    pub fn pack(&self, rgb: u32) -> u32 {
        let [_, r, g, b] = rgb.to_be_bytes();
        let values = [r, g, b, 255].map(u32::from);
        values
            .into_iter()
            .zip(self.fields)
            .fold(0, |pixel, (value, [offset, length, _])| {
                pixel | (value >> (8 - length)) << offset
            })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn packs_for_common_panels() {
        let rgb = Format::new(16, [[11, 5, 0], [5, 6, 0], [0, 5, 0], [0; 3]]).unwrap();
        assert_eq!(rgb.bytes, 2);
        assert_eq!(rgb.pack(0x00ff_8000), 0xfc00);
        let bgr = Format::new(32, [[0, 8, 0], [8, 8, 0], [16, 8, 0], [24, 8, 0]]).unwrap();
        assert_eq!(bgr.pack(0x0012_3456), 0xff56_3412);
        assert!(Format::new(8, [[0; 3]; 4]).is_none());
        assert!(Format::new(16, [[0, 0, 0]; 4]).is_none());
        assert!(Format::new(32, [[0, 9, 0]; 4]).is_none());
        assert!(Format::new(32, [[u32::MAX, 8, 0]; 4]).is_none());
    }
}
