use car_projection::{
    Result, audio, bluetooth,
    config::{self, Config},
    place, receiver, tls, update,
};
use std::{path::PathBuf, process::ExitCode};

const USAGE: &str = "\
usage: car-projection            show Android Auto until it ends
       car-projection bluetooth  serve Bluetooth in the background
       car-projection phones     print the phone that is ready, if any
       car-projection chime CARD play three notes on a sound card
       car-projection update     print the version of a newer system, if any
       car-projection update install
       car-projection place      print where the display is, in tenths of a degree

The configuration is /etc/car-projection.conf.";

fn config() -> Result<Config> {
    #[cfg(feature = "mock")]
    if let Some(path) = std::env::var_os("CAR_PROJECTION_CONF") {
        return Config::load(&PathBuf::from(path));
    }
    Config::load(&PathBuf::from(config::PATH))
}

fn receive() -> Result<()> {
    let config = config()?;
    #[cfg(feature = "mock")]
    if let Some(path) = &config.test_root {
        eprintln!("TEST BUILD: phones are checked against {path}");
        let root = std::fs::read(path)?;
        return receiver::run(config, &root);
    }
    receiver::run(config, tls::ROOT.as_bytes())
}

fn main() -> ExitCode {
    let arguments: Vec<_> = std::env::args().skip(1).collect();
    let arguments: Vec<_> = arguments.iter().map(String::as_str).collect();
    let result = match arguments[..] {
        [] => receive(),
        ["bluetooth"] => config().and_then(bluetooth::daemon::run),
        ["phones"] => bluetooth::daemon::print_phones(),
        ["chime", card] => audio::chime(card),
        ["update"] => update::check(),
        ["update", "install"] => update::install(),
        ["place"] => place::print(),
        _ => {
            eprintln!("{USAGE}");
            return ExitCode::from(2);
        }
    };
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("car-projection: {e}");
            ExitCode::FAILURE
        }
    }
}
