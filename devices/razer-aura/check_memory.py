"""Compare compiled fixed memory reservations with RC2 PVT Android data."""
import subprocess
import sys


def get(*args):
    return subprocess.check_output(["fdtget", *args], text=True).split()


def check(path):
    ranges = []
    for name in get("-l", path, "/reserved-memory"):
        node = "/reserved-memory/" + name
        props = get("-p", path, node)
        if "reg" not in props:
            continue
        values = get("-tx", path, node, "reg")
        if len(values) != 4:
            raise ValueError(f"unexpected reg format in {node}")
        high, low, upper, lower = (int(cell, 16) for cell in values)
        start, size = high << 32 | low, upper << 32 | lower
        if size == 0:
            raise ValueError(f"empty reservation in {node}")
        if start in (0xaf000000, 0xafa00000) and "no-map" not in props:
            raise ValueError(f"missing no-map in {node}")
        ranges.append((start, start + size, name))
    ranges.sort()
    for left, right in zip(ranges, ranges[1:]):
        if left[1] > right[0]:
            raise ValueError(f"{left[2]} overlaps {right[2]}")
    # Mainline splits Android's removed_region across several adjacent nodes.
    for start, end in [(0x85fc0000, 0x88f00000), (0x9d400000, 0x9f800000),
                       (0xaf000000, 0xaf800000), (0xaf800000, 0xafa00000),
                       (0xafa00000, 0xb0000000)]:
        cursor = start
        for base, limit, _ in ranges:
            if base == cursor and limit <= end:
                cursor = limit
        if cursor != end:
            raise ValueError(f"missing coverage at {cursor:#x}")
    print(f"Checked {len(ranges)} fixed reservations, no overlaps")


if __name__ == "__main__":
    check(sys.argv[1])
