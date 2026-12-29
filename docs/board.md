# Hardware notes

What we learned about the board, mostly from the factory system. The display now runs [our own Linux](linux.md), so the software and flash layout below describe the original state.

Found since, on Linux 6.18:

- The SoC reports the V831 id but has the V833's extra pins (PC6 to PC11, PD22, PE20, PE21, PH15) and 128 MiB of external DDR3.
- No power management chip answers on I²C. The rails are fixed, and the CPU runs at 1008 MHz as before. PE21, "power hold" in the factory tree, is driven low.
- I²C0 has the ES8388 at 0x10. I²C3 has the touch controller at 0x5d and a QN8027 FM transmitter at 0x2c. The accelerometer listed in the factory tree does not answer. There is no camera.
- The ES8388 is on I2S1 (PD10 to PD13, PD17) with the clocks from the SoC. Its output 2 goes to the AUX socket and to the amplifier of the built-in speaker, which PL3 switches on. Its output 1 is the input of the FM transmitter. The chip starts muted, `PCM Volume` has to go up first. Nothing audible is connected to the codec in the SoC.
- The QN8027 FM transmitter runs from a 24 MHz crystal. [src/fm.rs](../src/fm.rs) starts it the way the factory's driver does. Register 7 shows the peak level at its input, which is how the wiring was found.
- Wi-Fi: SDIO on PG0 to PG5, enable PC9. Bluetooth: UART2 on PH5 to PH8, three-wire H5, enable PH0.
- Panel reset is PH15, active low. The panel answers DCS reads. The DSI block is Allwinner's 28 nm generation with its own D-PHY, which mainline did not support.
- USB interrupts are SPI 64 (OTG), 65 (EHCI) and 66 (OHCI).

| Component | Evidence from this board |
| --- | --- |
| Target | `t86ba_pnd_7`, sold by Hikity, part number Hikity-A3430G64QB-3UK in the shop. Application build 20231101, patch M45_CPAPAAMC. Bluetooth name starting with `T86B-`. |
| SoC | Allwinner V831, FEL ID 0x1817, compatible allwinner,sun8iw19p1 |
| CPU | ARM Cortex-A7, little-endian ARMv7 EABI hard float |
| OS | Tina Linux (Neptune 399), kernel 4.9.118, musl ARM hard float |
| Display | 1024 × 600 MIPI panel, default_mipi, fb0, PWM channel 9, 32 bpp with a 4096-byte stride |
| Touch | Goodix gt9xxnew_ts on TWI 3, 1024 × 600, evdev event4 on the verified boot |
| Wireless | Stock extrootfs includes rtl8733bs.ko, station and AP scripts |
| Recovery | USB FEL 1f3a:efe8, 16 MiB Eon SPI NOR |

## Flash layout

The factory GPT uses sector offsets relative to the 0x4c000 MBR offset. The table below uses **absolute bytes** in the raw NOR backup. End addresses are exclusive.

| Start | End | Contents |
| --- | --- | --- |
| 0x000000 | 0x050000 | Boot firmware and partition metadata |
| 0x050000 | 0x2e0000 | Android-format Linux boot image |
| 0x2e0000 | 0x570000 | rootfs |
| 0x570000 | 0x670000 | extrootfs |
| 0x670000 | 0xf40000 | extend, mounted at /usr |
| 0xf40000 | 0xfc0000 | JFFS2, eight 64 KiB erase blocks |
| 0xfc0000 | 0xfe0000 | Boot logo |
| 0xfe0000 | 0xff0000 | misc |
| 0xff0000 | 0x1000000 | Tail of the NOR image |

The live system reported 122012 KiB of memory with a 16384 KiB CMA pool. The OTG driver enables host mode about 4.7 seconds into boot. Delaying peripheral mode selection until after this step resolved a USB disconnect observed on the first attempt.

The boot command line names `/pseudo_init`, console `ttyS0,115200` and 16 MiB of CMA. `/etc/preinit` assembles OverlayFS from the read-only trees and the writable JFFS2 upper directory. The kernel manages the overlay after boot, so file positions in a saved image go stale.

## Recovered hardware information

[The extractor](../os/extract.py) takes a [flash backup](linux.md#back-up-the-flash-first) apart into `target/board/factory`. The boot package starts at 0x10000. It contains OP-TEE, the board's device tree at 0x19c00 and partition information. No separate U-Boot stage was confirmed. The Android header uses 2048-byte pages, kernel address 0x40008000 and a 12-byte placeholder ramdisk. The backup holds neither kernel source nor its configuration.

| Device | Observations |
| --- | --- |
| Display | Four DSI lanes, 43 MHz, 1344 × 635 total, 1024 × 600 active. PWM9 at 24 kHz. Reset delay 100 ms. `panel.json` holds 70 DCS writes decoded from 399 bytes of delay, length and payload records. The sequence ends with 0x11 and 120 ms, then 0x29 and 20 ms. |
| Touch | Goodix GT911 at 0x5d on TWI3. Avoid reading the vendor touchscreen configuration proc file. An earlier diagnostic stalled the USB link. |
| Radio | SDIO ID 024c:b733 on mmc1. The stock RTL8733BS module exposes wlan0 and wlan1. WPA2 scanning, joining, DHCP, reconnect and Wi-Fi SSH verified on wlan0. Firmware includes RTL8723FS Bluetooth files. The vendor Bluetooth client references ttyS2. |
| Audio | Card 0 sun8iw19codec, card 1 digital audio, card 2 ES8388, card 3 loopback. Live mixer reads confirmed LINEOUT volume (0–31) and two ES8388 playback volumes (0–33). Connector routing and audible output need a bench test. |
| Video | Vendor nodes include cedar_dev, g2d, disp and video1. Camera modules include TP9950 and GC2093. Module presence alone does not establish a working camera. |
