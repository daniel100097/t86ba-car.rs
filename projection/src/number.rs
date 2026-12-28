//! The few number conversions that the standard library has no safe form for, in
//! one place. None of them can fail or wrap around.

/// Linux needs at least 32 bit addresses.
#[expect(clippy::as_conversions, reason = "never loses anything on Linux")]
pub const fn index(n: u32) -> usize {
    n as usize
}

/// For sizes in structures of the kernel. Ours are far smaller.
#[expect(
    clippy::as_conversions,
    clippy::cast_possible_truncation,
    reason = "checked right before"
)]
pub const fn size(n: usize) -> u32 {
    if n > index(u32::MAX) {
        u32::MAX
    } else {
        n as u32
    }
}

/// For lengths in Bluetooth packets, which are far shorter.
pub fn short(n: usize) -> u16 {
    u16::try_from(n).unwrap_or(u16::MAX)
}

/// How the kernel takes pointers in 64 bit fields.
#[expect(clippy::as_conversions, reason = "addresses have at most 64 bits")]
pub fn address<T>(pointer: *const T) -> u64 {
    pointer.expose_provenance() as u64
}

/// The nearest audio sample.
#[expect(
    clippy::as_conversions,
    clippy::cast_possible_truncation,
    reason = "saturates, as loud sound should"
)]
pub const fn sample(value: f32) -> i16 {
    value as i16
}

/// Exact below 16 million, for statistics and sound.
#[expect(
    clippy::as_conversions,
    clippy::cast_precision_loss,
    reason = "only used where a rounded number is good enough"
)]
pub const fn rounded(n: u32) -> f32 {
    n as f32
}

/// Takes the lowest byte.
pub const fn low(n: u64) -> u8 {
    let [low, ..] = n.to_le_bytes();
    low
}
