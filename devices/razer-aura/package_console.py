#!/usr/bin/env python3
"""Build and independently check an offline Android v1 container for aura."""
import argparse
import gzip
import hashlib
from pathlib import Path
import struct
import subprocess
import sys
import tempfile
import zlib

PAGE = 4096
SIZE = 64 << 20
CMD = "rdinit=/init loglevel=8 ignore_loglevel"
NAME = "aura-offline.img"


def require(condition, message):
    if not condition:
        raise ValueError(message)


def align(n):
    return (n + PAGE - 1) // PAGE * PAGE


def verify(image, kernel, ramdisk, tree):
    data = image.read_bytes()
    require(len(data) == SIZE and data[:8] == b"ANDROID!", "boot size or magic")
    k, ka, r, ra, second, sa, tags, page, version, os_version = struct.unpack_from("<10I", data, 8)
    require((ka, ra, second, sa, tags, page, version, os_version) ==
            (0x8000, 0x1000000, 0, 0, 0x100, PAGE, 1, 0), "v1 layout")
    require(struct.unpack_from("<IQI", data, 1632) == (0, 0, 1648), "v1 extension")
    require(data[64:576] == CMD.encode().ljust(512, b"\0") and not any(data[608:1632]),
            "command line")
    require(0 < k < ra - ka and r == len(ramdisk), "payload sizes")
    start = PAGE + align(k)
    payload = data[PAGE:PAGE + k]
    require(data[start:start + r] == ramdisk, "ramdisk mismatch")
    digest = hashlib.sha1()
    for part in (payload, ramdisk, b"", b""):
        digest.update(part)
        digest.update(struct.pack("<I", len(part)))
    require(data[576:596] == digest.digest(), "v1 image ID")
    dec = zlib.decompressobj(31)
    require(dec.decompress(payload) == kernel and dec.eof, "gzip kernel mismatch")
    require(dec.unused_data == tree, "appended DTB mismatch")
    require(struct.unpack_from(">II", tree) == (0xd00dfeed, len(tree)), "DTB header")
    require(kernel[56:60] == b"ARM\x64", "ARM64 magic")
    require(0 < struct.unpack_from("<Q", kernel, 16)[0] <= ra - ka, "kernel footprint")
    require(gzip.decompress(ramdisk).startswith(b"070701"), "initramfs format")
    footer = struct.unpack_from(">4sIIQQQ", data, SIZE - 64)
    magic, major, minor, original, offset, length = footer
    require((magic, major, minor) == (b"AVBf", 1, 0), "AVB footer")
    require(original == start + align(r) == offset and
            256 <= length <= SIZE - 64 - offset, "AVB bounds")
    require(data[offset:offset + 4] == b"AVB0", "AVB metadata")
    require(struct.unpack_from(">I", data, offset + 28)[0] == 0, "expected unsigned AVB")
    # Pin the expected descriptor type and partition, not only its integrity.
    auth, aux = struct.unpack_from(">QQ", data, offset + 12)
    desc_offset, desc_size = struct.unpack_from(">QQ", data, offset + 96)
    require(256 + auth + aux == length and desc_offset + desc_size <= aux,
            "AVB descriptor bounds")
    desc = offset + 256 + auth + desc_offset
    tag, following, image_size = struct.unpack_from(">QQQ", data, desc)
    require(tag == 2 and following + 16 == desc_size and image_size == original,
            "expected a single hash descriptor")
    require(data[desc + 24:desc + 56].rstrip(b"\0") == b"sha256", "AVB hash algorithm")
    require(struct.unpack_from(">IIII", data, desc + 56) == (4, 32, 32, 0),
            "AVB hash fields")
    require(data[desc + 132:desc + 136] == b"boot", "AVB partition name")
    salt = data[desc + 136:desc + 168]
    require(data[desc + 168:desc + 200] == hashlib.sha256(salt + data[:original]).digest(),
            "AVB digest")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("out", type=Path)
    parser.add_argument("--avbtool", type=Path, required=True, help="AOSP avbtool.py")
    parser.add_argument("--mkbootimg", default="mkbootimg")
    parser.add_argument("--verify-only", action="store_true")
    args = parser.parse_args()
    out = args.out.resolve()
    kernel = (out / "arch/arm64/boot/Image").read_bytes()
    dtb = out / "sdm845-razer-aura-usb.dtb"
    tree = dtb.read_bytes()
    ramdisk = out / "aura.cpio.gz"
    init = ramdisk.read_bytes()
    for check in ("check_memory.py", "check_usb.py"):
        subprocess.run([sys.executable, Path(__file__).with_name(check), dtb], check=True)
    avb = [sys.executable, args.avbtool]
    with tempfile.TemporaryDirectory(dir=out) as temp:
        image = Path(temp) / "boot.img"
        if args.verify_only:
            image.symlink_to(out / NAME)
        if not args.verify_only:
            combined = Path(temp) / "Image.gz-dtb"
            combined.write_bytes(gzip.compress(kernel, mtime=0) + tree)
            subprocess.run([args.mkbootimg, "--header_version", "1", "--pagesize", str(PAGE),
                            "--base", "0", "--kernel_offset", "0x8000",
                            "--ramdisk_offset", "0x01000000", "--tags_offset", "0x100",
                            "--second_offset", "0", "--cmdline", CMD, "--kernel", combined,
                            "--ramdisk", ramdisk, "--output", image], check=True)
            salt = hashlib.sha256(combined.read_bytes() + init).hexdigest()
            subprocess.run(avb + ["add_hash_footer", "--image", image, "--partition_size",
                                  str(SIZE), "--partition_name", "boot", "--algorithm",
                                  "NONE", "--hash_algorithm", "sha256", "--salt", salt], check=True)
        verify(image, kernel, init, tree)
        subprocess.run(avb + ["verify_image", "--image", image], check=True)
        if not args.verify_only:
            image.replace(out / NAME)
    print(hashlib.file_digest((out / NAME).open("rb"), "sha256").hexdigest(), NAME)


if __name__ == "__main__":
    main()
