# Linux on the T86BA

Linux 6.18.71 with 22 patches in [os/patches](../os/patches). 6.18 is the current long-term kernel. Mainline has no support for this chip, so the clock, pin and codec drivers build on earlier work by Icenowy Zheng and the [y623-mainline](https://github.com/k0tletki/y623-mainline) project. The DSI host, panel, PWM, R_PIO, video engine and board support are ours. The [Wi-Fi and Bluetooth notes](../os/radio/README.md) cover the radio.

## Boot chain

| Step | Where | Notes |
| --- | --- | --- |
| Boot ROM | chip | Falls back to FEL without a valid boot0 |
| boot0 | `0x000000` | Allwinner's DRAM setup, the only vendor code left. Enters FEL on failure, or when RTC register `0x07000108` holds `0x5aa5a55a`. |
| Loader | `0x050000` | [os/loader](../os/loader), wrapped as the Android image boot0 expects. Sets the CPU to 1008 MHz, checks CRCs, picks a slot, arms the watchdog. |
| Slot A | `0x060000` | Header, kernel and device tree, root filesystem at `+0x300000` |
| Slot B | `0x7b0000` | Same layout |
| Settings | `0xf00000` | JFFS2, mounted over `/etc` |

boot0 used to pass through OP-TEE. Its entry in the boot package is renamed, so boot0 skips it and Linux runs in the secure state. `bootlogo` and `misc` are renamed as well, because boot0 would read the settings partition at their old offsets. [bootarea](../os/board/bootarea) makes these changes, three single bytes that need no erase.

The loader counts attempts in RTC register `0x07000114`. `car-rs --healthy` clears the counter and marks the slot as good 30 seconds after boot, see [init](../os/rootfs/init). An unconfirmed slot gets three attempts, a confirmed one ten.

## Prepare once

You need Docker, Rust with the target `armv7-unknown-linux-musleabihf`, Zig 0.14.1 and [xfel](https://github.com/xboot/xfel) at `96788a0` with [this patch](../os/xfel.patch), because the original does not set up the memory of this board. Everything the build fetches is checked against a pinned hash.

```sh
docker build -t car-rs-kernel os    # cross compiler and QEMU
./deploy/ssh/build-server           # SSH server
./os/board/keys                     # the display's SSH key, and yours that may log in
KDIR=x KOUT=x ./os/radio/build user # Wi-Fi programs
docker run --rm -v "$PWD:$PWD" -w "$PWD" --user "$(id -u):$(id -g)" car-rs-kernel os/busybox/build
```

Settings for your machines, such as another SSH key, go into `deploy/local.env`, see [the example](../deploy/local.env.example).

The kernel tree:

```sh
mkdir -p target/ksrc && cd target/ksrc
curl -O https://cdn.kernel.org/pub/linux/kernel/v6.x/linux-6.18.71.tar.xz
echo 'd11c81147c62c5e79497a5b21c53e157cc76ffca768b677f52d8433664896536  linux-6.18.71.tar.xz' | sha256sum -c -
tar -xf linux-6.18.71.tar.xz && cd linux-6.18.71
git init -q && git add -Af . && git commit -qm 'Linux 6.18.71' && git tag base
git am ../../../os/patches/*.patch
```

## Device tree

It comes with [patch 0012](../os/patches/0012-ARM-dts-sunxi-add-V831-SoC-and-T86BA-car-display.patch). With the patches applied, it is in `arch/arm/boot/dts/allwinner`:

| File | Describes |
| --- | --- |
| `sun8i-v831-t86ba.dts` | This display: panel, touch, sound, Wi-Fi, Bluetooth, backlight, flash layout |
| `sun8i-v831.dtsi` | The V831 and V833, for any board |

For another board with this chip, copy the first file and compare it with the device tree of your factory system, which `os/extract.py` writes to `target/board/factory/stock.dts`. The panel has [a driver of its own](../os/patches/0015-drm-panel-add-the-T86BA-1024x600-panel.patch) with its start-up commands.

## Debug mode (FEL)

FEL is the USB recovery mode in the chip's ROM. It works without any system in flash, so it is the way in for the first installation and the way back when nothing starts. There is no serial port. Nothing has to be opened or soldered.

**Make the card, once.** Take [fel-sdboot.sunxi](https://github.com/linux-sunxi/sunxi-tools/blob/master/bin/fel-sdboot.sunxi) from sunxi-tools. It holds a few instructions that jump into FEL. Write it 8 KiB into any microSD card. This makes the data on the card unreadable, and the wrong device name destroys another disk, so check it with `lsblk` first:

```sh
sudo dd if=fel-sdboot.sunxi of=/dev/sdX bs=1024 seek=8 conv=fsync
```

**Enter it:**

1. Unplug the display, insert the card and connect its USB port to your computer.
2. Power the display.
3. `lsusb -d 1f3a:efe8` now lists it, and `xfel version` names the chip.
4. Remove the card. Otherwise every restart ends in FEL again.

Once our system runs, `./os/board/enter-fel` does the same over SSH, without the card. A restart leaves FEL. `./os/board/enter-fel stock` clears a request that is still set.

## Back up the flash first

Enter FEL as above. Then read the flash twice and compare:

```sh
mkdir -p target/board
xfel spinor read 0 0x1000000 target/board/original-nor.bin
xfel spinor read 0 0x1000000 target/board/second.bin
cmp target/board/original-nor.bin target/board/second.bin
docker run --rm -v "$PWD:$PWD" -w "$PWD" --user "$(id -u):$(id -g)" car-rs-kernel python3 os/extract.py
```

Keep a copy somewhere safe. It is the only way back to the factory system, and it holds pairings and keys, so do not share it. The last command takes out the Bluetooth firmware, which the build needs and this repository must not contain. It stops if the panel data differs from this display. This shows the name of the board, which should be `t86ba_pnd_7`:

```sh
docker run --rm -v "$PWD:$PWD" -w "$PWD" car-rs-kernel unsquashfs -cat \
    target/board/factory/extend.squashfs share/minigui/res/data/build_info.lua
```

## Build and install

```sh
./os/board/build      # target/t86ba/system.img
./os/board/test       # boots that image in QEMU and updates it from a test server
./os/board/fel-boot   # starts it from RAM on a display in FEL, the flash stays as it is
./os/board/install    # replaces the factory system, asks for nothing
```

Only run `install` after the display, touch and SSH worked from RAM. A Wi-Fi profile for `wpa_supplicant` in `target/secrets/car-wifi.conf` and a head unit certificate in `target/secrets/car-projection.pem` are copied along if they exist. Both can also be added later.

Commit kernel changes on top of the patches and run `os/board/export-patches`. The kernel configuration is [os/board/kernel.config](../os/board/kernel.config). `os/board/build` also rebuilds the Wi-Fi module when the configuration changes.

`system.img` holds nothing that belongs to one display. The SSH keys, the Wi-Fi password, the certificate and the Bluetooth firmware are in the settings partition, where `install` puts them.

## Releases

```sh
./os/board/release 0.2    # build and test version 0.2 in target/updates
```

Attached to a [GitHub release](https://github.com/daniel100097/t86ba-car.rs/releases) with the tag `v0.2`, the two files reach every display that runs an older version:

| File | Content |
| --- | --- |
| `update.txt` | Board, version and size of the image |
| `system.img` | Kernel, device tree and root filesystem for one slot |

[projection/src/update.rs](../projection/src/update.rs) fetches them over HTTPS and checks GitHub's certificate. It never goes back to an older version. The image has checksums of its own and then takes the same way as `os/board/update`: into the slot that is not running, confirmed after a healthy start, replaced by the previous system otherwise.

Updates are not signed, so a display trusts whoever can publish releases here.

A build between releases, such as `v0.2-3-g1234567`, counts as version 0.2. Without any tag it counts as older than every release.

## Night mode

**Settings → Display** has a brightness for the day and one for the night. With **Switch by itself**, which is on at first, the display changes between them at sunrise and sunset, also during Android Auto. A choice by hand holds until the next change. `/etc/car-brightness` keeps all of this over restarts.

The times are calculated on the display, see [src/sun.rs](../src/sun.rs), and need only the clock and a rough position. [projection/src/place.rs](../projection/src/place.rs) asks [BeaconDB](https://beacondb.net) for it, a free database of Wi-Fi networks, on the first Wi-Fi connection after a start and then once a day. It sends the hardware addresses and signal strengths of the networks nearby, without their names and without those that end in `_nomap`. If BeaconDB knows none of them, it goes by the internet address. BeaconDB says that it [does not record these questions](https://beacondb.net/privacy), only the internet address in a server log for 28 days. Without **Switch by itself**, nothing is sent.

`/etc/car-place` holds the last position, rounded to a tenth of a degree, for the time without internet. Until the first answer, the middle of Germany counts.

## Debug on the display

The emulator cannot test drivers for the real chip. Try kernel changes from RAM first, where they cannot break the installed system:

```sh
./os/board/enter-fel    # restart into FEL over SSH
./os/board/fel-boot     # load the new kernel and root filesystem into RAM and start them
./os/board/fel-boot log # after a crash: the kernel log that survived in RAM
./os/board/enter-fel stock   # restart from flash
```

A RAM boot arms the watchdog and sets the FEL flag, so a kernel that hangs returns to FEL by itself. The early console writes to a RAM page that can be read back over USB.

On a running system, `./deploy/ssh/connect` opens a root shell. What to look at:

| Where | What |
| --- | --- |
| `dmesg` | Kernel, Wi-Fi, start-up and which slot was confirmed |
| `/tmp/car-rs.log` | The interface |
| `/tmp/car-projection.log` | Android Auto: connections, frame rate, errors |
| `/tmp/car-bluetooth.log` | Pairing and the search for the phone |
| `/tmp/car-update.log` | Why an update failed |
| `/tmp/car-place.log` | Why the position is not known |
| `touch /etc/car-trace` | Adds every protocol message to the Android Auto log, until you remove the file |
| `car-rs --check` | Sound levels and Wi-Fi address |

## Recovery

A system that does not start three times is replaced by the previous one. If neither starts, the display enters FEL by itself. If that fails too, use the [card](#debug-mode-fel). Then run `os/board/fel-boot` and `os/board/install`, which rewrites the loader, slot A and the settings. `xfel spinor write 0 target/board/original-nor.bin` brings the factory system back.

## Status

| Part | State |
| --- | --- |
| Display, touch, backlight | Works, confirmed on the display. 50 Hz as on the stock system. |
| Wi-Fi | Client tested with WPA2 on 5 GHz. The access point for phones runs on 5 GHz channel 36, or on the channel of the connected network. A Pixel 8 uses it for Android Auto. The country in `/etc/car-country` is needed for 5 GHz. |
| Bluetooth | The adapter and the pairing service start. Paired with a Pixel 8. |
| Audio | The speaker and the AUX socket play, confirmed by ear. The FM transmitter gets the sound and reports that it transmits. |
| Video decoder | Decodes H.264 in hardware. Frames of an 800 × 480 test stream at 30 fps matched a software decoder byte for byte, shown through an NV12 plane. |
| Updates | From GitHub: tested in the emulator from the tap to the restart. Over SSH: update over Wi-Fi, automatic restart and fallback from a crashing and from an unhealthy system were tested on the display. |
| USB | Device mode only. Host mode for wired phones is not set up. |
| Infrared, SD card | Detected or wired in the device tree, untested |
