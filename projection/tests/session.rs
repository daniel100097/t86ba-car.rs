//! Complete sessions between the receiver and a mock phone over TCP.
#![expect(
    clippy::as_conversions,
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    clippy::needless_pass_by_value,
    clippy::unwrap_in_result,
    reason = "test code stops at the first surprise"
)]
mod mock;

use car_projection::{
    config::{Config, View},
    frame, receiver,
    session::{Action, Bluetooth, Event, Session, Touch},
    tls::{Identity, Tls, Verifier},
    wire::Out,
};
use mock::{Options, Phone, VIDEO, number, part, repeated, units};
use std::{
    fs,
    io::Write,
    net::{TcpListener, TcpStream},
    os::unix::fs::OpenOptionsExt,
    path::PathBuf,
    sync::Arc,
    thread,
    time::{Duration, Instant},
};

const PANEL: (u32, u32) = (1024, 600);

/// A session over a real connection, without the receiver's threads.
struct Unit {
    stream: TcpStream,
    session: Session,
    events: Vec<Event>,
}

impl Unit {
    fn new(stream: TcpStream, config: Config) -> Self {
        let bluetooth = Bluetooth {
            address: "00:1A:7D:DA:71:13".into(),
            paired: vec!["AA:BB:CC:DD:EE:FF".into()],
        };
        let identity = Identity::from_pem(mock::HEAD_UNIT.as_bytes()).unwrap();
        let verifier = Verifier::new(mock::ROOT.as_bytes()).unwrap();
        let session = Session::new(
            Tls::client(&identity, Arc::new(verifier)).unwrap(),
            config.clone(),
            View::new(config.hd, PANEL),
            Some(bluetooth),
            Instant::now(),
        );
        let mut unit = Self {
            stream,
            session: session.unwrap(),
            events: Vec::new(),
        };
        unit.flush();
        unit
    }

    fn flush(&mut self) {
        let out = self.session.output();
        // The phone may be gone already.
        let _ = self.stream.write_all(&out);
        self.events.extend(self.session.events());
    }

    /// Handles frames until `done`, or returns the error that ends the session.
    fn run(&mut self, done: impl Fn(&Self) -> bool) -> std::io::Result<()> {
        while !done(self) {
            let frame = frame::read(&mut self.stream)?;
            let result = self.session.receive(frame, Instant::now());
            self.flush();
            result?;
        }
        Ok(())
    }
}

fn pair() -> (TcpListener, std::net::SocketAddr) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = listener.local_addr().unwrap();
    (listener, address)
}

/// Runs both sides and returns what each closure returns.
fn both<A: Send, B: Send>(
    config: Config,
    options: Options,
    unit: impl FnOnce(Unit) -> A + Send,
    phone: impl FnOnce(Phone) -> B + Send,
) -> (A, B) {
    let (listener, address) = pair();
    thread::scope(|scope| {
        let a = scope.spawn(move || {
            let (stream, _) = listener.accept().unwrap();
            stream
                .set_read_timeout(Some(Duration::from_secs(10)))
                .unwrap();
            unit(Unit::new(stream, config))
        });
        let b = phone(Phone::connect(address, &options).unwrap());
        (a.join().unwrap(), b)
    })
}

fn login(phone: &mut Phone) {
    phone.version();
    assert_eq!(phone.authenticate(), 0);
}

#[test]
fn every_cipher_suite_and_group_works() {
    for (suite, group) in [
        ("", ""),
        ("RSA_WITH_CHACHA20", "X25519"),
        ("RSA_WITH_AES_128_GCM", "secp256r1"),
        ("RSA_WITH_AES_256_GCM", "X25519"),
    ] {
        let options = Options {
            suite,
            group,
            ..Options::default()
        };
        both(
            Config::default(),
            options,
            |mut unit| {
                unit.run(|u| u.events.contains(&Event::Closed)).unwrap();
                assert_eq!(unit.events[0], Event::Phone("Mock Phone".into()));
            },
            |mut phone| {
                login(&mut phone);
                assert!(phone.suite().contains(suite), "{}", phone.suite());
                // A slow CPU without AES instructions prefers ChaCha20.
                if suite.is_empty() {
                    assert!(phone.suite().contains("CHACHA20"), "{}", phone.suite());
                }
                phone.discover();
                phone.send(0, 15, Out::new().int(1, 1).0);
                phone.expect(0, 16);
            },
        );
    }
}

#[test]
fn a_phone_from_another_authority_is_refused() {
    let options = Options {
        identity: mock::STRANGER,
        ..Options::default()
    };
    let (error, status) = both(
        Config::default(),
        options,
        |mut unit| unit.run(|_| false).unwrap_err().to_string(),
        |mut phone| {
            phone.version();
            phone.authenticate()
        },
    );
    assert_eq!(status, -3, "authentication failure");
    assert!(error.contains("UnknownIssuer"), "{error}");
}

#[test]
fn services_match_the_panel_and_configuration() {
    let config = |text: &str| Config::parse(text).unwrap();
    for (text, video, touch, driving) in [
        (
            "resolution=800x480\nfps=30",
            [1, 2, 0, 12, 140],
            [800, 468],
            27,
        ),
        (
            "resolution=1280x720\nfps=60\nparked=yes\nnight=yes",
            [2, 1, 256, 120, 160],
            [1024, 600],
            0,
        ),
    ] {
        both(
            config(text),
            Options::default(),
            |mut unit| {
                unit.run(|u| u.events.contains(&Event::Closed)).unwrap();
            },
            |mut phone| {
                login(&mut phone);
                let services = phone.discover();
                let mut channels: Vec<_> = services.keys().copied().collect();
                channels.sort_unstable();
                assert_eq!(channels, [1, 3, 4, 5, 6, 8, 9, 10]);

                let sink = part(&services[&3], 3);
                assert_eq!(number(sink, 1), 3, "H.264 baseline");
                let mode = part(sink, 4);
                assert_eq!([1, 2, 3, 4, 5].map(|f| number(mode, f)), video);
                let screen = part(part(&services[&8], 4), 2);
                assert_eq!([1, 2].map(|f| number(screen, f)), touch);
                for (channel, kind, rate, channels) in
                    [(4, 3, 48000, 2), (5, 1, 16000, 1), (6, 2, 16000, 1)]
                {
                    let sink = part(&services[&channel], 3);
                    assert_eq!(number(sink, 2), kind);
                    let format = part(sink, 3);
                    assert_eq!([1, 2, 3].map(|f| number(format, f)), [rate, 16, channels]);
                }

                // Sensors answer first and then report under their own number.
                assert_eq!(phone.open(1), 0);
                phone.send(1, 0x8001, Out::new().int(1, 13).int(2, 0).0);
                assert_eq!(number(&phone.expect(1, 0x8002).body, 1), 0);
                let report = phone.expect(1, 0x8003).body;
                assert_eq!(number(part(&report, 13), 1), driving);
                phone.send(1, 0x8001, Out::new().int(1, 10).int(2, 0).0);
                let night = phone.expect(1, 0x8003).body;
                assert_eq!(number(part(&night, 10), 1), text.contains("night").into());
                phone.send(1, 0x8001, Out::new().int(1, 1).int(2, 0).0);
                assert_eq!(number(&phone.expect(1, 0x8002).body, 1), 0, "night answer");
                assert_eq!(number(&phone.expect(1, 0x8002).body, 1), -9, "no GPS");

                phone.send(0, 15, Out::new().int(1, 1).0);
                phone.expect(0, 16);
            },
        );
    }
}

#[test]
fn touches_speech_and_focus() {
    let touch = |action, changed, fingers: &[(u32, u32, u32)]| Touch {
        action,
        changed,
        fingers: fingers.to_vec(),
    };
    both(
        Config::default(),
        Options::default(),
        |mut unit| {
            unit.run(|u| u.events.contains(&Event::Microphone(true)))
                .unwrap();
            let now = Instant::now();
            for event in [
                touch(Action::Down, 0, &[(0, 10, 20)]),
                touch(Action::PointerDown, 1, &[(0, 10, 20), (1, 799, 467)]),
                touch(Action::PointerUp, 0, &[(0, 10, 20), (1, 799, 467)]),
                touch(Action::Up, 0, &[(1, 700, 400)]),
            ] {
                unit.session.touch(&event, now).unwrap();
            }
            unit.session.record(&[1, 2, 3, 4], now).unwrap();
            unit.flush();
            unit.run(|u| u.events.contains(&Event::Microphone(false)))
                .unwrap();
            // Late recordings must not reach the phone any more.
            unit.session.record(&[5, 6], now).unwrap();
            // The user leaves with the gesture.
            unit.session.goodbye(now).unwrap();
            unit.flush();
            unit.run(|u| u.events.contains(&Event::Closed)).unwrap();
        },
        |mut phone| {
            login(&mut phone);
            phone.discover();
            for (wish, answer) in [(1, 1), (2, 2), (3, 2), (4, 3)] {
                phone.send(0, 18, Out::new().int(1, wish).0);
                assert_eq!(number(&phone.expect(0, 19).body, 1), answer);
            }
            phone.send(0, 13, Out::new().int(1, 2).0);
            assert_eq!(number(&phone.expect(0, 14).body, 1), 2);
            phone.send(0, 11, Out::new().int(1, 99).bytes(3, "echo").0);
            let pong = phone.expect(0, 12).body;
            assert_eq!((number(&pong, 1), part(&pong, 2)), (99, &b"echo"[..]));

            assert_eq!(phone.open(10), 0);
            for (address, status, known) in
                [("aa:bb:cc:dd:ee:ff", 0, 1), ("11:22:33:44:55:66", -11, 0)]
            {
                phone.send(10, 0x8001, Out::new().bytes(1, address).int(2, 2).0);
                let answer = phone.expect(10, 0x8002).body;
                assert_eq!((number(&answer, 1), number(&answer, 2)), (status, known));
            }

            assert_eq!(phone.open(8), 0);
            phone.send(8, 0x8002, []);
            assert_eq!(number(&phone.expect(8, 0x8003).body, 1), 0);
            phone.start(9, 1, 0);
            phone.send(9, 0x8005, Out::new().int(1, 1).0);
            let answer = phone.expect(9, 0x8006).body;
            assert_eq!([1, 2].map(|f| number(&answer, f)), [0, 1]);

            let mut touches = Vec::new();
            for _ in 0..4 {
                let report = phone.expect(8, 0x8001).body;
                let event = part(&report, 3).to_vec();
                let fingers: Vec<_> = repeated(&event, 1)
                    .into_iter()
                    .map(|p| [1, 2, 3].map(|f| number(p, f)))
                    .collect();
                touches.push((number(&event, 3), number(&event, 2), fingers));
            }
            let (a, b) = ([10, 20, 0], [799, 467, 1]);
            assert_eq!(touches[0], (0, 0, vec![a]));
            assert_eq!(touches[1], (5, 1, vec![a, b]));
            assert_eq!(touches[2], (6, 0, vec![a, b]));
            assert_eq!(touches[3], (1, 0, vec![[700, 400, 1]]));

            assert_eq!(phone.expect(9, 0).body[8..], [1, 2, 3, 4]);
            phone.send(9, 0x8005, Out::new().int(1, 0).0);
            assert_eq!(number(&phone.expect(0, 15).body, 1), 1, "user's choice");
            phone.send(0, 16, []);
            assert!(
                !phone
                    .log
                    .iter()
                    .any(|m| m.channel == 9 && m.body.ends_with(&[5, 6]))
            );
        },
    );
}

#[test]
fn hostile_phones_end_the_session_only() {
    type Attack = fn(&mut Phone);
    let attacks: [(&str, Attack); 9] = [
        ("closed channel", |p| p.media(3, &[1])),
        ("media before the stream started", |p| {
            p.open(4);
            p.media(4, &[1]);
        }),
        ("short media message", |p| {
            p.start(4, 1, 0);
            p.send(4, 0, [1, 2, 3]);
        }),
        ("flow control", |p| {
            p.start(3, 3, 0);
            (0..121).for_each(|_| p.media(3, &[0; 100]));
            // Closing early would discard what the receiver has not read yet.
            let _ = std::io::copy(&mut p.stream, &mut std::io::sink());
        }),
        ("short varint", |p| p.send(0, 11, [0x08])),
        ("unencrypted message", |p| {
            p.secure = false;
            p.send(0, 11, [8, 1]);
            p.secure = true;
        }),
        ("fragment without a message", |p| {
            p.stream.write_all(&[0, 8, 0, 0]).unwrap();
        }),
        ("invalid frame header", |p| {
            p.stream.write_all(&[200, 3, 0, 1, 0]).unwrap();
        }),
        ("cannot decrypt", |p| {
            let mut record = vec![0, 11, 0, 45, 23, 3, 3, 0, 40];
            record.extend([7; 40]);
            p.stream.write_all(&record).unwrap();
        }),
    ];
    for (expected, attack) in attacks {
        let (error, ()) = both(
            Config::default(),
            Options::default(),
            |mut unit| unit.run(|_| false).unwrap_err().to_string(),
            |mut phone| {
                login(&mut phone);
                phone.discover();
                attack(&mut phone);
            },
        );
        assert!(error.contains(expected), "{expected}: {error}");
    }
    // Closed and unknown services are refused without ending anything.
    both(
        Config::default(),
        Options::default(),
        |mut unit| drop(unit.run(|_| false)),
        |mut phone| {
            login(&mut phone);
            assert_eq!(phone.open(7), -4);
            assert_eq!(phone.open(15), -4);
            phone.send(0, 200, [1, 2, 3]);
            assert_eq!(phone.open(3), 0);
            // A Pixel sends more than it was granted now and then.
            phone.start(3, 3, 0);
            (0..20).for_each(|_| phone.media(3, &[0; 100]));
            phone.send(0, 11, [8, 1]);
            phone.expect(0, 12);
        },
    );
}

#[test]
fn random_messages_never_panic() {
    let mut state = 88_172_645_463_325_252u64;
    let mut random = move |n: u64| {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        state % n
    };
    both(
        Config::default(),
        Options::default(),
        // Errors end sessions, so keep feeding the same one regardless.
        |mut unit| {
            while let Ok(frame) = frame::read(&mut unit.stream) {
                let _ = unit.session.receive(frame, Instant::now());
                unit.flush();
            }
        },
        |mut phone| {
            login(&mut phone);
            for channel in [1, 3, 4, 5, 6, 8, 9, 10] {
                phone.open(channel);
            }
            let mut stream = phone.stream.try_clone().unwrap();
            thread::spawn(move || std::io::copy(&mut stream, &mut std::io::sink()));
            let ranges = [0, 0x8000];
            for _ in 0..20_000 {
                let channel = random(12) as u8;
                let kind = ranges[random(2) as usize] + random(24) as u16;
                // Goodbyes would end the session for good.
                if matches!(kind, 15 | 16 | 0x8007) {
                    continue;
                }
                let size = random(24);
                let body: Vec<u8> = (0..size)
                    .map(|_| if random(2) == 0 { random(26) } else { random(256) } as u8)
                    .collect();
                let flags = if random(8) == 0 { mock::CONTROL } else { 0 };
                phone.send_as(channel, flags, kind, &body);
            }
            phone.stream.shutdown(std::net::Shutdown::Both).unwrap();
        },
    );
}

struct Files(PathBuf);

impl Files {
    fn new(name: &str) -> Self {
        let path =
            std::env::temp_dir().join(format!("car-projection-{name}-{}", std::process::id()));
        fs::create_dir_all(&path).unwrap();
        Self(path)
    }
    fn path(&self, name: &str) -> String {
        self.0.join(name).display().to_string()
    }
}

impl Drop for Files {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

/// Starts the whole program with a file in place of the panel.
fn start(
    files: &Files,
) -> (
    thread::JoinHandle<std::io::Result<()>>,
    std::net::SocketAddr,
) {
    let mut identity = fs::OpenOptions::new();
    let identity = identity.write(true).create(true).truncate(true).mode(0o600);
    let mut identity = identity.open(files.path("identity.pem")).unwrap();
    identity.write_all(mock::HEAD_UNIT.as_bytes()).unwrap();

    let (listener, address) = pair();
    drop(listener);
    let text = format!(
        "interface=lo\nport={}\nspeaker=none\nidentity={}\ndump={}",
        address.port(),
        files.path("identity.pem"),
        files.path("video.h264"),
    );
    let config = Config::parse(&text).unwrap();
    let run = move || receiver::run(config, mock::ROOT.as_bytes());
    (thread::spawn(run), address)
}

#[test]
fn the_receiver_gives_up_on_a_phone_that_never_works() {
    let files = Files::new("refused");
    let (receiver, address) = start(&files);
    for _ in 0..3 {
        let options = Options {
            identity: mock::STRANGER,
            ..Options::default()
        };
        let mut phone = Phone::connect(address, &options).unwrap();
        phone.version();
        assert_eq!(phone.authenticate(), -3);
        // It listens again once this connection is over.
        drop(phone);
        thread::sleep(Duration::from_millis(300));
    }
    let error = receiver.join().unwrap().unwrap_err().to_string();
    assert!(error.contains("UnknownIssuer"), "{error}");
}

#[test]
fn the_receiver_shows_a_complete_session() {
    let files = Files::new("session");
    let (receiver, address) = start(&files);

    // The first connection breaks, the receiver waits for another.
    let mut phone = Phone::connect(address, &Options::default()).unwrap();
    login(&mut phone);
    drop(phone);

    let mut phone = Phone::connect(address, &Options::default()).unwrap();
    login(&mut phone);
    phone.discover();
    let window = phone.start(3, 3, 7);
    assert_eq!(number(&phone.expect(3, 0x8008).body, 1), 1, "video focus");
    phone.start(4, 1, 2);

    let mut sent = Vec::new();
    let mut open = 0;
    for (parameters, unit) in units(&VIDEO.repeat(20)) {
        if parameters {
            phone.send(3, 1, &unit);
        } else {
            phone.media(3, &unit);
        }
        sent.extend(unit);
        phone.media(4, &[0; 3840]);
        assert_eq!(number(&phone.expect(4, 0x8004).body, 1), 2);
        open += 1;
        while open == window {
            let ack = phone.expect(3, 0x8004).body;
            assert_eq!(number(&ack, 1), 7);
            open -= number(&ack, 2);
        }
    }
    // A picture above the size of one fragment.
    let big = [&[0, 0, 0, 1, 9][..], &vec![0x55; 300_000]].concat();
    phone.media(3, &big);
    sent.extend(big);
    while open >= 0 {
        open -= number(&phone.expect(3, 0x8004).body, 2);
    }

    // "Exit" on the phone's screen returns to the launcher.
    phone.send(3, 0x8007, Out::new().int(2, 2).int(3, 2).0);
    assert_eq!(number(&phone.expect(3, 0x8008).body, 1), 2);
    phone.expect(0, 15);
    phone.send(0, 16, []);
    receiver.join().unwrap().unwrap();
    assert!(fs::read(files.path("video.h264")).unwrap() == sent);
}
