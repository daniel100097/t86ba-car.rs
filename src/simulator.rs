//! Shows the interface in a window, or writes one page as a picture.
//!
//! `--demo` pretends that everything is connected, `--page=NAME` starts there,
//! `--german` changes the language
//! and `--ppm` writes the picture to standard output.
use crate::clock::Clock;
use crate::draw::{H, W};
use crate::input::{ABS, ABS_X, ABS_Y, BTN_TOUCH, Event, KEY, SYN, Touch};
use crate::language::{Both, Language};
use crate::light::Light;
use crate::phone::Receiver;
use crate::release::Release;
use crate::text::Name;
use crate::ui::{Action, Page, Ui};
use minifb::{Key, MouseButton, MouseMode, Window, WindowOptions};
use std::{
    error::Error,
    io::{BufWriter, Write, stdout},
    time::SystemTime,
};

type Result<T> = std::result::Result<T, Box<dyn Error>>;

fn demo(ui: &mut Ui) {
    (ui.found.mixer, ui.found.transmitter) = (true, true);
    ui.sound.transmit = true;
    ui.light = Some(Light::default());
    ui.version = Name::new(b"demo");
    ui.phone.receiver = Receiver::Ready;
    ui.phone.snapshot(b"00:11:22:33:44:55");
    ui.phone.selected = ui.phone.connected;
    ui.wifi
        .results(b"Studio\nGuest network\nRoad trip\nCafe\nHarbour\n");
    ui.wifi.ip = Name::new(b"192.0.2.72");
    ui.wifi.saved = Name::new(b"Studio");
}

fn open(ui: &mut Ui, page: &str) -> Result<()> {
    ui.page = match page {
        "home" => Page::Home,
        "phone" => Page::Phone,
        "wifi" => Page::Wifi,
        "sound" => Page::Sound,
        "radio" => Page::Radio,
        "display" => Page::Display,
        "system" => Page::System,
        "update" => {
            ui.release = Release::found(b"0.2");
            Page::Update
        }
        "installing" => {
            ui.release = Release::progress(b"43");
            Page::Update
        }
        "searching" => {
            ui.release = Release::Searching;
            Page::Update
        }
        "touch" => Page::Touch,
        "card" => Page::Card,
        "restart" => Page::Restart,
        "keyboard" => {
            ui.wifi.edit = Name::new(b"Studio");
            b"secret12".iter().for_each(|&k| ui.wifi.password.push(k));
            Page::Wifi
        }
        _ => return Err("unknown page".into()),
    };
    Ok(())
}

fn clock() -> Option<Clock> {
    let now = SystemTime::now().duration_since(SystemTime::UNIX_EPOCH);
    Clock::new(u32::try_from(now.ok()?.as_secs()).ok()?)
}

/// Stands in for the device.
fn act(ui: &mut Ui, action: Action) {
    match action {
        Action::Sound | Action::Light | Action::Language => {}
        Action::TogglePhone => {
            let next = ui.phone.connected.xor(ui.phone.selected);
            ui.phone.selected = next;
        }
        Action::Wifi(_) => {
            ui.wifi.cancel();
            ui.wifi.status = Both(
                "Wi-Fi only works on the display",
                "WLAN gibt es nur auf dem Display",
            );
        }
        Action::Search => ui.release = Release::Latest,
        Action::Install => ui.release = Release::Failed,
        action => println!("The display would now do: {action:?}"),
    }
}

pub fn run() -> Result<()> {
    let mut ui = Ui::default();
    ui.phone.receiver = Receiver::NeedsCertificate;
    let mut picture = false;
    for argument in std::env::args().skip(1) {
        match (argument.as_str(), argument.strip_prefix("--page=")) {
            ("--demo", _) => demo(&mut ui),
            ("--ppm", _) => picture = true,
            ("--german", _) => ui.language = Language::new(b"de", b""),
            (_, Some(page)) => open(&mut ui, page)?,
            _ => return Err(format!("unknown option {argument}").into()),
        }
    }
    let mut frame = vec![0; W * H];
    if picture {
        // Always the same time, to compare pictures.
        ui.clock = Clock::new(1_798_490_460);
        ui.follow();
        ui.paint(&mut frame);
        let mut out = BufWriter::new(stdout().lock());
        write!(out, "P6\n{W} {H}\n255\n")?;
        for pixel in frame {
            let [_, rgb @ ..] = pixel.to_be_bytes();
            out.write_all(&rgb)?;
        }
        return Ok(());
    }

    let mut window = Window::new("car.rs", W, H, WindowOptions::default())?;
    window.set_target_fps(30);
    let mut touch = Touch::default();
    let mut dirty = true;
    while window.is_open() && !window.is_key_down(Key::Escape) {
        let now = clock();
        dirty |= ui.clock != now;
        ui.clock = now;
        dirty |= ui.follow();
        if let Some((x, y)) = window.get_mouse_pos(MouseMode::Discard) {
            #[expect(
                clippy::as_conversions,
                clippy::cast_possible_truncation,
                reason = "a position within the window in whole pixels"
            )]
            let (x, y) = (x as i32, y as i32);
            touch.feed(ABS, ABS_X, x);
            touch.feed(ABS, ABS_Y, y);
        }
        let down = window.get_mouse_down(MouseButton::Left);
        touch.feed(KEY, BTN_TOUCH, down.into());
        let action = match touch.feed(SYN, 0, 0) {
            None => None,
            Some(event) => {
                dirty = true;
                match event {
                    Event::Drag(from, to) => {
                        ui.point = Some(to);
                        ui.drag(from, to)
                    }
                    Event::Tap(x, y) => ui.tap(x, y),
                }
            }
        };
        if let Some(action) = action {
            act(&mut ui, action);
        }
        if ui.phone.launch(false) {
            println!("The display would now open Android Auto");
        }
        if std::mem::take(&mut dirty) {
            ui.paint(&mut frame);
            window.update_with_buffer(&frame, W, H)?;
        } else {
            window.update();
        }
    }
    Ok(())
}
