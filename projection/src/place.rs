//! Roughly where the display is, for the times of sunrise and sunset.
//!
//! `BeaconDB` knows where many Wi-Fi networks are. It gets the hardware
//! addresses of those nearby, but no names. Without a match it goes by the
//! internet address. See <https://beacondb.net/privacy>.
use crate::{Result, bad, https::Client};
use std::{io::Read, process::Command};

const SERVICE: &str = "https://api.beacondb.net/v1/geolocate";

/// One line of `wpa_cli scan_results`: address, frequency, signal, flags, name.
fn network(line: &str) -> Option<String> {
    let parts: Vec<_> = line.split('\t').collect();
    let [address, _, signal, _, name] = parts[..] else {
        return None;
    };
    let signal: i32 = signal.parse().ok()?;
    let valid = address.len() == 17 && address.bytes().all(|b| b.is_ascii_hexdigit() || b == b':');
    // This ending is how owners keep a network off such maps.
    (valid && !name.ends_with("_nomap"))
        .then(|| format!(r#"{{"macAddress":"{address}","signalStrength":{signal}}}"#))
}

/// A number of the answer.
fn number(answer: &str, name: &str, limit: f64) -> Option<f64> {
    let (_, rest) = answer.split_once(&format!(r#""{name}":"#))?;
    let number = rest.split([',', '}']).next()?.trim().parse().ok()?;
    (-limit..=limit).contains(&number).then_some(number)
}

/// Degrees north and east, from the networks that `wpa_cli scan_results` shows.
pub fn locate(client: &Client, service: &str, networks: &str) -> Result<(f64, f64)> {
    let networks: Vec<_> = networks.lines().filter_map(network).collect();
    let question = format!(r#"{{"wifiAccessPoints":[{}]}}"#, networks.join(","));
    let mut answer = String::new();
    let content = client.post(service, &question)?;
    content.take(4096).read_to_string(&mut answer)?;
    let place = number(&answer, "lat", 90.0).zip(number(&answer, "lng", 180.0));
    place.ok_or_else(|| bad("the answer holds no position"))
}

/// Prints the position in tenths of a degree, which is all the sun needs.
pub fn print() -> Result<()> {
    // Joining a network looked for all of them.
    let scan = Command::new("wpa_cli")
        .args(["-p", "/tmp/car-net/ctrl", "-i", "wlan0", "scan_results"])
        .output();
    let networks = scan.map_or_else(|_| Vec::new(), |scan| scan.stdout);
    let networks = String::from_utf8_lossy(&networks);
    let (north, east) = locate(&Client::internet()?, SERVICE, &networks)?;
    println!("{:.0} {:.0}", north * 10.0, east * 10.0);
    Ok(())
}
