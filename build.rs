//! Rasterizes the font and the landscape, so that the device needs neither a
//! font engine nor a heap. Also the build script of projection/, which draws its
//! own pages in this style.
use ab_glyph::{Font, FontRef, OutlinedGlyph, ScaleFont, VariableFont};
use std::{env, error::Error, fs, path::PathBuf};

#[path = "src/landscape.rs"]
mod landscape;

type Result<T> = std::result::Result<T, Box<dyn Error>>;

/// A small number that is not negative. Anything else becomes the nearest one.
#[expect(
    clippy::as_conversions,
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "saturates, and there is no other conversion"
)]
const fn whole(value: f32) -> u16 {
    value as u16
}

fn byte(value: f32) -> Result<u8> {
    Ok(u8::try_from(whole(value))?)
}

fn signed(value: f32) -> Result<u8> {
    let size = i8::try_from(whole(value.abs()))?;
    Ok(if value < 0. { -size } else { size }.cast_unsigned())
}

/// The opacity of every pixel, by rows.
fn pixels(shape: &OutlinedGlyph, width: u8, height: u8) -> Vec<u8> {
    let mut pixels = vec![0; usize::from(width) * usize::from(height)];
    let mut free = pixels.iter_mut();
    // Goes through the pixels in the same order.
    shape.draw(|_, _, opacity| {
        // Rounding may exceed a whole pixel by a little.
        let [_, opacity] = whole((opacity * 255.).min(255.)).to_be_bytes();
        if let Some(pixel) = free.next() {
            *pixel = opacity;
        }
    });
    pixels
}

fn main() -> Result<()> {
    let variable = |name| env::var_os(name).map(PathBuf::from).ok_or(name);
    let here = variable("CARGO_MANIFEST_DIR")?;
    for file in ["assets/Outfit.ttf", "src/landscape.rs", "build.rs"] {
        for path in [file.into(), format!("../{file}")] {
            if here.join(&path).exists() {
                println!("cargo:rerun-if-changed={path}");
            }
        }
    }
    let out = variable("OUT_DIR")?;
    fs::write(out.join("landscape"), landscape::render())?;
    let mut font = FontRef::try_from_slice(include_bytes!("assets/Outfit.ttf"))?;
    // Each entry is [offset (u32), left, top, width, height, advance].
    for (name, em, weight, range) in [
        ("body", 26., 510., b' '..=u8::MAX),
        ("small", 19., 490., b' '..=u8::MAX),
        ("title", 46., 560., b' '..=u8::MAX),
        ("timer", 112., 490., b'0'..=b':'),
    ] {
        if !font.set_variation(b"wght", weight) {
            return Err("the font has no weights".into());
        }
        let units = font.units_per_em().ok_or("the font has no size")?;
        let scaled = font.as_scaled(em * font.height_unscaled() / units);
        let mut table = Vec::new();
        let mut opacity = Vec::new();
        for code in range {
            table.extend(u32::try_from(opacity.len())?.to_le_bytes());
            // Latin-1, whose control characters have no shape
            if char::from(code).is_control() {
                table.extend([0; 5]);
                continue;
            }
            let glyph = scaled.scaled_glyph(code.into());
            let advance = byte(scaled.h_advance(glyph.id).round())?;
            let Some(shape) = scaled.outline_glyph(glyph) else {
                table.extend([0, 0, 0, 0, advance]);
                continue;
            };
            let bounds = shape.px_bounds();
            let (width, height) = (byte(bounds.width())?, byte(bounds.height())?);
            table.extend([signed(bounds.min.x)?, signed(bounds.min.y)?]);
            table.extend([width, height, advance]);
            opacity.extend(pixels(&shape, width, height));
        }
        fs::write(out.join(format!("{name}.idx")), table)?;
        fs::write(out.join(format!("{name}.alpha")), opacity)?;
    }
    Ok(())
}
