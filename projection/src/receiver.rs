//! The program on screen: waits for a phone, runs a session, returns.
//!
//! Every blocking source has a thread that sends to one queue. The main thread
//! owns the protocol state and is the only one that writes to the phone.
use crate::{
    Result, audio, bad,
    bluetooth::daemon::SOCKET,
    config::{Config, View, private_file},
    font::Page,
    frame::{self, Frame},
    german,
    language::Language,
    net::{self, Link},
    screen::{self, Command, Dump, Panel, Screen},
    session::{Action, Bluetooth, Event, Session, Touch, VIDEO},
    tls::{Identity, Tls, Verifier},
    touch, usb,
};
use std::{
    io::{BufRead, BufReader, Error, Write},
    net::Shutdown,
    os::{fd::AsRawFd, unix::net::UnixStream},
    path::Path,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc::{Receiver as Queue, RecvTimeoutError, Sender, SyncSender, channel, sync_channel},
    },
    thread,
    time::{Duration, Instant},
};

/// Without a phone or a touch the launcher returns after this time.
const PATIENCE: Duration = Duration::from_secs(120);
/// Connections in a row that may fail before Android Auto starts.
const ATTEMPTS: u32 = 3;
const TICK: Duration = Duration::from_millis(500);

enum Input {
    Phone(Link),
    /// Tagged with the session it belongs to.
    Frame(u32, Result<Frame>),
    Touch(touch::Input),
    Shown(Option<String>),
    Played(u8, u32),
    Recorded(Vec<u8>),
    /// A line from the Bluetooth daemon.
    Daemon(String),
}

enum End {
    /// The user or the phone ended projection.
    Finished,
    /// The connection broke. The phone may come back.
    Lost(Error),
    /// It broke before both sides agreed to start.
    Refused(Error),
    /// The video cannot be shown.
    Failed(Error),
}

pub struct Receiver {
    config: Config,
    identity: Identity,
    verifier: Arc<Verifier>,
    view: View,
    size: (u32, u32),
    inputs: Queue<Input>,
    /// Cloned for every thread that reports something.
    sender: SyncSender<Input>,
    screen: Sender<Command>,
    speaker: Sender<audio::Command>,
    /// Whether a new phone may connect.
    door: Arc<AtomicBool>,
    recording: Arc<AtomicBool>,
    /// Connection to the Bluetooth daemon.
    daemon: Option<UnixStream>,
    bluetooth: Option<Bluetooth>,
    sessions: u32,
    /// Why the program itself is ending the session.
    failure: Option<Error>,
    language: Language,
}

/// The one chosen in the launcher.
fn language() -> Language {
    let read = |path| std::fs::read(path).unwrap_or_default();
    Language::new(&read("/etc/car-language"), &read("/etc/car-country"))
}

/// Runs until projection ends. `root` is the PEM certificate that phones must
/// be signed by.
pub fn run(config: Config, root: &[u8]) -> Result<()> {
    Receiver::new(config, root)?.run()
}

impl Receiver {
    fn new(config: Config, root: &[u8]) -> Result<Self> {
        let identity = private_file(Path::new(&config.identity))?;
        let identity = Identity::from_pem(identity.as_bytes())?;
        let verifier = Arc::new(Verifier::new(root)?);
        let (sender, inputs) = sync_channel(64);

        // The display is opened on its own thread, which keeps it.
        let (screen, commands) = channel();
        let (opened, open) = channel();
        let (dump, hd, send) = (config.dump.clone(), config.hd, sender.clone());
        thread::spawn(move || {
            let screen: Result<Box<dyn Screen>> = match dump {
                Some(path) => Dump::create(&path).map(|s| -> Box<dyn Screen> { Box::new(s) }),
                None => Panel::open().map(|s| -> Box<dyn Screen> { Box::new(s) }),
            };
            match screen {
                Err(e) => drop(opened.send(Err(e))),
                Ok(mut screen) => {
                    let size = screen.size();
                    let _ = opened.send(Ok(size));
                    let view = View::new(hd, size);
                    screen::draw(&mut *screen, view, &commands, |error| {
                        let _ = send.send(Input::Shown(error));
                    });
                }
            }
        });
        let size = open.recv().map_err(bad)??;
        let view = View::new(config.hd, size);

        if config.dump.is_none() {
            // Without a way to leave, the display would be stuck.
            let panel = touch::Panel::open()?;
            let send = sender.clone();
            thread::spawn(move || {
                let send = |input| send.send(Input::Touch(input)).is_ok();
                if let Err(e) = panel.run(size, send) {
                    eprintln!("touch panel: {e}");
                }
            });
        }

        let (speaker, sounds) = channel();
        let (devices, send) = (config.speakers.clone(), sender.clone());
        thread::spawn(move || {
            audio::play(devices, &sounds, |channel, count| {
                let _ = send.send(Input::Played(channel, count));
            });
        });

        let door = Arc::new(AtomicBool::new(false));
        let (open, send, settings) = (Arc::clone(&door), sender.clone(), config.clone());
        thread::spawn(move || {
            admit(&settings, &open, |link| {
                send.send(Input::Phone(link)).is_ok()
            });
        });

        Ok(Self {
            config,
            identity,
            verifier,
            view,
            size,
            inputs,
            sender,
            screen,
            speaker,
            door,
            recording: Arc::default(),
            daemon: None,
            bluetooth: None,
            sessions: 0,
            failure: None,
            language: language(),
        })
    }

    fn run(mut self) -> Result<()> {
        let mut note = String::from("Waiting for your phone");
        let mut attempts = 0;
        loop {
            let Some(link) = self.wait(&note)? else {
                return Ok(());
            };
            let end = self.session(link);
            self.recording.store(false, Ordering::Relaxed);
            match end? {
                End::Finished => return Ok(()),
                End::Failed(e) => return Err(e),
                End::Refused(e) if attempts + 1 == ATTEMPTS => return Err(e),
                End::Refused(e) => {
                    attempts += 1;
                    eprintln!("no session: {e}");
                    note = "The connection failed. Is a VPN running on the phone?".into();
                }
                End::Lost(e) => {
                    attempts = 0;
                    eprintln!("session ended: {e}");
                    note = "Connection lost, waiting for your phone".into();
                }
            }
        }
    }

    fn show(&self, page: Page) {
        let page = german::translate(page, self.language);
        let _ = self.screen.send(Command::Page(page));
    }

    fn tell(&mut self, line: &str) {
        if let Some(Err(e)) = self.daemon.as_mut().map(|d| writeln!(d, "{line}")) {
            eprintln!("Bluetooth daemon: {e}");
        }
    }

    /// Waits for a connection. Returns None if the user gives up.
    fn wait(&mut self, note: &str) -> Result<Option<Link>> {
        self.door.store(true, Ordering::Relaxed);
        // A new connection asks the daemon to send the phone again.
        if let Some(old) = self.daemon.take() {
            let _ = old.shutdown(Shutdown::Both);
        }
        self.daemon = daemon(&self.sender)
            .inspect_err(|e| eprintln!("Bluetooth daemon: {e}"))
            .ok();
        let mut waiting = Waiting::new(note, &self.config.name, self.daemon.is_some());
        self.bluetooth = None;
        let mut deadline = Instant::now() + PATIENCE;
        self.show(waiting.page());
        loop {
            let left = deadline.saturating_duration_since(Instant::now());
            let input = match self.inputs.recv_timeout(left) {
                Ok(input) => input,
                Err(RecvTimeoutError::Timeout) => return Ok(None),
                Err(e) => return Err(bad(e)),
            };
            let page = waiting.page();
            match input {
                Input::Phone(link) => {
                    self.show(Page {
                        lines: vec!["Android Auto".into(), "Connecting to your phone".into()],
                        ..Page::default()
                    });
                    self.tell("busy");
                    return Ok(Some(link));
                }
                Input::Touch(touch::Input::Leave) => return Ok(None),
                Input::Touch(touch::Input::Touch(touch)) => {
                    deadline = Instant::now() + PATIENCE;
                    let finger = touch.fingers.get(touch.changed);
                    let (Action::Up, Some(&(_, x, y))) = (touch.action, finger) else {
                        continue;
                    };
                    match page.button((x, y), self.size) {
                        Some(EXIT) => return Ok(None),
                        Some(name) => {
                            if let Some(line) = waiting.press(name) {
                                self.tell(line);
                            }
                        }
                        None => {}
                    }
                }
                Input::Daemon(line) => match line.split_once(' ') {
                    Some(("own", address)) => {
                        self.bluetooth.get_or_insert_default().address = address.into();
                    }
                    Some(("paired", address)) => {
                        let bluetooth = self.bluetooth.get_or_insert_default();
                        bluetooth.paired.push(address.into());
                        waiting.paired();
                    }
                    Some(("code", number)) => {
                        deadline = Instant::now() + PATIENCE;
                        waiting.code = Some(number.into());
                    }
                    Some(("status", text)) => waiting.status(text),
                    _ => {}
                },
                // Left over from an earlier session.
                _ => {}
            }
            let new = waiting.page();
            if new != page {
                self.show(new);
            }
        }
    }

    fn session(&mut self, link: Link) -> Result<End> {
        let Link {
            mut reader,
            mut writer,
        } = link;
        self.sessions += 1;
        let number = self.sessions;
        let send = self.sender.clone();
        thread::spawn(move || {
            loop {
                let frame = frame::read(&mut reader);
                let failed = frame.is_err();
                if send.send(Input::Frame(number, frame)).is_err() || failed {
                    return;
                }
            }
        });

        let mut session = Session::new(
            Tls::client(&self.identity, Arc::clone(&self.verifier))?,
            self.config.clone(),
            self.view,
            self.bluetooth.clone(),
            Instant::now(),
        )?;
        let mut tick = Instant::now() + TICK;
        loop {
            // Also after an error, since it may explain it to the phone.
            let out = session.output();
            if !out.is_empty()
                && let Err(e) = writer.write_all(&out)
            {
                return Ok(broken(&session, e));
            }
            let now = Instant::now();
            let result = if now >= tick {
                tick = now + TICK;
                session.tick(now)
            } else {
                match self.inputs.recv_timeout(tick - now) {
                    Ok(input) => self.input(&mut session, number, input),
                    Err(RecvTimeoutError::Timeout) => Ok(()),
                    Err(e) => return Err(bad(e)),
                }
            };
            if let Err(e) = result {
                let _ = writer.write_all(&session.output());
                return Ok(broken(&session, e));
            }
            for event in session.events() {
                match event {
                    Event::Video(data) => {
                        let _ = self.screen.send(Command::Video(data));
                    }
                    Event::Audio(channel, data) => {
                        let _ = self.speaker.send(audio::Command::Play(channel, data));
                    }
                    Event::Stop(VIDEO) => self.show(Page {
                        lines: vec!["Android Auto".into(), "Paused by your phone".into()],
                        ..Page::default()
                    }),
                    Event::Stop(channel) => {
                        let _ = self.speaker.send(audio::Command::Stop(channel));
                    }
                    Event::Microphone(on) => self.record(on),
                    Event::Phone(name) => eprintln!("connected to {name}"),
                    Event::Closed => {
                        // The phone may be gone already, which is fine here.
                        let _ = writer.write_all(&session.output());
                        return Ok(match self.failure.take() {
                            Some(e) => End::Failed(e),
                            None => End::Finished,
                        });
                    }
                }
            }
        }
    }

    fn input(&mut self, session: &mut Session, number: u32, input: Input) -> Result<()> {
        let now = Instant::now();
        match input {
            Input::Frame(n, frame) if n == number => session.receive(frame?, now),
            Input::Touch(touch::Input::Leave) => session.goodbye(now),
            Input::Touch(touch::Input::Touch(touch)) => {
                session.touch(&scale(touch, self.size, self.view.visible()), now)
            }
            Input::Shown(None) => session.done(VIDEO, 1),
            Input::Shown(Some(error)) => {
                self.failure = Some(bad(format!("cannot show the video: {error}")));
                session.goodbye(now)
            }
            Input::Played(channel, count) => session.done(channel, count),
            Input::Recorded(pcm) => session.record(&pcm, now),
            Input::Frame(..) | Input::Phone(_) | Input::Daemon(_) => Ok(()),
        }
    }

    fn record(&mut self, on: bool) {
        self.recording.store(false, Ordering::Relaxed);
        if !on {
            return;
        }
        // Each recording has its own flag, so a late thread cannot continue.
        self.recording = Arc::new(AtomicBool::new(true));
        let (active, send) = (Arc::clone(&self.recording), self.sender.clone());
        let device = self.config.microphone.clone();
        thread::spawn(move || {
            let result = audio::record(device, |pcm| {
                active.load(Ordering::Relaxed) && send.send(Input::Recorded(pcm)).is_ok()
            });
            if let Err(e) = result {
                eprintln!("microphone: {e}");
            }
        });
    }
}

fn broken(session: &Session, e: Error) -> End {
    if session.is_running() {
        End::Lost(e)
    } else {
        End::Refused(e)
    }
}

/// Converts panel pixels to the phone's touchscreen.
fn scale(mut touch: Touch, from: (u32, u32), to: (u32, u32)) -> Touch {
    for (_, x, y) in &mut touch.fingers {
        *x = (*x * to.0 / from.0).min(to.0 - 1);
        *y = (*y * to.1 / from.1).min(to.1 - 1);
    }
    touch
}

/// Lets one phone in whenever `open` is set, by Wi-Fi or USB.
fn admit(config: &Config, open: &AtomicBool, mut send: impl FnMut(Link) -> bool) {
    let mut listener = None;
    let mut asked = Vec::new();
    let mut reported = false;
    loop {
        if !open.load(Ordering::Relaxed) {
            listener = None;
            thread::sleep(Duration::from_millis(100));
            continue;
        }
        if listener.is_none() {
            listener = net::listen(&config.interface, config.port)
                .inspect_err(|e| {
                    if !reported {
                        eprintln!("cannot listen for phones: {e}");
                    }
                    reported = true;
                })
                .ok();
        }
        let ready = listener
            .as_ref()
            .is_some_and(|l| net::poll(l.as_raw_fd(), libc::POLLIN, Some(TICK)).unwrap_or(false));
        let mut link = None;
        if ready {
            link = listener.take().and_then(|l| {
                net::accept(&l)
                    .inspect_err(|e| eprintln!("phone connection: {e}"))
                    .ok()
            });
        } else if config.usb {
            link = usb::scan(&mut asked);
        }
        if listener.is_none() && !ready {
            thread::sleep(TICK);
        }
        if let Some(link) = link {
            open.store(false, Ordering::Relaxed);
            if !send(link) {
                return;
            }
        }
    }
}

/// Registers with the Bluetooth daemon and forwards its messages.
fn daemon(sender: &SyncSender<Input>) -> Result<UnixStream> {
    let mut stream = UnixStream::connect(SOCKET)?;
    stream.write_all(b"receiver\n")?;
    let lines = BufReader::new(stream.try_clone()?).lines();
    let send = sender.clone();
    thread::spawn(move || {
        for line in lines.map_while(Result::ok) {
            if send.send(Input::Daemon(line)).is_err() {
                return;
            }
        }
    });
    Ok(stream)
}

const PAIR: &str = "Pair a phone";
const STOP: &str = "Stop pairing";
const EXIT: &str = "Exit";
const YES: &str = "Yes, pair";
const NO: &str = "No";

/// State of the screen before a phone connects.
struct Waiting {
    note: String,
    name: String,
    bluetooth: bool,
    pairing: bool,
    /// Number to compare with the phone.
    code: Option<String>,
}

impl Waiting {
    fn new(note: &str, name: &str, bluetooth: bool) -> Self {
        Self {
            note: note.into(),
            name: name.into(),
            bluetooth,
            pairing: false,
            code: None,
        }
    }

    fn status(&mut self, text: &str) {
        self.note = text.into();
        self.code = None;
    }

    fn paired(&mut self) {
        self.pairing = false;
        self.code = None;
    }

    /// Handles a button and returns the message for the daemon.
    fn press(&mut self, name: &str) -> Option<&'static str> {
        match name {
            PAIR => {
                self.pairing = true;
                Some("pair on")
            }
            STOP => {
                self.pairing = false;
                Some("pair off")
            }
            YES | NO => {
                self.code = None;
                self.note = "Pairing".into();
                Some(if name == YES { "yes" } else { "no" })
            }
            _ => None,
        }
    }

    fn page(&self) -> Page {
        if let Some(code) = &self.code {
            return Page {
                lines: vec![code.clone(), "Does your phone show the same number?".into()],
                buttons: [YES, NO],
            };
        }
        if self.pairing {
            return Page {
                lines: vec![
                    "Pair a phone".into(),
                    "Open the Bluetooth settings on your phone".into(),
                    format!("and choose {}.", self.name),
                ],
                buttons: [STOP, EXIT],
            };
        }
        let mut lines = vec!["Android Auto".into(), self.note.clone()];
        if !self.bluetooth {
            lines.push("Bluetooth is not available".into());
        }
        Page {
            lines,
            buttons: [if self.bluetooth { PAIR } else { "" }, EXIT],
        }
    }
}

/// Every page a user can meet, for `font`'s pictures.
#[cfg(test)]
pub fn example_pages() -> Vec<(&'static str, Page)> {
    let mut waiting = Waiting::new("Waiting for your phone", "car.rs", true);
    let mut pages = vec![("waiting", waiting.page())];
    waiting.press(PAIR);
    pages.push(("pairing", waiting.page()));
    waiting.code = Some("402817".into());
    pages.push(("code", waiting.page()));
    waiting.paired();
    waiting.status("Your phone could not connect (-3). Turn off its VPN.");
    pages.push(("vpn", waiting.page()));
    pages
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scales_touches_into_the_visible_area() {
        let touch = Touch {
            action: Action::Down,
            changed: 0,
            fingers: vec![(0, 0, 0), (1, 1023, 599), (2, 512, 300)],
        };
        let scaled = scale(touch, (1024, 600), (800, 468));
        assert_eq!(scaled.fingers, [(0, 0, 0), (1, 799, 467), (2, 400, 234)]);
    }

    #[test]
    fn pairing_needs_a_comparison() {
        let mut waiting = Waiting::new("WAITING", "car", true);
        assert_eq!(waiting.page().buttons, [PAIR, EXIT]);
        assert_eq!(waiting.press(PAIR), Some("pair on"));
        assert_eq!(waiting.page().lines.last().unwrap(), "and choose car.");
        waiting.code = Some("123456".into());
        assert_eq!(waiting.page().lines[0], "123456");
        assert_eq!(waiting.page().buttons, [YES, NO]);
        assert_eq!(waiting.press(NO), Some("no"));
        assert_eq!(waiting.page().buttons, [STOP, EXIT]);
        waiting.paired();
        assert_eq!(waiting.page().buttons, [PAIR, EXIT]);
        assert_eq!(Waiting::new("", "", false).page().buttons, ["", EXIT]);
    }
}
