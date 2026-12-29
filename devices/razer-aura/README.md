# Razer Phone 2 (aura)

Host-side development only. The first milestone is an observable mainline
kernel boot into a RAM-only postmarketOS console. No hardware feature has
been validated under Cheip OS. The folder name is provisional.

## Install

There is no installable image. Do not flash the prototype DTB. Fastboot USB
enumeration failed on the development phone even though recovery ADB worked.
Establish a repeatable temporary boot and recovery path before on-device tests.

## Reproduce the board checks

Use Python 3, cpp and the device-tree-compiler tools. From this directory run

```sh
./check.sh "$LINUX/arch/arm64/boot/dts/qcom" "$LINUX/include"
python3 probe_dtbo.py /path/to/aura/dtbo.img
AURA_DTBO=/path/to/aura/dtbo.img python3 -B -m unittest
```

The check compiles a temporary DTB and validates the board identity.
The probe reads the [LineageOS aura](https://download.lineageos.org/devices/aura/builds)
22.2 nightly from 2026-12-11. It expects that build's overlay layout.
A newer build may reorder fragments. Keep images outside this repository.

| RC2 revision | FIH ID | Touch bus | IRQ / reset / power GPIOs |
| --- | --- | --- | --- |
| MP | 2 5 0 | SE14, address 0x20 | 31 / 32 / 44 |
| PVT | 2 4 0 | SE14, address 0x20 | 31 / 32 / 44 |

The Android base tree maps qupv3_se14_i2c to 0xa98000, which matches
mainline i2c14. Both overlays describe Synaptics DSX. They also include
NT36830 dual-DSI panel configurations. The running LineageOS 22.2 device identifies as RC2 PVT.
Its touchscreen resolves to i2c@a98000/synaptics_dsx@20. The display
selection is mdss_dsi_nt36830_wqhd_dualdsi_extclk_cmd_10bit. Android
reports 1440 × 2560 at 48, 50, 60, 90 and 120 Hz.

## Memory layout

The PVT merged tree reports board ID 8,0. The standalone tree uses this
value pending bootloader tests. The Android base tree alone uses 0,0.
Linux 6.18 sdm845.dtsi splits the Android removed_region into several
adjacent reservations. Keep those upstream definitions. The board adds
36 MiB for the splash buffer and 16 MiB for FIH NV, ramoops and FIH data.
The check script tests fixed ranges for overlaps and required coverage.
Dynamic allocations and bootloader changes still need runtime validation.

## Experimental console

See [console build and QEMU checks](CONSOLE.md) for Linux 6.18.68,
the opt-in USB2 device tree and the limits of the virtual boot test.

See [offline packaging and fallback checks](OFFLINE.md) for the Android v1
container and the unresolved vendor overlay incompatibility.

See [rear RGB logo](RGB.md) for the optional LP5523 device tree and solid-color control.

## Next hardware work

1. Map PMIC rails and confirm dynamic reservations.
   Confirm the bootloader's DT selection and whether it applies vendor overlays.
2. Establish an early logging path and USB peripheral mode with storage
   disabled. Check the Type-C controller and redriver wiring first.
3. Validate the touch controller protocol, power rails and GPIO polarity.
   Bring up DRM/KMS at a conservative panel-supported refresh rate.
4. Test the [Cheip OS porting sequence](../../docs/PORTING.md) after the
   postmarketOS console boots reliably. Record each hardware result separately.
