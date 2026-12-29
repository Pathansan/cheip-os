#!/usr/bin/python3
"""colour-tuning.py DIR: contrast and colours of both cameras, by eye

The values taken over from Windows left the pictures pale and, by lamps,
greenish. DIR holds the tuning files of the camss IPA.

- Tone mapping takes more of the haze away (blackClip).
- The colour matrices are a little stronger, greys stay what they are.
- Rear: lamps greener than daylight are light too. The white wall by them was
  outside the greys, and the balance went by whatever was left.
"""
import re
import sys

LUMA = (0.299, 0.587, 0.114)
# file: colours, least blackClip, how far the greys go on the side of green
CAMERAS = {
    "imx230.yaml": (1.10, 200, 2.0),
    "vs6955.yaml": (1.15, 200, 1.0),
}


def numbers(text):
    return [float(v) for v in text.split(",")]


def matrix(match, colours):
    m = numbers(match[2])
    s = [[(1 - colours) * LUMA[j] + (colours if i == j else 0) for j in range(3)]
         for i in range(3)]
    out = [sum(s[i][k] * m[3 * k + j] for k in range(3))
           for i in range(3) for j in range(3)]
    return match[1] + ", ".join("%.6f" % v for v in out) + match[3]


def black(match, least):
    v = numbers(match[2])
    v[1::2] = [max(x, least) for x in v[1::2]]
    return match[1] + ", ".join("%g" % x for x in v) + match[3]


def white(match, wider):
    ct, v = float(match[2]), numbers(match[4])
    if len(v) != 6:  # the list that chooses the colour matrix
        return match[0]
    # Not by candles and bulbs, where wood would pass for white
    k = 1 + (wider - 1) * min(max((ct - 3500) / 500, 0), 1)
    v[4:] = [v[i] + k * (v[4 + i] - v[i]) for i in range(2)]
    return match[1] + match[2] + match[3] + ", ".join("%.4f" % x for x in v) + match[5]


for name, (colours, least, wider) in CAMERAS.items():
    path = f"{sys.argv[1]}/{name}"
    text = open(path).read()
    text, n = re.subn(r"(ccm: \[ )([^\]]*?)( \])", lambda m: matrix(m, colours), text)
    text, k = re.subn(r"(blackClip: \[ )([^\]]*?)( \])", lambda m: black(m, least), text)
    assert n and k == 1, path
    if wider != 1:
        text, n = re.subn(r"(- ct: )(\d+)(\s+ratios: \[ )([^\]]*?)( \])",
                          lambda m: white(m, wider), text)
        assert n, path
    open(path, "w").write(text)
