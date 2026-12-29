"""Run with python3 -m unittest. Set AURA_DTBO for the integration test."""
import os
from pathlib import Path
import struct
import unittest

from probe_dtbo import inspect


class OverlayTests(unittest.TestCase):
    def test_rejects_non_dtbo(self):
        for bad in (b"", b"ANDROID!" + bytes(100)):
            with self.assertRaises(ValueError):
                inspect(bad)

    def test_rejects_truncated_table(self):
        with self.assertRaisesRegex(ValueError, "table bounds"):
            inspect(struct.pack(">8I", 0xd7b7ab1e, 96, 32, 32, 2, 32, 4096, 0))

    def test_rejects_overlapping_header_or_past_end(self):
        header = struct.pack(">8I", 0xd7b7ab1e, 160, 32, 32, 2, 32, 4096, 0)
        for offset in (0, 32, 95, 121):
            with self.assertRaisesRegex(ValueError, "overlay bounds"):
                inspect(header + struct.pack(">II", 40, offset) + bytes(120))

    @unittest.skipUnless(os.getenv("AURA_DTBO"), "supply a local aura dtbo.img")
    def test_lineage_overlays(self):
        result = inspect(Path(os.environ["AURA_DTBO"]).read_bytes())
        self.assertEqual(set(result), {"MP", "PVT"})
        for board in result.values():
            self.assertEqual(board["touch"], "synaptics,dsx-i2c")
            self.assertEqual(board["gpio"], dict(power=44, irq=31, reset=32))
