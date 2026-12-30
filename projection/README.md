# car-projection

An Android Auto head unit for the T86BA display on Linux 6.18: one static ARM program without a graphics toolkit, BlueZ, libusb or libasound. The picture goes from the video decoder to the panel without a copy. A mock phone has run complete sessions on the display, with hardware decoding at 30 fps. A Pixel 8 works: pairing, Wi-Fi, video at about 50 fps, touch with several fingers.

## Commands

| Command | Purpose |
| --- | --- |
| `car-projection` | Owns the display and touch panel until projection ends. The launcher runs this. |
| `car-projection bluetooth` | Runs from boot. Pairs phones, advertises Android Auto, looks for known phones and sends them to the Wi-Fi network. |
| `car-projection phones` | Prints the address of the phone that is ready to project, one per line. For starting automatically. |
| `car-projection chime CARD` | Plays three notes on one sound card. The launcher's Sound page uses it. |
| `car-projection update` | Prints the version of the latest [release](../docs/linux.md#releases) if it is newer than this system. |
| `car-projection update install` | Installs it and prints the progress in percent. |
| `car-projection place` | Prints roughly [where the display is](../docs/linux.md#night-mode), in tenths of a degree north and east. |

Three fingers held for 0.7 seconds return to the launcher. So does "exit" on the phone's screen, and two minutes without a phone.

## How a phone connects

1. The user taps PAIR A PHONE, picks the display in the phone's Bluetooth settings and compares a number on both screens. Without this mode nobody can pair.
2. The daemon stores the key in `/etc/car-bluetooth`. From then on it searches for the phone every 25 seconds, or every 5 while the receiver waits, by connecting to its headset service.
3. The phone answers by opening the Android Auto channel. `car-projection phones` now prints it.
4. Once the receiver listens, the daemon sends the phone its address, the network name and the key.
5. The phone joins the access point and connects to TCP port 5288.

## Installation

The system needs:

- **Configuration:** [car-projection.conf.example](car-projection.conf.example) as `/etc/car-projection.conf`, mode 600.
- **Certificate:** `/etc/car-projection.pem`, mode 600. See below.
- **Daemon:** `while :; do car-projection bluetooth; sleep 5; done &` in init, once `hci0` exists. It ends when the controller disappears. bluetoothd must not run.
- **Access point:** `wpa_supplicant` with `mode=2`, `proto=RSN`, `key_mgmt=WPA-PSK` and the same name and key on `wlan1`, plus an address: `ifconfig wlan1 10.42.0.1`. Name, key, address and BSSID of the interface are what the phone is told.
- **DHCP:** BusyBox `udhcpd`. Leave out the router and DNS options, so that the phone keeps using mobile data for the internet:

  ```
  interface wlan1
  start 10.42.0.10
  end 10.42.0.20
  option subnet 255.255.255.0
  ```

- **Launcher:** sample `car-projection phones` instead of `os/phones`, which needs BlueZ. The format is the same.
- **Kernel:** `BT`, `BT_BREDR`, `BT_RFCOMM`, `VIDEO_SUNXI_CEDRUS` with the media controller, `DRM_SUN4I` with an NV12 overlay plane, `SND` with the PCM interface, `INPUT_EVDEV`, `UNIX`, `INET`. Nodes: `/dev/dri/card*`, `/dev/video*`, `/dev/media*`, `/dev/snd/*`, `/dev/input/event*`. For wired phones a USB host controller and `/dev/bus/usb`.
- **CMA:** 16 MiB suffice for 800x480. Use 24 MiB for 1280x720, because a phone may ask for several reference pictures.

## What is authenticated

Android Auto uses TLS 1.2 with certificates on both sides. The Google Automotive Link root signs both. Its public certificate is in [certs](certs/google-automotive-link.pem).

- **Checked:** the phone's certificate must be signed directly by that root (RSA with SHA-256 or better), and the phone must prove in the handshake that it has the key. Anything else ends the connection with an authentication failure.
- **Not proven:** which phone it is. According to [public research](https://github.com/prototux/AARE/blob/main/docs/certificates.md), all installations of the app share one certificate and key, so whoever extracts them can pose as a phone. The same root also signs head units, and version 1 certificates cannot say what they are for.
- **Only a warning:** the validity period. The same source gives 2026-12-31 as the end of the current phone certificate. Google can replace it, but refusing it would stop projection for a date that adds no security.
- **What protects the car instead:** Bluetooth pairing with a compared number, which the link to the Android Auto channel requires, and the Wi-Fi key, which only paired phones receive. The receiver listens on the access point's interface only.

**The head unit's own certificate is not included.** Phones only accept one that Google's root signed, and Google issues those to makers of head units. This program reads whatever `identity` names. Which certificate you may use is for you to find out.

## Limits

- Phone calls stay on the phone. The daemon only knocks at the headset service and never carries call audio.
- Video is H.264 with I and P slices, which is what the protocol prescribes. Interlacing, B slices, weighted prediction and scaling lists produce an error in the log.
- Without `microphone` the assistant hears silence.
- Wired phones need a USB host port, which the display uses for SSH.
- There is no location, so navigation uses the phone's GPS.

## Tests

```sh
cargo test                                                   # complete sessions with a mock phone
../check                                                     # lints and tests of both programs
cargo build --release --target armv7-unknown-linux-musleabihf
```

The mock phone uses its own framing code and another TLS library than the receiver. Its certificates in `tests/data` are made for tests. The released program refuses them. A build with `--features mock` accepts a `test_root` in the configuration.

[tests/vm/run](tests/vm/run) boots the ARM program in QEMU and explains its arguments. `session` covers decoding with the virtual `visl` driver, the overlay plane, sound through a loopback card and touch. `bluetooth` covers pairing, the stored key, the search for the phone and the Wi-Fi handshake with two virtual controllers.

To try the real decoder, display and sound without a phone, install a mock build, then run `cargo run --example mock-phone -- ADDRESS:5288 30 VIDEO.h264` on a computer in the same network.

| Part | Tested with | Not tested |
| --- | --- | --- |
| Protocol, TLS, flow control | Mock phone, also as ARM code, and a Pixel 8 | Other phones |
| H.264 headers and references | ffmpeg's trace of 280 slices, unit tests | |
| Decoder and display | visl and vkms, cedrus on the display: bit-exact frames at 800x480 | Scaling and colours by eye, 1280x720 |
| Sound, microphone | Loopback card, ES8388 heard on the speaker and the AUX socket | Sound quality, latency |
| Touch, exit gesture | virtio multitouch | GT911 |
| Bluetooth | btvirt from BlueZ 5.82 | RTL8733BS, Android's reaction to the search |
| Wired phones ([usb.rs](src/usb.rs)) | Descriptor parser only | **Everything else** |

## Licence

GPL-3.0-or-later, see [LICENSE](LICENSE). The code is new, but message and field numbers were taken from aasdk (GPL-3.0-or-later), the `android-auto` crate (LGPL-3.0-or-later), [AARE](https://github.com/prototux/AARE) (GPL-3.0) and [WirelessAndroidAutoDongle](https://github.com/nisargjhaveri/WirelessAndroidAutoDongle) (MIT). The libraries are under MIT, Apache-2.0, BSD-3-Clause or ISC terms: rustls, the RustCrypto crates, curve25519-dalek and libc. `webpki-roots` is Mozilla's list of root certificates (CDLA-Permissive-2.0).
