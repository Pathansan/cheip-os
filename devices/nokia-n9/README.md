# Nokia N9 (`nokia-n9` / RM-696)

Hardware-verified bring-up port for running **Cheip OS** on the **Nokia N9**
(`TI OMAP3630/DM3730 ES1.2`, `armv7`, **1 GB RAM**, 14.8 GiB eMMC on
`/dev/mmcblk1`, 480×854 AMOLED DSI command-mode panel `nokia,pyrenees`,
PowerVR SGX530).

> **Note:** On this device, Cheip OS is already booting standalone from
> permanently flashed `mtd2` (**Linux 6.6.164/6.6.165**) with Debian 12 +
> X11/OpenGL ES 2 on the SGX530 GPU (using `pvrsgx` + patched `femtovg`).
> This folder collects the upstream-facing port metadata and verified
> kernel patch **without any vendor blobs, backups, or tokens**.

## Critical Safety Rules (`RM-696`)

- **NEVER enable NOLO R&D mode (`0xFFFF -R 1`) or watchdog-disable flags**
  (`no-omap-wd`, `no-ext-wd`, `no-lifeguard-reset`). Keep `R&D mode: disabled`
  (`-R 0`).
- **Use RAM-boot for kernel testing** (`0xFFFF -m kernel:zImage-dtb -l -b`
  with **no custom cmdline**, **no separate initfs**, and OMAP3-only GZIP
  kernel).
- **Permanent kernel flashing:** `0xFFFF` cannot flash the N9 kernel
  partition (`NOLO_FLASH_IMAGE` fails). Use Nokia's `flasher 3.12.1` with
  the extracted `ape-algo` (`--flash-only=kernel`).
- **Watchdogs:** keep `omap_wdt.early_enable=1 omap_wdt.timer_margin=30` in
  `CONFIG_CMDLINE` with `CONFIG_WATCHDOG_HANDLE_BOOT_ENABLED=y` and
  `RuntimeWatchdogSec=off` in systemd. Never open and close `/dev/watchdog*`
  without magic-close `V`.

## Verified Hardware Facts (`RM-696`)

| Subsystem | Status | Verified detail |
|---|---|---|
| Display | Working | `nokia,pyrenees` 480×854 AMOLED DSI command-mode (`panel-dsi-cm`, `omapdrm`) |
| Touchscreen | Working | `atmel_mxt_ts` at `1-004b` with `maxtouch.cfg` (`X479Y853`) |
| Wi-Fi | Working | **SDIO on `&mmc3`** (NOT `&mcspi4` — only the N950 uses SPI), `ti1273.bin` |
| GPU | Working | PowerVR SGX530 (`pvrsgx` / Xorg GLES2, ~58 fps `es2gears`) |
| Audio | Working | `0x19` (`tlv320dac33`), `0x60` (`tpa6130a2`), `sound/soc/ti/n950.c` |
| Battery / Charging | Working | `0x55` (`bq27521` fuel gauge), `0x6b` (`bq24156` USB charger) |
| USB Gadget | Working | `g_ether` (`0525:a4a2`), static `192.168.42.1/24` on `usb0` |
| eMMC | Working | `/dev/mmcblk1` (`p1` VFAT `MyDocs`, `p2` rootfs, `p3` `/home`) |
| Backlight / AOD | Working | Brightness control + always-on display (double-tap wake) |
| Watchdogs | Working | `omap_wdt` + `twl4030_wdt` (`WDOG_HW_RUNNING` auto-ping, stable 45+ min) |
| Proximity (`apds990x`) | Detected | Present at `0x39` on `&i2c2`; driver/DT wiring not yet enabled |
| Modem / BT / Camera / Suspend | Missing | Not yet brought up |

## Files in this folder

- `device.json` — Cheip OS device metadata and verified `works` / `missing` lists.
- `deviceinfo` — `armv7` / `omap3-n9` / 480×854 device info.
- `APKBUILD` + `files/shell.env` — `cheip-device-nokia-n9` package setting
  `SLINT_BACKEND=linuxkms-software` as a safe KMS fallback when `pvrsgx`/X11
  is not active (prevents Lumia MSM8226 MDP register writes).
- `kernel/nokia-n9.config` — sensor delta config over `linux-postmarketos-omap` (7.1.5).
- `kernel/0001-ARM-omap3-n9-display-touch-wifi-audio-power.patch` — the
  hardware-verified **Linux 6.6** kernel patch covering `omap3-n9.dts`,
  `omap3-n950-n9.dtsi`, `omap36xx.dtsi`, `panel-dsi-cm.c`, `dispc.c`,
  `omap_drv.c`, `bq27xxx_battery.c`, `twl4030_wdt.c`, `tlv320dac33.c`,
  `sound/soc/ti/n950.c`, and `mm/vmalloc.c`.
