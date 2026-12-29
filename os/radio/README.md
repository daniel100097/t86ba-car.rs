# Radio

Wi-Fi driver, Bluetooth support and Wi-Fi userspace for the RTL8733BS (SDIO `024c:b733`) on Linux 6.18.71.

```sh
KDIR=<kernel source> KOUT=<its O= directory, kernel built> os/radio/build        # all
KDIR=... KOUT=... os/radio/build wifi                                            # module only
KDIR=x KOUT=x os/radio/build user                                                # userspace only
```

The script fetches pinned sources, checks sha256, patches and builds in the `car-rs-kernel` image. Output goes to `target/radio/out`. Rebuild the module after every kernel configuration change and after changing `patches/wifi`. Any compiler warning in the driver fails the build.

| Output | squashfs xz, 128 KiB | Notes |
| --- | --- | --- |
| `8733bs.ko` | 434 kB | Logs the banner, warnings and errors. About 1.1 MB RAM. |
| `8733bs-debug.ko` | | Full vendor log, `rtw_drv_log_level=0..5` |
| `wpa_supplicant` | 356 kB | Client and access point, WPA2 and WPA3-SAE. No log output. |
| `wpa_supplicant-debug` | 446 kB | Same with logs |
| `wpa_cli` | 41 kB | |
| `bt-test` | 16 kB | Bluetooth bring-up test, not needed in the image |

## Sources

| Part | Version | Licence |
| --- | --- | --- |
| Driver | Realtek v5.15.17-113-g1924716b3.20250521, github.com/libc0607/rtl8733bs-20250521 at `57247f5` | GPL-2.0, embedded firmware is Realtek's |
| wpa_supplicant | 2.12, w1.fi | BSD |
| wolfSSL | 5.9.6, wolfCrypt only | GPL-3.0, so the linked binary is GPL-3.0 |
| libnl | 3.11.0 | LGPL-2.1 |
| musl | 1.2.5 | MIT |

`57247f5` is the unmodified vendor release. It matches the first commit of briansune/rtl8733BS_WiFi_linux except for line endings. Later commits there add drone video features. The stock module is v5.14.1-46 (20220113). The same version is public at onekvm/rtl8733bs if this one ever needs a fallback.

`patches/wifi/01` is the port, partly after the compatibility commits by libc0607 and CoreELEC. Its header lists locking and WPA3 fixes the compiler does not ask for. `02` is the configuration, `03` makes disabled parts go away, `04` silences empty macros.

## Wi-Fi

- `wlan0` and `wlan1` exist after loading. One radio serves both, so an access point must use the channel of a connected client.
- One process can run both: `wpa_supplicant -B -iwlan0 -csta.conf -N -iwlan1 -cap.conf`. The access point network needs `mode=2` and `frequency=`.
- A 5 GHz access point needs a country: `insmod 8733bs.ko rtw_country_code=XX` with the real code. DFS channels are not available for the access point.
- Power saving is compiled out. The stock module also had it off.
- The driver has its own regulatory table. `regulatory.db` is not used.
- The display's chip is cut D (`CHIP_8733B_U4`). Firmware for cut C is left out. Such a chip logs `needs a build with CONFIG_CCV_FW`.
- `cfg80211_ch_switch_notify()` runs without the wiphy mutex, as in the vendor code. A kernel with `PROVE_LOCKING` will report it. Taking the mutex there can deadlock.

## Bluetooth

The Bluetooth core is the RTL8723FS: H5 (three-wire) on UART2, 1.5 Mbaud, RTS/CTS.

1. Apply `patches/linux/btrtl-rtl8723fs.patch` and add `kernel.config`.
2. Replace `bt-en-hog` with the node below. The driver resets the chip through this line.
3. Copy `lib/firmware/bt/rtl8723fs_fw` and `rtl8723fs_config` from the stock image to `/etc/car-firmware/` on the display and add `.bin` to both names. `/lib/firmware/rtl_bt` leads there. They are Realtek's files. Do not commit or publish them. `os/board/install` does this.
4. The kernel asks for the firmware at boot. If the root file system is not mounted yet, bind the driver again:

```sh
cd /sys/bus/serial/drivers/hci_uart_h5
echo serial0-0 > unbind; echo serial0-0 > bind
```

```dts
&uart2 {
	uart-has-rtscts;
	bluetooth {
		compatible = "realtek,rtl8723fs-bt";
		enable-gpios = <&pio 7 0 GPIO_ACTIVE_HIGH>; /* PH0 */
	};
};
```

`/dev/ttyS2` disappears, the kernel owns the port. Do not use btattach.

`bt-test info`, `bt-test scan` and `bt-test pair` check the adapter, find devices and accept a pairing.

Known from the stock files: the firmware is project 19 for ROM 0 and 2, the config selects 1.5 Mbaud and flow control, and the table in `bts_daemon` lists `lmp_subver` 0x8723 with `hci_rev` 0xf. Inferred: H5, because that table is the one without `H4` parts, and because the chip type 0x76 is Realtek's number for the RTL8733BS.

Stock used `bts_daemon`, a closed BTstack program that drove the UART itself. BTstack's licence forbids commercial use.
