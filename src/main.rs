//! The launcher of the display. On a computer it runs as a simulator.
#![cfg_attr(target_arch = "arm", no_std)]
#![cfg_attr(target_arch = "arm", no_main)]

mod clock;
mod draw;
mod icons;
#[cfg(any(test, target_arch = "arm"))]
mod image;
mod input;
mod language;
mod light;
mod phone;
#[cfg(any(test, target_arch = "arm"))]
mod pixel;
mod release;
mod scene;
mod sound;
mod sun;
mod text;
mod ui;
mod view;
mod wifi;

#[cfg(target_arch = "arm")]
mod backend;
#[cfg(target_arch = "arm")]
mod device;
#[cfg(target_arch = "arm")]
mod fm;
#[cfg(target_arch = "arm")]
mod os;
#[cfg(target_arch = "arm")]
mod update;

#[cfg(not(target_arch = "arm"))]
mod simulator;

#[cfg(not(target_arch = "arm"))]
fn main() -> Result<(), Box<dyn std::error::Error>> {
    simulator::run()
}
