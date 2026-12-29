#!/usr/bin/env python3
"""Cross-check the two RC2 overlays in a local LineageOS aura dtbo.img."""
import argparse
import json
import struct
import subprocess
import tempfile
from pathlib import Path


def inspect(image):
    if len(image) < 32:
        raise ValueError("truncated DT table")
    magic, size, header, stride, count, start, _, version = struct.unpack_from(">8I", image)
    if (magic, version, count) != (0xd7b7ab1e, 0, 2):
        raise ValueError("expected a version 0 RC2 table with two entries")
    if not 32 <= header <= start or stride < 32 or start + stride * count > size or size > len(image):
        raise ValueError("invalid table bounds")
    revisions = {}
    with tempfile.TemporaryDirectory() as directory:
        blob = Path(directory) / "overlay.dtb"

        def read(node, prop, fmt="x"):
            return subprocess.check_output(
                ["fdtget", "-t", fmt, blob, node, prop], text=True
            ).strip()

        for i in range(count):
            length, offset = struct.unpack_from(">II", image, start + i * stride)
            if offset < start + stride * count or offset + length > size or length < 40:
                raise ValueError("invalid overlay bounds")
            blob.write_bytes(image[offset:offset + length])
            hw = read("/", "fih,hw-id")
            revision = {"2 4 0": "PVT", "2 5 0": "MP"}.get(hw)
            if not revision or revision in revisions or not read("/", "model", "s").endswith("RC2 " + revision):
                raise ValueError("unexpected RC2 revision")
            if read("/", "qcom,msm-id") != "141 20000" or read("/", "qcom,board-id") != "8 0":
                raise ValueError("unexpected SoC or board")
            if "/fragment@110:target:0" not in read("/__fixups__", "qupv3_se14_i2c", "s").split():
                raise ValueError("unexpected touchscreen bus")
            touch = "/fragment@110/__overlay__/synaptics_dsx@20"
            revisions[revision] = {
                "fih,hw-id": hw,
                "touch": read(touch, "compatible", "s"),
                "gpio": {key: int(read(touch, "synaptics," + key + "-gpio").split()[1], 16)
                         for key in ("power", "irq", "reset")},
            }
    return revisions


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("image", type=Path)
    args = parser.parse_args()
    try:
        print(json.dumps(inspect(args.image.read_bytes()), indent=2, sort_keys=True))
    except (ValueError, OSError, subprocess.CalledProcessError) as error:
        parser.error(str(error))
