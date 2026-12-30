//! Android Auto head unit receiver.
//!
//! Everything the phone sends is untrusted. The modules that parse it may not
//! index, unwrap or panic, which clippy enforces everywhere, see Cargo.toml.

pub mod alsa;
pub mod audio;
pub mod bluetooth;
pub mod config;
pub mod controls;
pub mod crypto;
#[path = "../../src/draw.rs"]
#[expect(dead_code, reason = "the launcher uses more of it")]
mod draw;
pub mod drm;
pub mod font;
pub mod frame;
mod german;
pub mod h264;
pub mod https;
pub mod ioctl;
#[path = "../../src/language.rs"]
#[expect(dead_code, reason = "the launcher has its texts in pairs")]
mod language;
pub mod net;
mod number;
pub mod place;
pub mod receiver;
#[path = "../../src/scene.rs"]
mod scene;
pub mod screen;
pub mod session;
pub mod tls;
pub mod touch;
pub mod update;
pub mod usb;
pub mod v4l2;
pub mod wire;
pub mod x509;

pub type Result<T> = std::io::Result<T>;

pub fn bad(e: impl Into<Box<dyn std::error::Error + Send + Sync>>) -> std::io::Error {
    std::io::Error::new(std::io::ErrorKind::InvalidData, e)
}

#[cfg(test)]
pub mod test {
    /// Repeatable pseudo random input (xorshift).
    pub struct Random(pub u64);

    impl Random {
        /// # Panics
        /// Without any number to choose from.
        pub fn below(&mut self, n: usize) -> usize {
            self.0 ^= self.0 << 13;
            self.0 ^= self.0 >> 7;
            self.0 ^= self.0 << 17;
            usize::try_from(self.0 % u64::try_from(n).unwrap()).unwrap()
        }
        /// # Panics
        /// Never.
        pub fn byte(&mut self) -> u8 {
            u8::try_from(self.below(256)).unwrap()
        }

        pub fn bytes(&mut self, max: usize) -> Vec<u8> {
            let n = self.below(max);
            (0..n).map(|_| self.byte()).collect()
        }
    }
}
