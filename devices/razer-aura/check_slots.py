#!/usr/bin/env python3
"""Read an offline primary UFS GPT prefix. Never modify slot attributes."""
import argparse
from pathlib import Path
import struct
import zlib


def slots(data):
    sector = 4096
    header = bytearray(data[sector:2 * sector])
    if len(header) != sector or header[:8] != b"EFI PART":
        raise ValueError("expected a 4096-byte-sector GPT")
    size, checksum = struct.unpack_from("<II", header, 12)
    header[16:20] = bytes(4)
    if not 92 <= size <= sector or zlib.crc32(header[:size]) != checksum:
        raise ValueError("bad GPT header CRC")
    lba, count, stride, crc = struct.unpack_from("<QIII", header, 72)
    start = lba * sector
    end = start + count * stride
    if lba < 2 or stride < 128 or not count or end > len(data):
        raise ValueError("invalid or truncated GPT entries")
    table = data[start:end]
    if zlib.crc32(table) != crc:
        raise ValueError("bad GPT table CRC")
    found = {}
    for pos in range(0, len(table), stride):
        if table[pos:pos + 16] == bytes(16):
            continue
        name = table[pos + 56:pos + 128].decode("utf-16le").split("\0")[0]
        if name not in ("boot_a", "boot_b"):
            continue
        if name in found:
            raise ValueError("duplicate slot")
        flags = struct.unpack_from("<Q", table, pos + 48)[0] >> 48
        found[name] = dict(priority=flags & 3, active=bool(flags & 4),
                           retries=(flags >> 3) & 7, successful=bool(flags & 64),
                           unbootable=bool(flags & 128))
    if len(found) != 2 or sum(entry["active"] for entry in found.values()) != 1:
        raise ValueError("ambiguous A/B layout")
    return found


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("snapshot", type=Path)
    args = parser.parse_args()
    with args.snapshot.open("rb") as stream:
        for name, info in slots(stream.read(1024 * 1024)).items():
            print(name, info)
