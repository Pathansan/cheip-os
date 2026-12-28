#!/usr/bin/python3
"""Lumia 950 XL, front camera: two changes to the tuning of the LineageOS port.

  front-tuning.py DIR     the folder with vs6955.lsc and vs6955-cpp.yaml

- Lens: cool white LED lamps measure like daylight (about 5300 K) but have no
  infrared, and the daylight tables turned the corners of a white ceiling green
  (Cr -20, with the table of the lamps 0 to -5). The lamps' table goes up to
  5600 K, daylight begins above it.
- Noise: less smoothing, skin and hair looked like wax.
"""
import struct, sys

SET = 4 * 221 * 2
d = sys.argv[1]
b = open(d + "/vs6955.lsc", "rb").read()
n = struct.unpack("<I", b[:4])[0]
if len(b) != 4 + n * (4 + SET):
    sys.exit("vs6955.lsc is not what it was")
sets = {}
for i in range(n):
    p = 4 + i * (4 + SET)
    sets[struct.unpack("<I", b[p:p + 4])[0]] = b[p + 4:p + 4 + SET]
if sorted(sets) != [2300, 3000, 4100, 5000, 6500, 7500]:
    sys.exit("vs6955.lsc has other tables: %s" % sorted(sets))
sets[5000] = sets[5600] = sets[4100]
with open(d + "/vs6955.lsc", "wb") as f:
    f.write(struct.pack("<I", len(sets)))
    for ct in sorted(sets):
        f.write(struct.pack("<I", ct) + sets[ct])

t = open(d + "/vs6955-cpp.yaml").read()
was = "luma:\n  reach: 10\n  threshold: 3\n  strength: 0.8\n"
if t.count(was) != 1:
    sys.exit("vs6955-cpp.yaml is not what it was")
open(d + "/vs6955-cpp.yaml", "w").write(t.replace(was, "luma:\n  reach: 10\n  threshold: 2.5\n  strength: 0.55\n"))
