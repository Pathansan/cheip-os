"""Synthetic GPT tests and optional offline image tests."""
import os
from pathlib import Path
import struct
import unittest
from unittest.mock import Mock
import zlib

from check_slots import slots
from package_console import NAME, verify


def fixture(active=(False, True)):
    data = bytearray(3 * 4096)
    for i, name in enumerate(("boot_a", "boot_b")):
        pos = 8192 + i * 128
        data[pos] = 1
        flags = 3 | (int(active[i]) << 2) | ((6 - i) << 3) | 64
        struct.pack_into("<Q", data, pos + 48, flags << 48)
        data[pos + 56:pos + 68] = name.encode("utf-16le")
    struct.pack_into("<8sII", data, 4096, b"EFI PART", 65536, 92)
    struct.pack_into("<QIII", data, 4096 + 72, 2, 2, 128, zlib.crc32(data[8192:8448]))
    struct.pack_into("<I", data, 4096 + 16, zlib.crc32(data[4096:4096 + 92]))
    return data


class SlotTests(unittest.TestCase):
    def test_slot_fields(self):
        info = slots(fixture())
        self.assertFalse(info["boot_a"]["active"])
        self.assertEqual(info["boot_b"], dict(priority=3, active=True, retries=5,
                                              successful=True, unbootable=False))

    def test_bad_crc(self):
        for offset in (4096 + 24, 8192 + 49):
            data = fixture()
            data[offset] ^= 1
            with self.assertRaisesRegex(ValueError, "CRC"):
                slots(data)

    def test_short_read(self):
        with self.assertRaisesRegex(ValueError, "truncated"):
            slots(fixture()[:8400])

    def test_ambiguous(self):
        for pair in ((False, False), (True, True)):
            with self.assertRaisesRegex(ValueError, "ambiguous"):
                slots(fixture(pair))


@unittest.skipUnless(os.getenv("AURA_OUT"), "set AURA_OUT to the console output")
class ImageTests(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        path = Path(os.environ["AURA_OUT"])
        cls.parts = tuple((path / p).read_bytes() for p in (
            "arch/arm64/boot/Image", "aura.cpio.gz", "sdm845-razer-aura-usb.dtb"))
        cls.image = path / NAME

    def test_roundtrip(self):
        verify(self.image, *self.parts)

    def test_corrupt_fields(self):
        buf = bytearray(self.image.read_bytes())
        damaged = Mock()
        damaged.read_bytes.return_value = buf
        avb = struct.unpack_from(">Q", buf, len(buf) - 44)[0]
        for pos in (0, 36, 40, 64, 576, 608, 1644, 4096, avb + 28,
                    avb + 256 + 132, avb + 256 + 168, -64):
            with self.subTest(pos=pos):
                buf[pos] ^= 1
                with self.assertRaises(ValueError):
                    verify(damaged, *self.parts)
                buf[pos] ^= 1
