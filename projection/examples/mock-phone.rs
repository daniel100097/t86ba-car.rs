//! A phone made of software, to try the receiver without a real one:
//!
//!     cargo run --example mock-phone -- HOST:PORT [SECONDS] [VIDEO.h264]
//!
//! The receiver must be built with `--features mock` and have
//! `test_root = tests/data/root.pem` in its configuration, together with
//! tests/data/headunit.pem as `identity`. The video loops, a 440 Hz tone plays,
//! and touches as well as recorded sound are reported.
#![expect(
    clippy::as_conversions,
    clippy::cast_possible_truncation,
    clippy::cast_precision_loss,
    clippy::cast_sign_loss,
    clippy::expect_used,
    clippy::indexing_slicing,
    clippy::panic,
    clippy::too_many_lines,
    clippy::unwrap_in_result,
    clippy::unwrap_used,
    reason = "test code stops at the first surprise"
)]
#[path = "../tests/mock/mod.rs"]
mod mock;

use car_projection::wire::Out;
use mock::{Options, Phone, number, part, repeated, units};
use std::{
    f64::consts::TAU,
    io::ErrorKind,
    time::{Duration, Instant},
};

const VIDEO: u8 = 3;
const MEDIA: u8 = 4;
const INPUT: u8 = 8;
const MICROPHONE: u8 = 9;

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let address = args
        .first()
        .expect("usage: mock-phone HOST:PORT [SECONDS] [VIDEO]");
    let seconds: u64 = args.get(1).map_or(10, |s| s.parse().expect("seconds"));
    let video = args
        .get(2)
        .map(|path| std::fs::read(path).expect("video file"));
    let units = units(video.as_deref().unwrap_or(mock::VIDEO));

    let mut phone = Phone::connect(address.as_str(), &Options::default()).expect("connect");
    phone.version();
    assert_eq!(phone.authenticate(), 0, "refused by the head unit");
    println!("connected with {}", phone.suite());
    let services = phone.discover();
    let mode = part(part(&services[&VIDEO], 3), 4);
    let fps = if number(mode, 2) == 1 { 60 } else { 30 };
    let window = phone.start(VIDEO, 3, 1);
    let audio_window = phone.start(MEDIA, 1, 1);
    phone.open(INPUT);
    phone.start(MICROPHONE, 1, 0);

    let start = Instant::now();
    let due =
        |count: i64, rate: i64| start + Duration::from_micros((count * 1_000_000 / rate) as u64);
    let (mut shown, mut sent, mut blocks, mut played) = (0, 0, 0, 0);
    let mut recorded = Vec::new();
    let (mut leaving, mut listening) = (false, false);
    loop {
        let now = Instant::now();
        // After the tone started, so that a loopback card already has a format.
        if !leaving && !listening && now > start + Duration::from_secs(1) {
            phone.send(MICROPHONE, 0x8005, Out::new().int(1, 1).0);
            listening = true;
        }
        if !leaving && now > start + Duration::from_secs(seconds) {
            phone.send(0, 15, Out::new().int(1, 1).0);
            leaving = true;
        }
        if !leaving && sent - shown < window && now >= due(sent, fps) {
            let (parameters, unit) = &units[sent as usize % units.len()];
            if *parameters {
                phone.send(VIDEO, 1, unit);
            } else {
                phone.media(VIDEO, unit);
            }
            sent += 1;
        }
        if !leaving && blocks - played < audio_window && now >= due(blocks, 50) {
            let tone = (0..960).flat_map(|i| {
                let angle = TAU * 440.0 * (blocks * 960 + i) as f64 / 48000.0;
                let sample = (angle.sin() * 8000.0) as i16;
                [sample.to_le_bytes(), sample.to_le_bytes()].concat()
            });
            let tone: Vec<u8> = tone.collect();
            phone.media(MEDIA, &tone);
            blocks += 1;
        }

        phone
            .stream
            .set_read_timeout(Some(Duration::from_millis(2)))
            .unwrap();
        match phone.stream.peek(&mut [0]) {
            Err(e) if matches!(e.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut) => continue,
            _ => {}
        }
        phone
            .stream
            .set_read_timeout(Some(Duration::from_secs(10)))
            .unwrap();
        let message = phone.receive().expect("connection lost");
        match (message.channel, message.kind) {
            (VIDEO, 0x8004) => shown += number(&message.body, 2),
            (MEDIA, 0x8004) => played += number(&message.body, 2),
            (MICROPHONE, 0) => {
                let (samples, _) = message.body[8..].as_chunks();
                recorded.extend(samples.iter().map(|&s| i16::from_le_bytes(s)));
            }
            (INPUT, 0x8001) => {
                let event = part(&message.body, 3);
                let fingers: Vec<_> = repeated(event, 1)
                    .into_iter()
                    .map(|p| [3, 1, 2].map(|f| number(p, f)))
                    .collect();
                println!("touch action {} fingers {fingers:?}", number(event, 3));
            }
            (0, 15) => {
                println!("the head unit says goodbye");
                phone.send(0, 16, []);
                break;
            }
            (0, 16) => break,
            _ => {}
        }
    }
    let time = start.elapsed().as_secs_f64();
    println!(
        "{shown} of {sent} video units in {time:.1} s, {:.1} per second",
        shown as f64 / time
    );
    println!("{played} of {blocks} sound blocks played");
    let loud = recorded
        .iter()
        .map(|s| i32::from(*s).abs())
        .max()
        .unwrap_or(0);
    let half = &recorded[recorded.len() / 2..];
    let crossings = half.windows(2).filter(|w| (w[0] < 0) != (w[1] < 0)).count();
    let pitch = crossings as f64 / 2.0 / (half.len().max(1) as f64 / 16000.0);
    println!(
        "recorded {} samples, peak {loud}, about {pitch:.0} Hz",
        recorded.len()
    );
}
