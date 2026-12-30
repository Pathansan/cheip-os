#!/usr/bin/env python3
"""The keyboard's emoji, shell/src/emoji.txt, from Unicode's own list.
Usage: tools/emoji.py emoji-test.txt      (https://unicode.org/Public/17.0.0/emoji/)

One line for each group, in Unicode's order. Left out: the skin tones (six of
almost everything with a hand) and what is newer than Emoji 16, which the font
of a phone not updated for a while would show as an empty box."""
import os, re, sys

NEWEST = 16.0
OUT = os.path.join(os.path.dirname(os.path.dirname(os.path.abspath(__file__))), "shell", "src", "emoji.txt")
groups, name = {}, ""
for l in open(sys.argv[1], encoding="utf-8"):
    if l.startswith("# group:"):
        name = l[8:].strip()
    m = re.match(r"([0-9A-F ]+?)\s*; fully-qualified\s*# \S+ E(\d+\.\d+) ", l)
    if m and float(m[2]) <= NEWEST and not re.search(r"\b1F3F[B-F]\b", m[1]):
        groups.setdefault(name, []).append("".join(chr(int(c, 16)) for c in m[1].split()))
with open(OUT, "w", encoding="utf-8") as o:
    o.write("# Made by tools/emoji.py from emoji-test.txt, © Unicode, Inc., https://www.unicode.org/terms_of_use.html\n")
    for g in groups.values():
        o.write(" ".join(g) + "\n")
print({g: len(e) for g, e in groups.items()})
