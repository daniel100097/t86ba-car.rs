![car.rs](docs/banner.svg)

An open system for the **T86BA car display**, a 7 inch touchscreen with an Allwinner V831/V833. It replaces the complete factory software: Linux 6.18 LTS, a small root filesystem, an interface in Rust and a receiver for wireless Android Auto.

| Start page | Settings |
| --- | --- |
| ![Start page with clock and landscape](docs/launcher.png) | ![Settings of the FM transmitter](docs/settings.png) |

> [!WARNING]
> This is for people who like to take things apart. It erases the factory system, was only ever tested on **one display**, and may leave yours without a working system. Make a flash backup first. It has no reversing camera or parking aid. Use it while parked.

## Which display

This was made on a **Hikity 7 inch portable CarPlay and Android Auto display**, bought as [B0CC9JVX47 on Amazon.de](https://www.amazon.de/dp/B0CC9JVX47) (no affiliate link). T86BA is the name of its board in the factory software. Such displays are sold under many names, and sellers may change the hardware behind a listing, so check yours:

- With the factory system, its Bluetooth name starts with `T86B-`.
- A [flash backup](docs/linux.md#back-up-the-flash-first) names the board `t86ba_pnd_7`.

If yours is a different one with the same chip, the [device tree](docs/linux.md#device-tree) is the place to start.

## What works

| Part | State |
| --- | --- |
| Display, touch, brightness | Works. In English and German. Night mode comes and goes with [the sun](docs/linux.md#night-mode). |
| Android Auto, wireless | Works with a Pixel 8: 1280 × 720 at about 50 fps, scrolling and zooming. It starts by itself when the phone is nearby. You need your own [head unit certificate](projection/README.md#what-is-authenticated), none is included. |
| Wi-Fi, Bluetooth | Work: WPA2 client, access point for the phone, pairing. |
| Sound | The built-in speaker and the AUX socket work. |
| FM transmitter | Sends the sound to the car radio. The signal was measured at the chip, not yet heard on a radio. |
| Updates | The display finds [new releases](https://github.com/daniel100097/t86ba-car.rs/releases) by itself and installs them on a tap. There are two systems in flash. One that does not start is replaced by the previous one. |
| Infrared, wired phones | Not supported. |

The flash still holds a small first stage by Allwinner, which sets up the memory. The Wi-Fi and Bluetooth chips run firmware by Realtek.

## Try the interface on a computer

Needs Rust and, on Linux, X11.

```sh
cargo run --release -- --demo
```

## Install it on a display

[Linux on the T86BA](docs/linux.md) explains every step: the tools, the [debug mode](docs/linux.md#debug-mode-fel) that also rescues a display that no longer starts, the flash backup, the build, a trial run from RAM that leaves the flash alone, and the installation. [Board notes](docs/board.md) list the hardware.

Later, the display looks for a new release here once a day while it has Wi-Fi. A dot on **Settings** shows one, and **Settings → System → Update** installs it. Nothing happens without that tap. [How it works](docs/linux.md#releases).

Your own builds go straight to the display, in half a minute:

```sh
./os/board/build     # kernel, root filesystem and target/t86ba/system.img
./os/board/test      # boots that exact image in QEMU, run this before every update
./os/board/update    # writes the unused slot, then restarts into it
```

## Connect

**USB:** plug the display into a computer. It appears as a network adapter. Give that adapter the address 10.77.0.1/30, on Debian with [these](deploy/ssh/car-rs-usb) [files](deploy/ssh/10-car-rs.link), then `./deploy/ssh/connect` opens a root shell.

**Wi-Fi:** switch on **Settings → System → SSH over Wi-Fi**, then set `CAR_RS_IP` to the address on the Wi-Fi page. Every script honours it. It closes on the next start.

Only your SSH key can log in, there is no password. The Wi-Fi password is stored unencrypted on the display, readable by root only.

## Change the interface

Start in [src/ui.rs](src/ui.rs). Every page is described once, and [src/view.rs](src/view.rs) uses that description both to paint and to find the control under a finger. [src/landscape.rs](src/landscape.rs) computes the landscape at build time, [src/draw.rs](src/draw.rs) has the drawing primitives.

```sh
./check                          # format, lints and tests of both programs
./deploy/ssh/update-ui           # build, send to the display, switch to it
./deploy/ssh/update-ui --remove  # back to the interface of the installed system
```

If an interface sent by `update-ui` crashes within ten seconds, the built-in one takes over. A build named `car-rs` on a FAT32 card also runs through **Settings → System → SD card**, with all rights.

The lints in [Cargo.toml](Cargo.toml) are strict on purpose: no panics, no unchecked indexing or number conversions, a reason for every exception and for every line of `unsafe`. The time follows Central European Time, see [src/clock.rs](src/clock.rs).

| Directory | Contents |
| --- | --- |
| [src](src) | The interface. No standard library on the display, about 2 MB with all pictures. |
| [projection](projection) | The Android Auto receiver, without BlueZ, libusb or a graphics toolkit. Also fetches updates and the position for night mode. |
| [os/patches](os/patches) | Linux patches: [device tree](docs/linux.md#device-tree), clocks, pins, display, sound, video decoder, Bluetooth |
| [os/loader](os/loader) | Boot loader with two system slots |
| [os/radio](os/radio) | Wi-Fi driver and programs |
| [os/board](os/board), [deploy](deploy) | Build, tests, installation, SSH |

## Credits

The clock, pin and sound drivers build on work by [Icenowy Zheng](https://github.com/Icenowy) and [y623-mainline](https://github.com/k0tletki/y623-mainline). The Android Auto protocol was learned from aasdk, the `android-auto` crate, AARE and WirelessAndroidAutoDongle, see [projection](projection/README.md#licence). The font is [Outfit](assets/OFL.txt).

## Licence

GPL-3.0-or-later, see [LICENSE](LICENSE). The kernel patches and the loader are GPL-2.0, as their files say. The font is under the SIL Open Font License.

This is a private project. It has no connection to Google, Allwinner, Realtek or the maker of the display. Android Auto is a trademark of Google LLC.
