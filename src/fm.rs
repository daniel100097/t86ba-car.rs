//! The QN8027 FM transmitter. It takes its sound from output 1 of the sound chip
//! and its orders over I2C.
use crate::{
    os::{self, File},
    sound::Sound,
};

const ADDRESS: i32 = 0x2c;
/// `I2C_SLAVE`
const SELECT: u32 = 0x0703;

/// Reset, calibrate, transmit and the upper two bits of the channel.
const SYSTEM: u8 = 0x00;
const CHANNEL: u8 = 0x01;
/// Pre-emphasis, and how long silence keeps the carrier.
const PILOT: u8 = 0x02;
const CRYSTAL: u8 = 0x03;
const INPUT: u8 = 0x04;
const POWER: u8 = 0x10;

const RESET: u8 = 0x80;
const CALIBRATE: u8 = 0x40;
const TRANSMIT: u8 = 0x20;

/// From 20 to 75. The factory leaves the highest value of the chip in place. This
/// is 9 dB less, because only very weak transmitters are allowed.
const LEVEL: u8 = 60;

pub struct Transmitter {
    bus: File,
    on: bool,
}

impl Transmitter {
    pub fn find() -> Option<Self> {
        let buses = [c"/dev/i2c-0", c"/dev/i2c-1", c"/dev/i2c-2", c"/dev/i2c-3"];
        buses.into_iter().find_map(|path| {
            let bus = File::open_for_both(path)?;
            // SAFETY: this request takes an address.
            unsafe { bus.command(SELECT, ADDRESS) }.then_some(())?;
            let mut transmitter = Self { bus, on: false };
            // The chip's identity
            let known = transmitter.read(0x05)? == 0x41 && transmitter.read(0x06)? >> 4 == 4;
            // It goes on when only the interface restarts.
            transmitter.on = transmitter.read(SYSTEM)? & TRANSMIT != 0;
            known.then_some(transmitter)
        })
    }

    fn read(&self, register: u8) -> Option<u8> {
        let mut value = [0];
        let read = self.bus.write(&[register]) && self.bus.read(&mut value) == Some(1);
        let [value] = value;
        read.then_some(value)
    }

    fn write(&self, register: u8, value: u8) -> bool {
        self.bus.write(&[register, value])
    }

    /// In the order of the factory's driver.
    fn start(&self) -> bool {
        let reset = self.write(SYSTEM, RESET | 1);
        os::pause(20);
        let ready = reset
            && self.write(CRYSTAL, 0x20)
            && self.write(INPUT, 0xb8) // 24 MHz crystal and the input's gain
            && self.write(SYSTEM, CALIBRATE | 1)
            && self.write(SYSTEM, 1);
        os::pause(20);
        ready
            && self.write(0x18, 0xe4)
            && self.write(0x1b, 0xf0)
            && self.write(PILOT, 0x39) // 50 µs as in Europe, never switches off
            && self.write(POWER, LEVEL)
    }

    /// Follows the settings. False if the chip does not answer.
    pub fn apply(&mut self, sound: Sound) -> bool {
        if !sound.transmit && !self.on {
            return true;
        }
        if sound.transmit && !self.on && !self.start() {
            return false;
        }
        // 50 kHz steps above 76 MHz
        let [low, high] = ((sound.frequency() - 760) * 2).to_le_bytes();
        let transmit = if sound.transmit { TRANSMIT } else { 0 };
        self.on = sound.transmit;
        self.write(CHANNEL, low) && self.write(SYSTEM, transmit | high)
    }
}
