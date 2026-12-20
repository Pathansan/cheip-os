# Nokia N9 (`nokia-n9` / RM-696) — postmarketOS / Nura Cheip OS Port

Target: run **real postmarketOS / Nura-based Cheip OS** (Alpine `armv7`,
`cheip-shell`, `postmarketos-ui-cheip`) on the **Nokia N9** (`TI OMAP3630/DM3730
ES1.2`, **1 GB RAM**, 14.8 GiB eMMC on `/dev/mmcblk1`, 480×854 AMOLED DSI
command-mode panel `nokia,pyrenees`, PowerVR SGX530).

The hardware-verified **Linux 6.6** kernel patch, I2C map, udev rules,
modprobe blacklists, ALSA UCM2 configs, and kernel config delta in this
folder are extracted from a working RM-696 bring-up (no vendor blobs,
backups, or tokens).

## Verified Hardware Facts (`RM-696`)

| Subsystem | Status | Verified detail |
|---|---|---|
| Display | Working | `nokia,pyrenees` 480×854 AMOLED DSI command-mode (`panel-dsi-cm`, `omapdrm`; verified rev `fe.91.96` on CI `6.6.166-dirty` RAM-boot) |
| Touchscreen | Working | `atmel_mxt_ts` at `1-004b` (`Family: 128 Variant: 1 V1.6.AB`, native `X479Y853`; `maxtouch.cfg` optional/not committed) |
| Wi-Fi | Working | **SDIO on `&mmc3`** (NOT `&mcspi4` — only N950 uses SPI), `ti1273.bin` |
| GPU | Working on 6.6 + `pvrsgx` | PowerVR SGX530; postmarketOS/Nura default uses `linuxkms-software` via `files/shell.env` until `pvrsgx` is packaged |
| Audio | Working | `0x19` (`tlv320dac33`), `0x60` (`tpa6130a2`), `sound/soc/ti/n950.c` + `files/*.conf` |
| Battery / Charging | Working | `0x55` (`bq27521` fuel gauge), `0x6b` (`bq24156` USB charger) |
| USB Gadget | Working | `g_ether` (`0525:a4a2`), static `192.168.42.1/24` on `usb0` |
| eMMC | Working | `/dev/mmcblk1` (`p1` VFAT `MyDocs`, `p2` rootfs, `p3` `/home`) |
| Watchdogs | Working | `omap_wdt` (`initial timeout 30s`) + `twl4030_wdt` (`cfg before=0x1c after_stop=0x1c`, stable 21+ min on CI `6.6.166-dirty` RAM-boot) |
| Proximity (`apds990x`) | Skipped | Broken flex cable on target device (out of scope) |
| Cellular Modem | Skipped | Out of scope for this port |
| Physical Side Buttons | Broken (HW) | Software double-tap wake + hands-free SSH (`192.168.42.1`) |
| BT / Camera / Suspend | Missing | Not yet brought up |

## Critical Safety Rules (`RM-696`)

- **NEVER enable NOLO R&D mode (`0xFFFF -R 1`) or watchdog-disable flags**
  (`no-omap-wd`, `no-ext-wd`, `no-lifeguard-reset`). Keep `R&D mode: disabled`.
- **NOLO RAM-boot rules** (`0xFFFF -m kernel:zImage-dtb -l -b`):
  1. **NO custom cmdline** passed to `0xFFFF -b` (use `CONFIG_CMDLINE` in kernel).
  2. **NO separate `-m initfs`** (embed initramfs via `CONFIG_INITRAMFS_SOURCE`).
  3. **OMAP3-only GZIP kernel** (~7.2 MB `zImage-dtb`).
- **Permanent kernel flashing:** `0xFFFF` cannot flash `mtd2` on the N9; use
  Nokia `flasher 3.12.1` + extracted `ape-algo` (`--flash-only=kernel`).
- **Watchdogs:** keep `omap_wdt.early_enable=1 omap_wdt.timer_margin=30` +
  `CONFIG_WATCHDOG_HANDLE_BOOT_ENABLED=y`. Never open and close
  `/dev/watchdog*` without magic-close `V`.

## Files in this folder

- `device.json` — Cheip OS device metadata (`status: "port"`).
- `deviceinfo` — `armv7` / `omap3-n9` / 480×854 device info.
- `APKBUILD` — `cheip-device-nokia-n9` package, installs what is in `files/`:
  - `shell.env` (`SLINT_BACKEND=linuxkms-software`, safe KMS fallback)
  - `91-n9-backlight.rules` & `92-n9-torch.rules` (group `video`)
  - `modules-load-nokia-n9.conf` & `modprobe-nokia-n9.conf`
    (blacklists bogus `twl4030_charger`, `omap_hdq`, `bq27xxx_battery_hdq`)
  - `10-unmanaged-usb0.conf` (keeps NetworkManager off `usb0`)
  - `N950.conf`, `HiFi.conf`, `VoiceCall.conf` (ALSA UCM2). They must stay in
    `files/`: the release copies only that folder next to the `APKBUILD`.
- `pmaports/device-nokia-n9/`, `pmaports/linux-nokia-n9/` — device and kernel
  packages for postmarketOS/Nura. `build.sh` puts them into pmaports and builds
  them with `pmbootstrap`.
- `kernel/nokia-n9.config` — Linux 6.6 config delta over `omap2plus_defconfig`.
- `kernel/0001-ARM-omap3-n9-display-touch-wifi-audio-power.patch`, `kernel/pvrsgx/`,
  `kernel/pvrsgx-patches/` — the changes to Linux 6.6; `kernel/prepare-tree.sh`
  applies them all.
- `kernel/initramfs-init` — startup script built into the kernel;
  `kernel/make-initramfs.sh` packs it.
- `debian/` — session, services and settings of the Debian 12 (glibc) image.
- `ci-artifact.sh` — fetches the newest kernel or shell build in CI.

## The two images

| | Alpine / postmarketOS base | Debian 12 (glibc) |
|---|---|---|
| Workflow | `build-nokia-n9-pmos.yml` | `build-nokia-n9-glibc.yml` |
| Shell | `device` build (musl), straight to KMS, CPU | `desktop` build, X11 window |
| GPU | no (TI's driver needs glibc) | yes, once TI's user-space driver is installed |
| File | `nokia-n9-pmos-armv7.ext4` | `nokia-n9-debian-glibc-gles2.ext4` |

The Debian image starts X (`cheip-xorg`), the shell (`cheip-shell`), USB
networking (`n9-usb0`, SSH on 192.168.42.1) and `n9-boot-ok`, which tells the
startup script that the desktop was reached. Without TI's driver
(`/usr/lib/arm-linux-gnueabihf/dri/pvr_dri.so`) it draws on the CPU. The driver
is not in the image: its licence lets it be passed on only unmodified, for TI
chips, with the licence text.

Both images have the test passwords `root`/`n9` and `user`/`n9`, with root login
over SSH. Change them before the phone joins a Wi-Fi network.

### Trying an image on a phone that already runs Cheip OS

Nothing is erased or flashed, and the next start is the installed system again.

1. Unpack the image into the installed system, say `/linux/new.ext4`, and write
   `/linux/new.ext4` into `/var/lib/n9/try-image`.
2. RAM-boot the `zImage-dtb` that came **with that image** (its modules fit no
   other kernel): `0xFFFF -m kernel:zImage-dtb -l -b`.

With MeeGo still on the phone: copy the image, with its name unchanged, to
`MyDocs/linux/` and RAM-boot the same way.

## Building the packages (with `pmbootstrap`)

```sh
pmbootstrap init                    # device nokia-n9 appears after build.sh
sh scripts/pmaports-cheip.sh        # cheip-shell and the UI
sh devices/nokia-n9/build.sh        # kernel, device and settings packages
```

CI builds the same packages (`build-packages` in `build-nokia-n9-pmos.yml`,
artifact `nokia-n9-pmos-packages`); all three build.
`linux-nokia-n9` installs `/boot/zImage-dtb`, the file for NOLO, next to the
usual `/boot/vmlinuz` and device tree.

## Handover: what is next

Updated 2026-12-20. Steps 1 to 4 are the list this port started with.

1. **`linux-nokia-n9` package**: written, see above. Rebasing the patch onto
   `linux-postmarketos-omap` 7.1.5 is not started.
2. **`maxtouch.cfg`**: the owner decides whether the images may carry it. The
   file in use is byte for byte the one postmarketOS already publishes from its
   old N9 port (pmaports, `device/archived/linux-nokia-n9/RM-696_Pyrenees_SMD_V1_6.raw`),
   under no stated licence. It would go into the initramfs as
   `/lib/firmware/maxtouch.cfg` (`kernel/make-initramfs.sh`).
3. **GPU**: kernel driver in the kernel build; Debian image ready for TI's
   user-space driver. To decide: ship it with its licence, or fetch it on the
   phone. The speed-ups for the SGX530 (`femtovg` and `winit` patches,
   pre-scaled wallpaper, cached layers) are in `Pathansan/nokia-n9-linux`,
   branch `cheip-n9`, and not in this shell yet.
4. **RAM-boot test of both images**: needs the phone. To look at: does X find
   the panel (`journalctl -u cheip-xorg`), does the shell come up
   (`journalctl -u cheip-shell`), is `/var/lib/n9/boot-tries` gone after a
   minute, SSH on 192.168.42.1, touch, sound.

Missing from both images, known to work in `nokia-n9-linux`:

- `n9-charged`: without it the phone does **not charge**, even on USB.
- Wi-Fi setup: no NetworkManager in the Debian image, so Settings > Wi-Fi is empty.
- The fix for "no sound card" (idle SPI buses hold the DMA channels).
