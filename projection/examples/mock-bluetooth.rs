//! The Bluetooth side of a mock phone, for a second (virtual) controller:
//!
//!     mock-bluetooth INDEX HEAD-UNIT-ADDRESS
//!
//! It pairs, and then acts like Android: whenever the head unit connects to its
//! headset service it opens the Android Auto channel and asks for the Wi-Fi
//! network. See tests/vm.
#![expect(
    clippy::as_conversions,
    clippy::cast_possible_truncation,
    clippy::expect_used,
    clippy::indexing_slicing,
    clippy::unwrap_used,
    reason = "test code stops at the first surprise"
)]
use car_projection::{
    bluetooth::{
        Address, Port, Security,
        handshake::Progress,
        mgmt::{Event, Mgmt},
        sdp::{self, Record},
        time_limit,
    },
    wire::{Out, bytes, int},
};
use std::{
    io::{Read, Write},
    thread,
    time::Duration,
};

const HEADSET: u8 = 5;
const PAIR_DEVICE: u16 = 0x19;

fn main() {
    let mut args = std::env::args().skip(1);
    let index = args.next().expect("index").parse().expect("index");
    let car: Address = args.next().expect("address").parse().expect("address");
    let mut mgmt = Mgmt::open(index).unwrap();
    let own = mgmt.address().unwrap();
    mgmt.start("Mock Phone", &[]).unwrap();
    mgmt.pairing(true).unwrap();
    println!("PHONE {own}");

    let discovery = Port::L2cap(sdp::PSM).listen(own, Security::None).unwrap();
    let headset = Port::Rfcomm(HEADSET).listen(own, Security::Paired).unwrap();
    thread::spawn(move || {
        let gateway = [sdp::HEADSET_GATEWAY];
        let records = [Record::new(0x10003, &gateway, HEADSET, "Voice Gateway")];
        loop {
            let (mut peer, _) = Port::L2cap(sdp::PSM).accept(&discovery).unwrap();
            let mut request = [0; 1024];
            while let Ok(n @ 1..) = peer.read(&mut request) {
                peer.write_all(&sdp::answer(&request[..n], &records))
                    .unwrap();
            }
        }
    });

    let mut events = Mgmt::open(index).unwrap();
    thread::spawn(move || {
        let mut answers = Mgmt::open(index).unwrap();
        loop {
            match events.event().unwrap() {
                Event::Confirm(peer, number) => {
                    println!("PHONE compare {number:?}");
                    answers.confirm(peer, true).unwrap();
                }
                Event::NewKey(key) => println!("PHONE paired, key type {}", key.kind),
                other => println!("PHONE {other:?}"),
            }
        }
    });
    // The head unit's kernel refuses this until its user starts pairing. The
    // emulated controllers never report such a refusal, so give the user time.
    thread::sleep(Duration::from_secs(5));
    let display_and_buttons = 1;
    let request = [&car.0[..], &[0, display_and_buttons]].concat();
    while let Err(e) = mgmt.command(PAIR_DEVICE, &request) {
        println!("PHONE cannot pair: {e}");
        thread::sleep(Duration::from_secs(2));
    }

    loop {
        let (call, peer) = Port::Rfcomm(HEADSET).accept(&headset).unwrap();
        println!("PHONE called by {peer}");
        if let Err(e) = android_auto(own, car) {
            println!("PHONE Android Auto failed: {e}");
        }
        drop(call);
    }
}

fn android_auto(own: Address, car: Address) -> std::io::Result<()> {
    let limit = Duration::from_secs(5);
    let port = Port::L2cap(sdp::PSM);
    let mut discovery = port.connect(own, car, Security::None, limit)?;
    discovery.write_all(&sdp::query(sdp::ANDROID_AUTO))?;
    let mut answer = [0; 1024];
    let n = discovery.read(&mut answer)?;
    let channel = sdp::channel(&answer[..n])?.expect("no Android Auto service");
    let port = Port::Rfcomm(channel);
    let mut car = port.connect(own, car, Security::Compared, limit)?;
    println!("PHONE opened Android Auto on channel {channel}");
    time_limit(&car, Duration::from_secs(600))?;

    let message = |kind: u16, body: Out| {
        let size = body.0.len() as u16;
        [&size.to_be_bytes(), &kind.to_be_bytes(), &body.0[..]].concat()
    };
    car.write_all(&message(8, Out::new().int(1, 42)))?;
    loop {
        let mut head = [0; 4];
        car.read_exact(&mut head)?;
        let mut body = vec![0; usize::from(u16::from_be_bytes([head[0], head[1]]))];
        car.read_exact(&mut body)?;
        let text = |field| {
            let value = bytes(&body, field).unwrap().unwrap_or_default();
            String::from_utf8_lossy(value).into_owned()
        };
        match head[3] {
            1 => {
                let port = int(&body, 2)?.unwrap();
                println!("PHONE goes to {}:{port}", text(1));
                car.write_all(&message(2, Out::new()))?;
            }
            3 => {
                println!("PHONE joins {} {:?} {}", text(1), text(2), text(3));
                car.write_all(&message(7, Out::new().int(3, 0)))?;
                car.write_all(&message(6, Out::new().int(1, 0)))?;
                println!("PHONE {:?}", Progress::Joined);
            }
            9 => println!("PHONE pong {:?}", int(&body, 1)?),
            other => println!("PHONE message {other}"),
        }
    }
}
