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
| Audio | Working | `0x19` (`tlv320dac33`), `0x60` (`tpa6130a2`), `sound/soc/ti/n950.c` + `ucm2/` |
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
- `APKBUILD` — `cheip-device-nokia-n9` package installing:
  - `files/shell.env` (`SLINT_BACKEND=linuxkms-software`, safe KMS fallback)
  - `files/91-n9-backlight.rules` & `files/92-n9-torch.rules` (group `video`)
  - `files/modules-load-nokia-n9.conf` & `files/modprobe-nokia-n9.conf`
    (blacklists bogus `twl4030_charger`, `omap_hdq`, `bq27xxx_battery_hdq`)
  - `files/10-unmanaged-usb0.conf` (keeps NetworkManager off `usb0`)
  - `ucm2/` (`N950.conf`, `HiFi.conf`, `VoiceCall.conf`)
- `pmaports/device-nokia-n9/` — postmarketOS/Nura `devicepkg` scaffold
  (`APKBUILD`, `deviceinfo`) ready to drop into `pmaports/device/testing/`.
- `kernel/nokia-n9.config` — verified Linux 6.6 config delta (`CONFIG_CMDLINE`,
  watchdogs, `omapdrm`, `panel-dsi-cm`, `atmel_mxt_ts`, `wlcore_sdio`,
  `tlv320dac33`, `tpa6130a2`, `bq27xxx`, sensors).
- `kernel/0001-ARM-omap3-n9-display-touch-wifi-audio-power.patch` — verified
  Linux 6.6 kernel patch covering `omap3-n9.dts`, `omap3-n950-n9.dtsi`,
  `omap36xx.dtsi`, `panel-dsi-cm.c`, `dispc.c`, `omap_drv.c`,
  `bq27xxx_battery.c`, `twl4030_wdt.c`, `tlv320dac33.c`,
  `sound/soc/ti/n950.c`, and `mm/vmalloc.c`.

## Building postmarketOS / Nura Cheip OS (with `pmbootstrap`)

On a Linux build host (or container with `pmbootstrap`):

1. Copy `pmaports/device-nokia-n9/` into your `pmaports/device/testing/` tree.
2. Package the verified kernel (`linux-6.6.y` +
   `kernel/0001-ARM-omap3-n9-display-touch-wifi-audio-power.patch` +
   `kernel/nokia-n9.config`), or rebase the patch onto
   `linux-postmarketos-omap` (7.1.5) from Nura/postmarketOS `nokia-n900`.
3. Add Cheip OS packages to `pmaports`:
   ```sh
   sh scripts/pmaports-cheip.sh
   ```
4. Build the `armv7` rootfs image:
   ```sh
   pmbootstrap init       # select nokia-n9, ui: cheip
   pmbootstrap install --no-fde
   ```
5. Test non-destructively via NOLO RAM-boot first (`0xFFFF -m kernel:zImage-dtb -l -b`).
   Only flash `mtd2` with Nokia `flasher 3.12.1` after RAM-boot is verified.

## Still to do for a full postmarketOS Cheip OS daily driver

1. Port/build `kernel/0001-...patch` inside a `pmaports` `linux-nokia-n9`
   package (or rebase onto `linux-postmarketos-omap` 7.1.5).
2. Bundle `maxtouch.cfg` (non-redistributable/device-extracted) in the
   initramfs via `pmbootstrap` / device firmware package.
3. Package `pvrsgx` / OpenGL ES 2 for Alpine/postmarketOS (or verify
   `linuxkms-software` performance on `cheip-shell`).
4. Build & RAM-boot test the `postmarketos-ui-cheip` `armv7` rootfs.
