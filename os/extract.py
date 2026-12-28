#!/usr/bin/env python3
"""Take what the build needs out of a flash backup of the factory system.

    os/extract.py [target/board/original-nor.bin]

The offsets belong to the T86BA with factory build 20231101. All outputs go to
target/board/factory. They are the property of their makers, so keep them private.
"""
import json
import os
from pathlib import Path
import struct
import subprocess
import sys

ROOT = Path(__file__).resolve().parents[1]
LCD = "/soc@03000000/lcd0@01c0c000"


def panel_records(blob):
    records = []
    pos = 0
    while pos < len(blob):
        if pos + 2 > len(blob):
            raise ValueError("truncated panel record")
        delay, length = blob[pos:pos + 2]
        pos += 2
        if not length or pos + length > len(blob):
            raise ValueError("invalid DCS length")
        records.append(dict(delay_after_ms=delay, dcs=blob[pos:pos + length].hex()))
        pos += length
    return records


def extract(path, out):
    image = path.read_bytes()
    if len(image) != 0x1000000 or image[4:12] != b"eGON.BT0":
        raise ValueError("expected all 16 MiB of the flash")
    out.mkdir(mode=0o700, parents=True, exist_ok=True)
    package = 0x10000
    count, = struct.unpack_from("<I", image, package + 32)
    for i in range(count):
        entry = package + 64 + i * 0x170
        name = image[entry:entry + 64].split(b"\0")[0].decode()
        offset, size = struct.unpack_from("<II", image, entry + 64)
        start = package + offset
        (out / ("stock.dtb" if name == "dtb" else name + ".bin")).write_bytes(
            image[start:start + size])
    tree = out / "stock.dtb"
    subprocess.run(["dtc", "-q", "-q", "-I", "dtb", "-O", "dts",
                    "-o", out / "stock.dts", tree], check=True)

    def lcd(prop, fmt="u"):
        return subprocess.check_output(["fdtget", "-t", fmt, tree, LCD, prop],
                                       text=True).strip()

    blob = bytes(map(int, lcd("panel_init_sequence", "bu").split()))
    records = panel_records(blob)
    if len(records) != 70 or records[-2:] != [
            dict(delay_after_ms=120, dcs="11"), dict(delay_after_ms=20, dcs="29")]:
        raise ValueError("unexpected panel wake sequence")
    panel = {k: int(lcd(k)) for k in (
        "lcd_x", "lcd_y", "lcd_dclk_freq", "lcd_dsi_lane", "lcd_dsi_format",
        "lcd_ht", "lcd_hbp", "lcd_hspw", "lcd_vt", "lcd_vbp", "lcd_vspw",
        "lcd_pwm_ch", "lcd_pwm_freq", "lcd_pwm_pol", "reset_en_delay_ms")}
    panel["lcd_gpio_0"] = list(map(int, lcd("lcd_gpio_0").split()))
    panel["init"] = records
    (out / "panel.json").write_text(json.dumps(panel, indent=2) + "\n")
    boot = 0x50000
    size, = struct.unpack_from("<I", image, boot + 8)
    page, = struct.unpack_from("<I", image, boot + 36)
    (out / "zImage").write_bytes(image[boot + page:boot + page + size])
    # Tina moves the inode count to the end of the first 32 bytes.
    for name, start in [("rootfs", 0x2e0000), ("extrootfs", 0x570000),
                        ("extend", 0x670000)]:
        used, = struct.unpack_from("<Q", image, start + 40)
        raw = image[start:start + used]
        fixed = raw[:4] + raw[28:32] + raw[4:28] + raw[32:]
        (out / (name + ".squashfs")).write_bytes(fixed)
    # The Bluetooth firmware, under the names that os/board/build expects
    for name, target in (("fw", "bt_fw.bin"), ("config", "bt_config.bin")):
        (out / target).write_bytes(subprocess.check_output(
            ["unsquashfs", "-cat", out / "extrootfs.squashfs", f"lib/firmware/bt/rtl8723fs_{name}"]))
    print(f"Extracted {len(records)} panel commands to {out}.")


if __name__ == "__main__":
    os.umask(0o077)
    board = ROOT / "target/board"
    extract(Path(sys.argv[1]) if len(sys.argv) > 1 else board / "original-nor.bin",
            board / "factory")
