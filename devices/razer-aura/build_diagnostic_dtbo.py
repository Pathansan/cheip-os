#!/usr/bin/env python3
"""Build an offline Android DT table with minimal Aura revision overlays."""
import argparse
from pathlib import Path
import struct
import subprocess
import sys
import tempfile

HERE = Path(__file__).resolve().parent
HEADER = struct.Struct(">8I")
ENTRY = struct.Struct(">8I")
MAGIC = 0xd7b7ab1e


def run(*args):
    return subprocess.check_output(args, text=True).strip()


def build(template, base, output):
    header = HEADER.unpack_from(template)
    magic, total, header_size, entry_size, count, start, page, version = header
    if (magic, header_size, entry_size, count, start, page, version) != (
            MAGIC, 32, 32, 2, 32, 4096, 0) or not 96 <= total <= len(template):
        raise ValueError("expected an Aura v0 DT table with two entries")
    entries, payloads = [], []
    offset = start + count * entry_size
    with tempfile.TemporaryDirectory() as directory:
        work = Path(directory)
        reference = work / "reference.dtbo"
        overlay = work / "test.dtbo"
        run("dtc", "-@", "-I", "dts", "-O", "dtb", "-o", overlay, HERE / "pvt-test.dtso")
        seen = set()
        for i in range(count):
            size, pos, *selection = ENTRY.unpack_from(template, start + i * entry_size)
            if pos < start + count * entry_size or size < 40 or pos + size > total:
                raise ValueError("overlay outside Android DT table")
            reference.write_bytes(template[pos:pos + size])
            hw = run("fdtget", "-tx", reference, "/", "fih,hw-id")
            if hw not in ("2 4 0", "2 5 0") or hw in seen:
                raise ValueError("unexpected Aura revision")
            seen.add(hw)
            revision = "PVT" if hw == "2 4 0" else "MP"
            for prop, expected in (("qcom,msm-id", "141 20000"), ("qcom,board-id", "8 0")):
                if run("fdtget", "-tx", reference, "/", prop) != expected:
                    raise ValueError(f"unexpected {prop}")
            for node in ("/", "/fragment@0/__overlay__"):
                run("fdtput", "-tx", overlay, node, "fih,hw-id", *hw.split())
            run("fdtput", "-ts", overlay, "/fragment@0/__overlay__", "model",
                f"Razer Phone 2 (RC2 {revision})")
            merged = work / "merged.dtb"
            run("fdtoverlay", "-i", base, "-o", merged, overlay)
            if run("fdtget", "-tx", merged, "/", "fih,hw-id") != hw:
                raise ValueError("identity overlay did not apply")
            for check in ("check_memory.py", "check_usb.py"):
                print(run(sys.executable, HERE / check, merged))
            blob = overlay.read_bytes()
            entries.append(ENTRY.pack(len(blob), offset, *selection))
            payloads.append(blob)
            offset += len(blob)
            print(f"{revision} overlay merges with diagnostic Linux DTB")
    table = HEADER.pack(MAGIC, offset, header_size, entry_size, count, start, page, version)
    with output.open("xb") as stream:
        stream.write(table + b"".join(entries + payloads))
    print(f"{output} written for offline testing")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("reference_dtbo", type=Path)
    parser.add_argument("linux_dtb", type=Path)
    parser.add_argument("output", type=Path)
    args = parser.parse_args()
    build(args.reference_dtbo.read_bytes(), args.linux_dtb, args.output)
