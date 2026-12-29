"""Check the LP5523 topology in the experimental RGB device tree."""
import subprocess
import sys

dtb = sys.argv[1]

def read(node, prop, fmt="x"):
    return subprocess.check_output(["fdtget", "-t", fmt, dtb, node, prop], text=True).strip()

def expect(node, prop, value, fmt="x"):
    actual = read(node, prop, fmt)
    if actual != value:
        raise ValueError(f"{node} {prop}: expected {value}, got {actual}")

bus = read("/__symbols__", "i2c4", "s")
tlmm = read("/__symbols__", "tlmm", "s")
logo = read("/__symbols__", "logo", "s")
if logo != bus + "/led-controller@32" or not bus.endswith("/i2c@890000"):
    raise ValueError("unexpected logo bus or address")
expect(bus, "status", "okay", "s")
expect(logo, "compatible", "national,lp5523", "s")
expect(logo, "label", "aura-logo", "s")
expect(logo, "reg", "32")
expect(logo, "enable-gpios", read(tlmm, "phandle") + " 17 0")
expect(tlmm + "/logo-ldo-hog", "gpios", "1a 0")
expect(tlmm + "/logo-ldo-hog", "output-high", "")
expect(logo, "clock-mode", "1", "bx")
channels = subprocess.check_output(["fdtget", "-l", dtb, logo], text=True).split()
if channels != [f"led@{i}" for i in range(9)]:
    raise ValueError("unexpected channel list or order")
for i, color in enumerate([2, 3] * 3 + [1] * 3):
    node = f"{logo}/led@{i}"
    expect(node, "reg", str(i))
    expect(node, "color", str(color))
    expect(node, "led-cur", "50", "bx")
    expect(node, "max-cur", "50", "bx")
print("LP5523 bus, GPIOs, channel order and current limits verified")
