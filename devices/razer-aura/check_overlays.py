#!/usr/bin/env python3
"""Test aura Android overlays against their original DTB and a candidate."""
import argparse
from pathlib import Path
import struct
import subprocess
import tempfile
import zlib

from probe_dtbo import inspect


def base_tree(boot):
    if boot[:8] != b"ANDROID!" or len(boot) < 4096:
        raise ValueError("expected an Android boot image")
    size = struct.unpack_from("<I", boot, 8)[0]
    if struct.unpack_from("<II", boot, 36) != (4096, 1) or size > len(boot) - 4096:
        raise ValueError("unexpected boot layout")
    dec = zlib.decompressobj(31)
    dec.decompress(boot[4096:4096 + size])
    tree = dec.unused_data
    if not dec.eof or len(tree) < 40 or struct.unpack_from(">II", tree) != (0xd00dfeed, len(tree)):
        raise ValueError("expected one DTB after the gzip kernel")
    return tree


def properties(blob, node):
    output = subprocess.check_output(["fdtget", "-p", blob, node], text=True)
    return set(output.split())


def compare(boot, dtbo, candidate):
    versions = inspect(dtbo)
    stride, first = struct.unpack_from(">I4xI", dtbo, 12)
    symbols = properties(candidate, "/__symbols__")
    passed = True
    with tempfile.TemporaryDirectory() as temp:
        root = Path(temp)
        original, overlay = root / "base.dtb", root / "revision.dtbo"
        original.write_bytes(base_tree(boot))
        for i, revision in enumerate(versions):
            length, offset = struct.unpack_from(">II", dtbo, first + i * stride)
            overlay.write_bytes(dtbo[offset:offset + length])
            missing = properties(overlay, "/__fixups__") - symbols
            for base in (original, candidate):
                result = subprocess.run(["fdtoverlay", "-i", base, "-o", root / "result.dtb",
                                         overlay], capture_output=True, text=True)
                if base == original and result.returncode:
                    raise ValueError("reference overlay failed: " + result.stderr.strip())
            print(revision, "reference OK,", len(missing), "missing symbols,",
                  result.stderr.strip() if result.returncode else "candidate OK")
            passed &= not result.returncode and not missing
    return passed


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("boot", type=Path)
    parser.add_argument("dtbo", type=Path)
    parser.add_argument("candidate", type=Path)
    args = parser.parse_args()
    raise SystemExit(0 if compare(args.boot.read_bytes(), args.dtbo.read_bytes(), args.candidate) else 1)
