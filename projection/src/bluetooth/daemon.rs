//! `car-projection bluetooth`: runs from boot, owns the controller and talks
//! to the receiver over a local socket while that is on screen.
//!
//! Lines from the receiver: `receiver`, `pair on`, `pair off`, `yes`, `no` and
//! `busy` once a session runs.
//! Lines to it: `own ADDRESS`, `paired ADDRESS`, `code NUMBER`, `status TEXT`.
//! The launcher asks with the single line `phones` instead.
use super::{
    Address, Port, Security,
    handshake::{AccessPoint, Handshake, Progress},
    keys::{self, Key},
    mgmt::{Event, Mgmt},
    sdp::{self, Record},
    time_limit,
};
use crate::{
    Result, bad,
    config::Config,
    net::{self, poll},
};
use std::{
    fs::{self, File},
    io::{BufRead, BufReader, Read, Write},
    os::{
        fd::AsRawFd,
        unix::{fs::PermissionsExt, net::UnixListener, net::UnixStream},
    },
    path::Path,
    sync::{Condvar, Mutex, MutexGuard, PoisonError},
    thread,
    time::{Duration, Instant},
};

pub const SOCKET: &str = "/run/car-projection.sock";
/// Written by the launcher when its user picks one phone.
const SELECTED: &str = "/etc/car-phone";
/// RFCOMM channels. Phones look them up, so the numbers do not matter.
const ANDROID_AUTO: u8 = 8;
const HEADSET: u8 = 3;

#[derive(Default)]
struct State {
    keys: Vec<Key>,
    /// The program that waits for a phone, with a number for each new one.
    receiver: Option<(u64, UnixStream)>,
    receivers: u64,
    /// The receiver has a phone, so the radio should be left alone.
    busy: bool,
    pairing: bool,
    /// The phone whose number is on screen.
    comparing: Option<Address>,
    /// The phone with an open Android Auto connection.
    phone: Option<Address>,
}

impl State {
    fn tell(&mut self, line: &str) {
        if let Some((_, stream)) = &mut self.receiver {
            // A receiver that is gone is noticed by its own thread.
            let _ = stream.write_all(format!("{line}\n").as_bytes());
        }
    }

    /// Paired, and the chosen phone if the user chose one.
    fn allows(&self, phone: Address) -> bool {
        let chosen = fs::read_to_string(SELECTED).ok();
        let chosen = chosen.and_then(|text| text.trim().parse::<Address>().ok());
        self.keys.iter().any(|k| k.address == phone) && chosen.is_none_or(|c| c == phone)
    }
}

struct Daemon {
    config: Config,
    own: Address,
    state: Mutex<State>,
    /// Signals a reason to look for a phone now.
    search: Condvar,
}

/// Runs until the controller disappears.
#[expect(
    clippy::exit,
    reason = "the threads wait in system calls that nothing interrupts"
)]
pub fn run(config: Config) -> Result<()> {
    if config.ssid.is_empty() || config.key.is_empty() {
        return Err(bad("the configuration lacks ssid or key"));
    }
    let keys = keys::load(Path::new(keys::PATH))?;
    let mut mgmt = Mgmt::open(config.hci)?;
    let own = loop {
        match mgmt.address() {
            Ok(own) => break own,
            Err(_) => thread::sleep(Duration::from_secs(1)),
        }
    };
    mgmt.start(&config.name, &keys)?;
    eprintln!("Bluetooth {own} ready, {} paired", keys.len());

    let _ = fs::remove_file(SOCKET);
    let local = UnixListener::bind(SOCKET)?;
    fs::set_permissions(SOCKET, fs::Permissions::from_mode(0o600))?;
    let discovery = Port::L2cap(sdp::PSM).listen(own, Security::None)?;
    let android_auto = Port::Rfcomm(ANDROID_AUTO).listen(own, Security::Compared)?;
    let headset = Port::Rfcomm(HEADSET).listen(own, Security::Paired)?;
    let daemon = Daemon {
        config,
        own,
        state: Mutex::new(State {
            keys,
            ..State::default()
        }),
        search: Condvar::new(),
    };
    let daemon = &daemon;
    let started = Instant::now();
    thread::scope(|scope| {
        scope.spawn(|| {
            loop {
                if let Err(e) = answer_discovery(&discovery) {
                    eprintln!("service discovery: {e}");
                    thread::sleep(Duration::from_secs(1));
                }
            }
        });
        scope.spawn(|| {
            loop {
                if let Err(e) = daemon.serve_phone(&android_auto) {
                    eprintln!("Android Auto over Bluetooth: {e}");
                    thread::sleep(Duration::from_secs(1));
                }
            }
        });
        // Phones may connect to the advertised headset service. Keeping the
        // connection would make them send calls here, without any sound.
        scope.spawn(|| while Port::Rfcomm(HEADSET).accept(&headset).is_ok() {});
        scope.spawn(|| {
            loop {
                daemon.call_phones();
                // Searching costs Wi-Fi throughput, so only hurry if someone
                // waits, or has just started the car.
                let state = daemon.state();
                let hurry =
                    state.receiver.is_some() || started.elapsed() < Duration::from_secs(180);
                let pause = if hurry { 3 } else { 20 };
                drop(
                    daemon
                        .search
                        .wait_timeout(state, Duration::from_secs(pause)),
                );
            }
        });
        scope.spawn(|| {
            for stream in local.incoming().flatten() {
                scope.spawn(|| {
                    if let Err(e) = daemon.serve_program(stream) {
                        eprintln!("local connection: {e}");
                    }
                });
            }
        });
        let error = loop {
            match mgmt.event() {
                Err(e) => break e,
                Ok(Event::Removed) => break bad("the Bluetooth controller is gone"),
                Ok(event) => {
                    if let Err(e) = daemon.event(event) {
                        eprintln!("Bluetooth event: {e}");
                    }
                }
            }
        };
        // The other threads wait in system calls, so end the whole process.
        eprintln!("car-projection: {error}");
        std::process::exit(1)
    })
}

fn answer_discovery(listener: &File) -> Result<()> {
    let records = [Record::android_auto(ANDROID_AUTO), Record::headset(HEADSET)];
    loop {
        let (mut phone, _) = Port::L2cap(sdp::PSM).accept(listener)?;
        // Anyone in range may ask, but not keep others waiting for long.
        time_limit(&phone, Duration::from_secs(3))?;
        let mut request = [0; 1024];
        while let Ok(n @ 1..) = phone.read(&mut request) {
            let request = request.get(..n).unwrap_or_default();
            if phone.write_all(&sdp::answer(request, &records)).is_err() {
                break;
            }
        }
    }
}

impl Daemon {
    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Commands use a socket of their own, because waiting for the answer on
    /// the event socket would drop events.
    fn control(&self) -> Result<Mgmt> {
        Mgmt::open(self.config.hci)
    }

    fn event(&self, event: Event) -> Result<()> {
        let mut state = self.state();
        match event {
            Event::Confirm(phone, Some(number)) if state.pairing => {
                state.comparing = Some(phone);
                state.tell(&format!("code {number:06}"));
            }
            Event::Confirm(phone, _) => {
                drop(state);
                eprintln!("refused to pair with {phone}");
                self.control()?.confirm(phone, false)?;
            }
            Event::NewKey(key) => {
                let phone = key.address;
                // A known phone may renew its key, others must be asked for.
                let known = state.keys.iter().any(|k| k.address == phone);
                if !known && !state.pairing {
                    eprintln!("ignored the key of unexpected device {phone}");
                    return Ok(());
                }
                state.comparing = None;
                let stored = keys::store(Path::new(keys::PATH), &mut state.keys, key);
                if stored.is_err() {
                    state.tell("status Cannot save the pairing");
                } else {
                    state.tell(&format!("paired {phone}"));
                }
                drop(state);
                self.set_pairing(false)?;
                stored?;
                self.search.notify_all();
            }
            Event::PairingFailed(phone) => {
                eprintln!("pairing with {phone} failed");
                state.comparing = None;
                state.tell("status Pairing failed, please try again");
            }
            Event::Removed => {}
        }
        Ok(())
    }

    fn access_point(&self) -> Result<AccessPoint> {
        let interface = net::interface(&self.config.interface)?;
        Ok(AccessPoint {
            ssid: self.config.ssid.clone(),
            key: self.config.key.clone(),
            bssid: net::mac_text(interface.mac),
            address: interface.address,
            port: self.config.port,
        })
    }

    /// Accepts one phone's Android Auto connection and keeps it open, so that
    /// a session can start again without another search.
    fn serve_phone(&self, listener: &File) -> Result<()> {
        let (mut stream, phone) = Port::Rfcomm(ANDROID_AUTO).accept(listener)?;
        if !self.state().allows(phone) {
            return Err(bad(format!("refused {phone}")));
        }
        eprintln!("{phone} offers Android Auto");
        self.state().phone = Some(phone);
        time_limit(&stream, Duration::from_secs(5))?;
        let result = self.guide(&mut stream);
        self.state().phone = None;
        eprintln!("{phone} disconnected");
        result
    }

    fn guide(&self, stream: &mut File) -> Result<()> {
        let mut handshake = Handshake::default();
        let mut started = 0;
        let mut complained = 0;
        let mut data = [0; 512];
        loop {
            let waiting = self.state().receiver.as_ref().map(|r| r.0);
            let point = waiting.and_then(|receiver| {
                self.access_point()
                    .inspect_err(|e| {
                        // Once per receiver, although this repeats.
                        if complained != receiver {
                            complained = receiver;
                            eprintln!("access point: {e}");
                            self.state().tell("status The Wi-Fi network is not ready");
                        }
                    })
                    .ok()
            });
            if let (Some(receiver), Some(point)) = (waiting, &point)
                && receiver != started
            {
                started = receiver;
                stream.write_all(&handshake.start(point))?;
                self.state().tell("status Phone found");
            }
            // Wake up regularly to notice a new receiver.
            let limit = Some(Duration::from_millis(200));
            if !poll(stream.as_raw_fd(), libc::POLLIN, limit)? {
                continue;
            }
            let n = stream.read(&mut data)?;
            if n == 0 {
                return Ok(());
            }
            let data = data.get(..n).unwrap_or_default();
            let answer = handshake.receive(data, point.as_ref(), |progress| {
                let text = match progress {
                    Progress::Joining => "status Your phone joins the Wi-Fi network".into(),
                    Progress::Joined => "status Your phone is connected, starting".into(),
                    Progress::Failed(status) => {
                        eprintln!("the phone reports status {status}");
                        format!("status Your phone could not connect ({status}). Turn off its VPN.")
                    }
                };
                self.state().tell(&text);
            })?;
            stream.write_all(&answer)?;
        }
    }

    /// Reaches out to paired phones. Android opens its Android Auto connection
    /// once a car connects to its headset service.
    fn call_phones(&self) {
        let phones: Vec<Address> = {
            let state = self.state();
            if state.phone.is_some() || state.pairing || state.busy {
                return;
            }
            let all = state.keys.iter().rev().map(|k| k.address);
            all.filter(|&a| state.allows(a)).collect()
        };
        for phone in phones {
            // Out of range is the normal case, not worth a message.
            if let Ok(connection) = self.call(phone) {
                for _ in 0..20 {
                    if self.state().phone.is_some() {
                        break;
                    }
                    thread::sleep(Duration::from_millis(500));
                }
                drop(connection);
                return;
            }
        }
    }

    fn call(&self, phone: Address) -> Result<File> {
        let limit = Duration::from_secs(8);
        for service in [sdp::HEADSET_GATEWAY, sdp::HANDS_FREE_GATEWAY] {
            let port = Port::L2cap(sdp::PSM);
            let mut discovery = port.connect(self.own, phone, Security::None, limit)?;
            discovery.write_all(&sdp::query(service))?;
            let mut answer = [0; 1024];
            let n = discovery.read(&mut answer)?;
            let answer = answer.get(..n).unwrap_or_default();
            if let Some(channel) = sdp::channel(answer)? {
                let port = Port::Rfcomm(channel);
                return port.connect(self.own, phone, Security::Paired, limit);
            }
        }
        Err(bad("the phone has no headset service"))
    }

    fn set_pairing(&self, on: bool) -> Result<()> {
        self.state().pairing = on;
        self.control()?.pairing(on)
    }

    fn serve_program(&self, mut stream: UnixStream) -> Result<()> {
        stream.set_write_timeout(Some(Duration::from_secs(1)))?;
        let mut lines = BufReader::new(stream.try_clone()?).lines();
        match lines.next().transpose()?.as_deref() {
            Some("phones") => {
                let phone = self.state().phone;
                if let Some(phone) = phone {
                    writeln!(stream, "{phone}")?;
                }
                return Ok(());
            }
            Some("receiver") => {}
            _ => return Err(bad("unknown request")),
        }
        let number = {
            let mut state = self.state();
            state.receivers += 1;
            let number = state.receivers;
            state.receiver = Some((number, stream));
            state.busy = false;
            state.tell(&format!("own {}", self.own));
            let known: Vec<_> = state.keys.iter().map(|k| k.address).collect();
            for phone in known {
                state.tell(&format!("paired {phone}"));
            }
            number
        };
        self.search.notify_all();
        for line in lines {
            let answer = match line?.as_str() {
                "busy" => {
                    self.state().busy = true;
                    Ok(())
                }
                "pair on" => self.set_pairing(true),
                "pair off" => self.set_pairing(false),
                reply @ ("yes" | "no") => {
                    let phone = self.state().comparing.take();
                    phone.map_or(Ok(()), |phone| {
                        self.control()?.confirm(phone, reply == "yes")
                    })
                }
                _ => Err(bad("unknown request")),
            };
            if let Err(e) = answer {
                eprintln!("request of the receiver: {e}");
                self.state().tell("status Bluetooth error");
            }
        }
        let mut state = self.state();
        let current = state.receiver.as_ref().is_some_and(|r| r.0 == number);
        if current {
            state.receiver = None;
            state.busy = false;
            drop(state);
            self.set_pairing(false)?;
        }
        Ok(())
    }
}

/// Prints the phone that is ready for Android Auto, for the launcher.
pub fn print_phones() -> Result<()> {
    let mut stream = UnixStream::connect(SOCKET)?;
    stream.write_all(b"phones\n")?;
    let mut text = String::new();
    stream.read_to_string(&mut text)?;
    print!("{text}");
    Ok(())
}
