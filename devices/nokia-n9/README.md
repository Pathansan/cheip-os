# Nokia N9 (`nokia-n9` / RM-696) — postmarketOS / Alpine Cheip OS Port

**Standalone, single-OS Cheip OS running live on RM-696!**
Alpine `edge` `armv7` (`musl`, postmarketOS/Nura base) + direct-KMS
`cheip-shell` (`Cortex-A8`, `+neon,+vfp3,-vfp4`, `SLINT_BACKEND=linuxkms-software`)
is installed as the **only OS** on `/dev/mmcblk1p1` (label **`cheip`**):
- **Storage:** `449 MB` used / `14.5 GB` (`14.0 GB` free — `3%`)
- **RAM:** `~45 MB` used / `998 MB` (`899 MB` available) + `512 MB` `lz4` `zram0`
- **CPU:** locked to `performance @ 800 MHz`
- **Kernel:** `Linux 6.6.164-n9a-dirty` on `mtd2` (CI also builds `6.6.166-dirty`
  with `openpvrsgx` `GPL-2.0 OR MIT`)

## Verified Hardware Facts (`RM-696`)

| Subsystem | Status | Verified detail |
|---|---|---|
| Display | Working | `nokia,pyrenees` 480×854 AMOLED DSI command-mode (`panel-dsi-cm`, `omapdrm`, direct KMS) |
| Touchscreen | Working | `atmel_mxt_ts` at `1-004b` (`X479Y853`, requires `/run/udev` for `libinput`) |
| Wi-Fi | Working | **SDIO on `&mmc3`** (NOT `&mcspi4`), `wl12xx` / `wlcore_sdio`, `power_save off` |
| UI (Direct KMS) | Working | `cheip-shell` (`linuxkms-software`, `480x854`, `wayland-1`, ~45 MB RAM; much smoother than Xorg + `pvrsrvkm` FBO stalls) |
| Audio | Working | `0x19` (`tlv320dac33`), `0x60` (`tpa6130a2`), ALSA card `N950` + `ucm2/` |
| Battery / Charging | Working | `0x55` (`bq27521`, 99% / 4.211V / +120mA), `0x6b` (`bq24156`) + mandatory **`n9-charged`** |
| USB Gadget | Working | `g_ether` (`0525:a4a2`), `n9-usbnet` at `192.168.42.1/24` before `sshd` |
| eMMC / zram | Working | `/dev/mmcblk1p1` (label `cheip`, 14.0 GB free) + `512 MB` `lz4` `zram0` |
| Watchdogs | Working | `omap_wdt` (`initial timeout 30s`) + `twl4030_wdt` (`cfg before=0x1c after_stop=0x1c`) |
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
