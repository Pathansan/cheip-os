#!/usr/bin/env python3
"""The keyboard's word lists (shell/src/words/*.txt), made from those of
Android's own keyboard (AOSP LatinIME, Apache License 2.0):

  https://android.googlesource.com/platform/packages/inputmethods/LatinIME/+/refs/heads/main/dictionaries

usage: words.py OUT IN.combined.gz [IN.combined.gz ...]

One word a line, sorted: how common it is (two hexadecimal digits), the word in
small letters and, only where it is written in another way, a tab and that.
Rude words and abbreviations nobody types are left out.
"""
import gzip
import re
import sys

KEEP = 40000
GOOD = re.compile(r"[^\W\d_]+(['-][^\W\d_]+)*'?$")


def main():
    best = {}
    for name in sys.argv[2:]:
        for line in gzip.open(name, "rt", encoding="utf-8"):
            if not line.startswith(" word="):
                continue
            f = dict(p.split("=", 1) for p in line.strip().split(",") if "=" in p)
            w = f["word"]
            bad = f.get("possibly_offensive") == "true" or f.get("not_a_word") == "true"
            if bad or f.get("flags") in ("offensive", "nonword", "hand") or not GOOD.match(w) or len(w) > 24:
                continue
            k, n = w.lower(), int(f["f"])
            # "us" and "US": the more common one stands for both
            if n > 0 and (k not in best or n > best[k][0]):
                best[k] = (n, w)
    top = sorted(best.items(), key=lambda x: (-x[1][0], x[0]))[:KEEP]
    with open(sys.argv[1], "w", encoding="utf-8") as out:
        # by code points, as Rust compares strings
        for k, (n, w) in sorted(top):
            out.write(f"{n:02x}{k}" + (f"\t{w}" if w != k else "") + "\n")


main()
