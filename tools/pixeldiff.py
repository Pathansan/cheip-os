#!/usr/bin/env python3
"""pixeldiff.py OLD NEW: compares the pictures two cheip-screens runs made.
Moving pictures ("back", the names fading in) are only reported; any other
picture may differ by at most 4 of 255 (blending rounded once more or less),
except for one letter's edges: a letter's place is rounded to a fraction of a
pixel, and may round the other way (up to 100 pixels, by at most 32)."""
import sys, pathlib
import numpy as np
from PIL import Image
old, new = map(pathlib.Path, sys.argv[1:3])
names = sorted(p.name for p in old.glob("*.png"))
assert names and names == sorted(p.name for p in new.glob("*.png")), "different sets of pictures"
bad = 0
for n in names:
    a, b = (np.asarray(Image.open(d / n).convert("RGB")).astype(int) for d in (old, new))
    assert a.shape == b.shape, n
    d = abs(a - b).max(axis=2)
    ys, xs = np.nonzero(d > 4)
    where = f" in x {xs.min()}-{xs.max()} y {ys.min()}-{ys.max()}" if len(xs) else ""
    moving = "-back-" in n and "end" not in n
    print(f"{n:28s} changed {np.count_nonzero(d):6d} px, over 4: {len(xs):5d}, largest {d.max():3d}{where}{' (moving)' if moving else ''}")
    bad += (len(xs) > 100 or d.max() > 32) and not moving
print("PIXELDIFF", "ok" if not bad else f"{bad} pictures differ")
sys.exit(bool(bad))
