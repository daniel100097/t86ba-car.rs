//! The Android Auto protocol without any input or output: frames and events go
//! in, bytes for the phone and [`Event`]s for the rest of the program come out.
//!
//! Order: version, TLS handshake, service discovery, then channels that the
//! phone opens. A service's id is also its channel number.
use crate::{
    Result, bad,
    config::{Config, View},
    frame::{self, Assembler, CONTROL, ENCRYPTED, Frame, Message},
    number,
    tls::Tls,
    wire::{Out, bytes, int},
};
use std::time::{Duration, Instant};

const SENSORS: u8 = 1;
pub const VIDEO: u8 = 3;
pub const MEDIA: u8 = 4;
pub const GUIDANCE: u8 = 5;
pub const SYSTEM: u8 = 6;
const INPUT: u8 = 8;
pub const MICROPHONE: u8 = 9;
const BLUETOOTH: u8 = 10;

// Messages on channel 0, and channel management on the others.
const VERSION_REQUEST: u16 = 1;
const VERSION_RESPONSE: u16 = 2;
const TLS: u16 = 3;
const AUTH_COMPLETE: u16 = 4;
const DISCOVERY_REQUEST: u16 = 5;
const DISCOVERY_RESPONSE: u16 = 6;
const OPEN_REQUEST: u16 = 7;
const OPEN_RESPONSE: u16 = 8;
const CLOSE: u16 = 9;
const PING_REQUEST: u16 = 11;
const PING_RESPONSE: u16 = 12;
const NAVIGATION_REQUEST: u16 = 13;
const NAVIGATION_FOCUS: u16 = 14;
const BYE_REQUEST: u16 = 15;
const BYE_RESPONSE: u16 = 16;
const AUDIO_REQUEST: u16 = 18;
const AUDIO_FOCUS: u16 = 19;
const FRAMING_ERROR: u16 = 0xffff;

// Media channels.
const DATA: u16 = 0;
const CODEC_CONFIG: u16 = 1;
const SETUP: u16 = 0x8000;
const START: u16 = 0x8001;
const STOP: u16 = 0x8002;
const SETUP_RESPONSE: u16 = 0x8003;
const ACK: u16 = 0x8004;
const MICROPHONE_REQUEST: u16 = 0x8005;
const MICROPHONE_RESPONSE: u16 = 0x8006;
const VIDEO_FOCUS_REQUEST: u16 = 0x8007;
const VIDEO_FOCUS: u16 = 0x8008;

// The other services number their messages from here.
const REQUEST: u16 = 0x8001;
const RESPONSE: u16 = 0x8002;
const REPORT: u16 = 0x8003;

const OK: i64 = 0;
const AUTHENTICATION_FAILURE: i64 = -3;
const INVALID_SERVICE: i64 = -4;
const INVALID_SENSOR: i64 = -9;
const BLUETOOTH_UNAVAILABLE: i64 = -11;
const KEY_NOT_BOUND: i64 = -18;

const DRIVING_STATUS: i64 = 13;
const NIGHT_MODE: i64 = 10;
/// No video, keyboard or setup, and short messages. Voice input stays on.
const RESTRICTED: i64 = 1 | 2 | 8 | 16;

/// Media messages the phone may send before the first is acknowledged.
pub const VIDEO_WINDOW: u32 = 4;
pub const AUDIO_WINDOW: u32 = 16;

/// Phones exceed the window now and then. Only end the session when far more
/// piles up than this program should hold.
const TOLERATED: u32 = 120;

const HANDSHAKE_TIME: Duration = Duration::from_secs(15);
/// Generous because a phone's Wi-Fi scan can leave the channel for seconds.
const SILENCE: Duration = Duration::from_secs(15);
const PING: Duration = Duration::from_secs(2);
const GOODBYE: Duration = Duration::from_secs(1);

#[derive(Debug, PartialEq, Eq)]
pub enum Event {
    /// Parameter sets or an access unit in Annex B form. Each needs one
    /// [`Session::done`], as does every `Audio`.
    Video(Vec<u8>),
    /// 16 bit little endian PCM. Media is 48 kHz stereo, the rest 16 kHz mono.
    Audio(u8, Vec<u8>),
    /// The stream ended. Drop what is queued.
    Stop(u8),
    Microphone(bool),
    /// The phone's name from service discovery.
    Phone(String),
    /// The session ended in the regular way.
    Closed,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action {
    Down,
    Up,
    Move,
    PointerDown,
    PointerUp,
}

/// All touching fingers as (id, x, y) in [`View::visible`] coordinates, and
/// which of them changed. A lifted finger is still listed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Touch {
    pub action: Action,
    pub changed: usize,
    pub fingers: Vec<(u32, u32, u32)>,
}

/// With `CAR_PROJECTION_TRACE` set, every message except media data goes to the log.
fn trace(way: &str, channel: u8, control: bool, message: &[u8]) {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    let kind = message.first_chunk().map(|k| u16::from_be_bytes(*k));
    if !ON.get_or_init(|| std::env::var_os("CAR_PROJECTION_TRACE").is_some())
        || (matches!(kind, Some(DATA | ACK)) && channel != 0 || channel == INPUT)
    {
        return;
    }
    let digit = |n: u8| char::from_digit(n.into(), 16).unwrap_or('?');
    let shown = message.iter().skip(2).take(700);
    let hex: String = shown.flat_map(|b| [digit(b >> 4), digit(b & 15)]).collect();
    eprintln!(
        "{way} ch {channel}{} {:#06x} [{}] {hex}",
        if control { "c" } else { "" },
        kind.unwrap_or(0),
        message.len(),
    );
}

#[derive(Debug, PartialEq)]
enum Phase {
    Version,
    Handshake,
    Running,
    /// Waiting for the answer to our goodbye.
    Leaving(Instant),
    Closed,
}

#[derive(Clone, Copy, Default)]
struct Stream {
    open: bool,
    id: i64,
    started: bool,
    unacknowledged: u32,
}

/// What the Bluetooth daemon knows, for the phone's pairing questions.
#[derive(Clone, Debug, Default)]
pub struct Bluetooth {
    pub address: String,
    pub paired: Vec<String>,
}

pub struct Session {
    tls: Tls,
    config: Config,
    view: View,
    bluetooth: Option<Bluetooth>,
    phase: Phase,
    assembler: Assembler,
    channels: [Stream; frame::CHANNELS],
    started: Instant,
    heard: Instant,
    pinged: Instant,
    events: Vec<Event>,
    out: Vec<u8>,
}

impl Session {
    pub fn new(
        tls: Tls,
        config: Config,
        view: View,
        bluetooth: Option<Bluetooth>,
        now: Instant,
    ) -> Result<Self> {
        let mut session = Self {
            tls,
            config,
            view,
            bluetooth,
            phase: Phase::Version,
            assembler: Assembler::new(VIDEO),
            channels: Default::default(),
            started: now,
            heard: now,
            pinged: now,
            events: Vec::new(),
            out: Vec::new(),
        };
        // Version 1.7. Phones speaking 5.0 or later no longer wait until audio
        // was played, which would need another form of flow control.
        session.send(0, VERSION_REQUEST, [0, 1, 0, 7])?;
        Ok(session)
    }

    /// Bytes to write to the phone. Call after every other method.
    pub fn output(&mut self) -> Vec<u8> {
        std::mem::take(&mut self.out)
    }

    pub fn events(&mut self) -> Vec<Event> {
        std::mem::take(&mut self.events)
    }

    pub fn is_running(&self) -> bool {
        self.phase == Phase::Running
    }

    /// Takes one frame from the phone. After an error the session is over, but
    /// [`Session::output`] may still hold a last message.
    pub fn receive(&mut self, frame: Frame, now: Instant) -> Result<()> {
        if self.phase == Phase::Closed {
            return Ok(());
        }
        self.heard = now;
        let encrypted = frame.flags & ENCRYPTED != 0;
        let secure = matches!(self.phase, Phase::Running | Phase::Leaving(_));
        if encrypted != secure {
            return Err(bad(if secure {
                "unencrypted message after the handshake"
            } else {
                "encrypted message before the handshake"
            }));
        }
        let plain = if encrypted {
            self.tls.open(&frame.payload)?
        } else {
            frame.payload
        };
        let message = self
            .assembler
            .push(frame.channel, frame.flags, frame.total, plain)
            .inspect_err(|_| {
                let _ = self.send(0, FRAMING_ERROR, []);
            })?;
        if let Some(m) = &message {
            trace(
                "<",
                m.channel,
                m.control,
                &[&m.kind.to_be_bytes(), m.body()].concat(),
            );
        }
        match message {
            Some(message) if secure => self.dispatch(&message),
            Some(message) => self.setup(&message),
            None => Ok(()),
        }
    }

    fn setup(&mut self, message: &Message) -> Result<()> {
        match (&self.phase, message.channel, message.kind) {
            (Phase::Version, 0, VERSION_RESPONSE) => {
                // Major, minor, status. Newer phones append options.
                match message.body() {
                    [_, 1, _, _, 0, 0, ..] => {}
                    _ => return Err(bad("the phone refused protocol version 1.7")),
                }
                self.phase = Phase::Handshake;
                self.send_tls()
            }
            (Phase::Handshake, 0, TLS) => {
                let result = self.tls.handshake(message.body());
                self.send_tls()?;
                if let Err(e) = result {
                    let status = Out::new().int(1, AUTHENTICATION_FAILURE);
                    self.send(0, AUTH_COMPLETE, status.0)?;
                    return Err(bad(format!("TLS handshake failed: {e}")));
                }
                if !self.tls.is_handshaking() {
                    self.send(0, AUTH_COMPLETE, Out::new().int(1, OK).0)?;
                    self.phase = Phase::Running;
                }
                Ok(())
            }
            (_, 0, BYE_REQUEST) => {
                self.phase = Phase::Closed;
                Err(bad(format!(
                    "the phone declined the connection, reason {}",
                    int(message.body(), 1)?.unwrap_or(0)
                )))
            }
            (phase, channel, kind) => Err(bad(format!(
                "message {kind} on channel {channel} in phase {phase:?}"
            ))),
        }
    }

    fn send_tls(&mut self) -> Result<()> {
        let records = self.tls.pending()?;
        if !records.is_empty() {
            self.send(0, TLS, records)?;
        }
        Ok(())
    }

    /// Queues a message, encrypted once the handshake is over.
    fn send(&mut self, channel: u8, kind: u16, body: impl AsRef<[u8]>) -> Result<()> {
        self.send_as(channel, 0, kind, body)
    }

    fn send_as(
        &mut self,
        channel: u8,
        mut flags: u8,
        kind: u16,
        body: impl AsRef<[u8]>,
    ) -> Result<()> {
        let message = [&kind.to_be_bytes(), body.as_ref()].concat();
        trace(">", channel, flags & CONTROL != 0, &message);
        let secure = matches!(self.phase, Phase::Running | Phase::Leaving(_));
        if secure {
            flags |= ENCRYPTED;
        }
        let tls = &mut self.tls;
        frame::write(&mut self.out, channel, flags, &message, |part, out| {
            if secure {
                return tls.seal(part, out);
            }
            out.extend_from_slice(part);
            Ok(())
        })
    }

    fn stream(&mut self, channel: u8) -> Result<&mut Stream> {
        self.channels
            .get_mut(usize::from(channel))
            .ok_or_else(|| bad("invalid channel"))
    }

    const fn offered(&self, channel: u8) -> bool {
        match channel {
            SENSORS | VIDEO | MEDIA | GUIDANCE | SYSTEM | INPUT | MICROPHONE => true,
            BLUETOOTH => self.bluetooth.is_some(),
            _ => false,
        }
    }

    fn dispatch(&mut self, message: &Message) -> Result<()> {
        if message.channel == 0 {
            return self.control(message);
        }
        if message.control {
            return self.manage(message);
        }
        if !self.stream(message.channel)?.open {
            return Err(bad("message on a closed channel"));
        }
        match message.channel {
            VIDEO | MEDIA | GUIDANCE | SYSTEM => self.media(message),
            MICROPHONE => self.microphone(message),
            INPUT if message.kind == RESPONSE => {
                // Key bindings. This head unit has no keys to bind.
                let wanted = bytes(message.body(), 1)?.is_some_and(|keys| !keys.is_empty())
                    || int(message.body(), 1)?.is_some();
                let status = if wanted { KEY_NOT_BOUND } else { OK };
                self.send(INPUT, REPORT, Out::new().int(1, status).0)
            }
            SENSORS if message.kind == REQUEST => self.sensor(message),
            BLUETOOTH if message.kind == REQUEST => self.pairing(message),
            _ => Ok(()),
        }
    }

    fn control(&mut self, message: &Message) -> Result<()> {
        let body = message.body();
        match message.kind {
            DISCOVERY_REQUEST => {
                let name = bytes(body, 5)?.or(bytes(body, 4)?).unwrap_or_default();
                let name: String = String::from_utf8_lossy(name).chars().take(64).collect();
                self.events.push(Event::Phone(name));
                let services = self.services();
                self.send(0, DISCOVERY_RESPONSE, services)
            }
            PING_REQUEST => {
                let mut pong = Out::new().int(1, int(body, 1)?.unwrap_or(0));
                if let Some(data) = bytes(body, 3)?.filter(|data| data.len() <= 1024) {
                    pong = pong.bytes(2, data);
                }
                self.send(0, PING_RESPONSE, pong.0)
            }
            // There is no built-in navigation or radio that could compete.
            NAVIGATION_REQUEST => self.send(0, NAVIGATION_FOCUS, Out::new().int(1, 2).0),
            AUDIO_REQUEST => {
                let state = match int(body, 1)? {
                    Some(1) => 1,     // gain
                    Some(2 | 3) => 2, // transient gain
                    _ => 3,           // released, so lost
                };
                self.send(0, AUDIO_FOCUS, Out::new().int(1, state).0)
            }
            BYE_REQUEST => {
                self.send(0, BYE_RESPONSE, [])?;
                self.close();
                Ok(())
            }
            BYE_RESPONSE => {
                self.close();
                Ok(())
            }
            FRAMING_ERROR => Err(bad("the phone reports a framing error")),
            // Battery level, voice sessions and whatever later versions add.
            _ => Ok(()),
        }
    }

    fn close(&mut self) {
        if self.phase != Phase::Closed {
            self.phase = Phase::Closed;
            self.events.push(Event::Closed);
        }
    }

    fn manage(&mut self, message: &Message) -> Result<()> {
        let channel = message.channel;
        match message.kind {
            OPEN_REQUEST => {
                let service = int(message.body(), 2)?;
                let valid = service == Some(channel.into()) && self.offered(channel);
                let status = if valid { OK } else { INVALID_SERVICE };
                if valid {
                    *self.stream(channel)? = Stream {
                        open: true,
                        ..Stream::default()
                    };
                }
                self.send_as(channel, CONTROL, OPEN_RESPONSE, Out::new().int(1, status).0)
            }
            CLOSE => {
                *self.stream(channel)? = Stream::default();
                self.events.push(match channel {
                    MICROPHONE => Event::Microphone(false),
                    _ => Event::Stop(channel),
                });
                Ok(())
            }
            _ => Ok(()),
        }
    }

    fn media(&mut self, message: &Message) -> Result<()> {
        let channel = message.channel;
        let body = message.body();
        let window = if channel == VIDEO {
            VIDEO_WINDOW
        } else {
            AUDIO_WINDOW
        };
        let data = match message.kind {
            SETUP => {
                // Status 2 is ready. The only configuration is number 0.
                let ready = Out::new().int(1, 2).int(2, window.into()).int(3, 0);
                self.send(channel, SETUP_RESPONSE, ready.0)?;
                if channel == VIDEO {
                    self.send(channel, VIDEO_FOCUS, Out::new().int(1, 1).int(2, 0).0)?;
                }
                return Ok(());
            }
            START => {
                let id = int(body, 1)?.unwrap_or(0);
                let stream = self.stream(channel)?;
                stream.id = id;
                stream.started = true;
                stream.unacknowledged = 0;
                return Ok(());
            }
            STOP => {
                self.stream(channel)?.started = false;
                self.events.push(Event::Stop(channel));
                return Ok(());
            }
            VIDEO_FOCUS_REQUEST if channel == VIDEO => {
                if matches!(int(body, 2)?, Some(2 | 3)) {
                    // The user chose "exit" on the phone's screen: back to the
                    // launcher, which needs the display for itself.
                    self.send(channel, VIDEO_FOCUS, Out::new().int(1, 2).int(2, 0).0)?;
                    return self.goodbye(self.heard);
                }
                return self.send(channel, VIDEO_FOCUS, Out::new().int(1, 1).int(2, 0).0);
            }
            CODEC_CONFIG => body,
            // The timestamp is of no use without a clock shared by all streams.
            DATA => body.get(8..).ok_or_else(|| bad("short media message"))?,
            _ => return Ok(()),
        };
        let stream = self.stream(channel)?;
        if !stream.started {
            return Err(bad("media before the stream started"));
        }
        // Bounds the memory that a phone can make us queue.
        stream.unacknowledged += 1;
        if stream.unacknowledged > TOLERATED {
            return Err(bad("the phone ignores flow control"));
        }
        let data = data.to_vec();
        self.events.push(if channel == VIDEO {
            Event::Video(data)
        } else {
            Event::Audio(channel, data)
        });
        Ok(())
    }

    /// Acknowledges media that has been shown, played or dropped.
    pub fn done(&mut self, channel: u8, count: u32) -> Result<()> {
        let stream = self.stream(channel)?;
        let count = count.min(stream.unacknowledged);
        if !stream.started || count == 0 {
            return Ok(()); // left over from an earlier stream
        }
        stream.unacknowledged -= count;
        let ack = Out::new().int(1, stream.id).int(2, count.into());
        if self.phase == Phase::Running {
            self.send(channel, ACK, ack.0)?;
        }
        Ok(())
    }

    fn microphone(&mut self, message: &Message) -> Result<()> {
        match message.kind {
            SETUP => {
                let ready = Out::new().int(1, 2).int(2, 1).int(3, 0);
                self.send(MICROPHONE, SETUP_RESPONSE, ready.0)
            }
            MICROPHONE_REQUEST => {
                let open = int(message.body(), 1)? == Some(1);
                let stream = self.stream(MICROPHONE)?;
                stream.started = open;
                stream.id += i64::from(open);
                let answer = Out::new().int(1, OK).int(2, stream.id);
                self.events.push(Event::Microphone(open));
                self.send(MICROPHONE, MICROPHONE_RESPONSE, answer.0)
            }
            _ => Ok(()), // acknowledgements
        }
    }

    /// Sends recorded 16 kHz mono PCM.
    pub fn record(&mut self, pcm: &[u8], now: Instant) -> Result<()> {
        if self.phase != Phase::Running || !self.stream(MICROPHONE)?.started {
            return Ok(());
        }
        let time = self.micros(now).to_be_bytes();
        self.send(MICROPHONE, DATA, [&time, pcm].concat())
    }

    fn micros(&self, now: Instant) -> u64 {
        let time = now.duration_since(self.started);
        u64::try_from(time.as_micros()).unwrap_or(u64::MAX)
    }

    fn sensor(&mut self, message: &Message) -> Result<()> {
        let kind = int(message.body(), 1)?;
        let value = match kind {
            Some(DRIVING_STATUS) if self.config.parked => 0,
            Some(DRIVING_STATUS) => RESTRICTED,
            Some(NIGHT_MODE) => self.config.night.into(),
            _ => return self.send(SENSORS, RESPONSE, Out::new().int(1, INVALID_SENSOR).0),
        };
        self.send(SENSORS, RESPONSE, Out::new().int(1, OK).0)?;
        // In a report the field number is the sensor type.
        let field = if kind == Some(NIGHT_MODE) { 10 } else { 13 };
        let report = Out::new().message(field, Out::new().int(1, value));
        self.send(SENSORS, REPORT, report.0)
    }

    fn pairing(&mut self, message: &Message) -> Result<()> {
        let phone = bytes(message.body(), 1)?.unwrap_or_default();
        let paired = self
            .bluetooth
            .iter()
            .flat_map(|b| &b.paired)
            .any(|p| p.as_bytes().eq_ignore_ascii_case(phone));
        // New phones are paired from the waiting screen only.
        let status = if paired { OK } else { BLUETOOTH_UNAVAILABLE };
        let answer = Out::new().int(1, status).int(2, paired.into());
        self.send(BLUETOOTH, RESPONSE, answer.0)
    }

    pub fn touch(&mut self, touch: &Touch, now: Instant) -> Result<()> {
        if self.phase != Phase::Running || !self.stream(INPUT)?.open {
            return Ok(());
        }
        let action = match touch.action {
            Action::Down => 0,
            Action::Up => 1,
            Action::Move => 2,
            Action::PointerDown => 5,
            Action::PointerUp => 6,
        };
        let mut event = Out::new();
        for &(id, x, y) in &touch.fingers {
            let finger = Out::new()
                .int(1, x.into())
                .int(2, y.into())
                .int(3, id.into());
            event = event.message(1, finger);
        }
        event = event
            .int(2, number::size(touch.changed).into())
            .int(3, action);
        let report = Out::new()
            .int(1, self.micros(now).cast_signed())
            .message(3, event);
        self.send(INPUT, REQUEST, report.0)
    }

    /// Says goodbye. [`Event::Closed`] follows when the phone answers or after
    /// a second.
    pub fn goodbye(&mut self, now: Instant) -> Result<()> {
        match self.phase {
            Phase::Running => {
                // Reason 1 is the user's choice.
                self.send(0, BYE_REQUEST, Out::new().int(1, 1).0)?;
                self.phase = Phase::Leaving(now);
            }
            Phase::Leaving(_) => {}
            _ => self.close(),
        }
        Ok(())
    }

    /// Keeps the connection alive and enforces time limits. Call about once a
    /// second.
    pub fn tick(&mut self, now: Instant) -> Result<()> {
        match self.phase {
            Phase::Version | Phase::Handshake if now - self.started > HANDSHAKE_TIME => {
                Err(bad("the phone did not finish the handshake"))
            }
            Phase::Running if now - self.heard > SILENCE => Err(bad("the phone went silent")),
            Phase::Running if now - self.pinged >= PING => {
                self.pinged = now;
                let time = self.micros(now).cast_signed();
                self.send(0, PING_REQUEST, Out::new().int(1, time).0)
            }
            Phase::Leaving(since) if now - since > GOODBYE => {
                self.close();
                Ok(())
            }
            _ => Ok(()),
        }
    }

    fn services(&self) -> Vec<u8> {
        let config = &self.config;
        let (width, height) = self.view.visible();
        let service = |id: u8, field, content| Out::new().int(1, id.into()).message(field, content);
        let pcm = |rate, channels| Out::new().int(1, rate).int(2, 16).int(3, channels);
        let sink = |id, kind, rate, channels| {
            let content = Out::new()
                .int(1, 1)
                .int(2, kind)
                .message(3, pcm(rate, channels));
            service(id, 3, content.int(5, 1))
        };
        let sensor = |kind| Out::new().int(1, kind);
        let video = Out::new()
            .int(1, if config.hd { 2 } else { 1 })
            .int(2, if config.fps60 { 1 } else { 2 })
            .int(3, self.view.margin_x.into())
            .int(4, self.view.margin_y.into())
            .int(5, config.dpi.into())
            .int(10, 3);
        let screen = Out::new()
            .int(1, width.into())
            .int(2, height.into())
            .int(3, 1);

        let mut services = vec![
            service(
                SENSORS,
                2,
                Out::new()
                    .message(1, sensor(DRIVING_STATUS))
                    .message(1, sensor(NIGHT_MODE)),
            ),
            // H.264 baseline.
            service(VIDEO, 3, Out::new().int(1, 3).message(4, video).int(5, 1)),
            sink(MEDIA, 3, 48000, 2),
            sink(GUIDANCE, 1, 16000, 1),
            sink(SYSTEM, 2, 16000, 1),
            service(INPUT, 4, Out::new().message(2, screen)),
            service(
                MICROPHONE,
                5,
                Out::new().int(1, 1).message(2, pcm(16000, 1)),
            ),
        ];
        if let Some(bluetooth) = &self.bluetooth {
            // Numeric comparison, as a packed list.
            let content = Out::new().bytes(1, &bluetooth.address).bytes(2, [2]);
            services.push(service(BLUETOOTH, 6, content));
        }

        let info = Out::new()
            .bytes(1, "car.rs")
            .bytes(2, &config.name)
            .bytes(3, "2026")
            .bytes(4, "car-projection")
            .bytes(5, "car.rs")
            .bytes(6, "car-projection")
            .bytes(7, env!("CARGO_PKG_VERSION"))
            .bytes(8, env!("CARGO_PKG_VERSION"));
        let ping = Out::new().int(1, 10_000).int(2, 2000).int(3, 500).int(4, 5);
        let mut answer = Out::new();
        for service in services {
            answer = answer.message(1, service);
        }
        // Fields 2 to 10 repeat `info` for older versions of the app.
        answer
            .bytes(2, "car.rs")
            .bytes(3, &config.name)
            .bytes(4, "2026")
            .bytes(5, "car-projection")
            .int(6, config.right_hand_drive.into())
            .bytes(7, "car.rs")
            .bytes(8, "car-projection")
            .bytes(9, env!("CARGO_PKG_VERSION"))
            .bytes(10, env!("CARGO_PKG_VERSION"))
            .bytes(14, &config.name)
            .message(16, Out::new().message(1, ping))
            .message(17, info)
            .0
    }
}
