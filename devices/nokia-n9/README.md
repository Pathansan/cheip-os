# Nokia N9 (`nokia-n9` / RM-696)

Early bring-up port scaffold for running **Cheip OS** on the **Nokia N9**
(`TI OMAP3630`, `armv7`, **1 GB RAM**, 16/64 GB eMMC, 480×854 AMOLED,
PowerVR SGX530).

> **Status:** Untested on physical hardware (`status: "port"`, `works: []`).
> Everything that can be prepared from upstream Linux and Nura/postmarketOS
> sources is included here; real hardware verification and the remaining
> N9-only DTS nodes require a physical Nokia N9 over USB.

## Why Nura/postmarketOS `nokia-n900` is used as reference

The N900 (`OMAP3430`, 256 MB RAM) has an active Nura/postmarketOS v26.12
port sharing the **`linux-postmarketos-omap` (7.1.5)** kernel family and
PowerVR **SGX530** GPU. You **cannot** flash `nokia-n900` images onto an N9,
but almost every driver the N9 needs is already built in
`config-postmarketos-omap.armv7`.

## What's included in this folder

- `device.json` — Cheip OS device metadata and honest `works` / `missing` lists.
- `deviceinfo` — `armv7` / `omap3-n9` / 480×854 reference derived from `nokia-n900`.
- `APKBUILD` + `files/shell.env` — `cheip-device-nokia-n9` package setting
  `SLINT_BACKEND=linuxkms-software` (avoids Lumia MSM8226 MDP register writes
  and the lack of a FOSS mainline SGX530 Mesa 3D driver).
- `kernel/nokia-n9.config` — delta config fragment adding `CONFIG_SENSORS_LIS3_I2C=m`
  and `CONFIG_AK8975=m` for sensors already present in `omap3-n9.dts`.
- `kernel/0001-ARM-dts-omap3-n9-enable-wl1271-wifi-on-mcspi4.patch` — copied
  verbatim from upstream `omap3-n950.dts` (reuses `vwlan_fixed`, `vctcxo`,
  and `wlan_pins` already in `omap3-n950-n9.dtsi`). Verified to apply cleanly
  with `git apply` against mainline `omap3-n9.dts`.
- `kernel/0002-ARM-dts-omap3-n9-enable-twl4030-audio-vibra.patch` — enables
  `twl_audio` / vibra from upstream `omap3-n950.dts`. Verified to apply cleanly
  after `0001`.

## Gap analysis: upstream `omap3-n9.dts` + `linux-postmarketos-omap` (7.1.5)

### Already in mainline `omap3-n9.dts` / `omap3-n950-n9.dtsi`
| Subsystem | Upstream DTS node | Driver in `config-postmarketos-omap.armv7` |
|---|---|---|
| RAM | `1 GB` (`0x80000000`, `0x40000000`) | Yes |
| OneNAND | `ti,omap2-onenand` (`bootloader`, `config`, `kernel`, `log`, `var`, `moslo`) | `CONFIG_MTD_ONENAND_OMAP2=y` |
| eMMC | `mmc2` (`vemmc`) | `CONFIG_MMC_OMAP_HS=y` |
| USB OTG | `usb_otg_hs` (`usb2_phy`) | `CONFIG_USB_MUSB_OMAP2PLUS=y`, `CONFIG_TWL4030_USB=y` |
| PMIC & keys | `ti,twl5031`, `twl_keypad` (Volume Up/Down) | `CONFIG_TWL4030_CORE=y`, `CONFIG_KEYBOARD_TWL4030=m` |
| Accelerometer | `st,lis3lv02d` | Added in `kernel/nokia-n9.config` (`CONFIG_SENSORS_LIS3_I2C=m`) |
| Magnetometer | `asahi-kasei,ak8975` | Added in `kernel/nokia-n9.config` (`CONFIG_AK8975=m`) |
| Camera & flash | `nokia,smia`, `ams,as3645a` | `CONFIG_VIDEO_OMAP3=m` |
| Modem (HSI) | `nokia,n9-modem` | `CONFIG_OMAP_SSI=m`, `CONFIG_CMT_SPEECH=m` |
| Bluetooth | `ti,wl1271-bluetooth-nokia` | Verify driver/firmware |

### Still missing (needs physical N9 / Harmattan dump — NOT guessed here)
These were intentionally **not** fabricated as patches because exact RM-696
GPIOs, regulators, and panel timings must be verified from the Harmattan
GPL board data (`board-rm680`/`board-rx71`) or live hardware:

1. **Display (DSI command-mode AMOLED, 480×854, `pyrenees`):** note that
   upstream `omap3-n950.dts` uses `nokia,himalaya` (480×864 TFT), and mainline
   `drivers/gpu/drm/panel/panel-dsi-cm.c` only matches `tpo,taal`,
   `nokia,himalaya`, and `motorola,droid4-panel`. N9 AMOLED needs its real
   panel compatible/init sequence + verified reset/TE GPIOs.
2. **Touchscreen (`atmel_mxt_ts`):** `CONFIG_TOUCHSCREEN_ATMEL_MXT=m` is
   already enabled; needs I2C bus/address, IRQ GPIO, and reset GPIO.
3. **Battery & charging (`bq27xxx` / `bq2415x`):** both drivers are already
   enabled; needs I2C nodes and board parameters.
4. **Audio codec routing:** `twl_audio` is enabled by patch `0002`; ALSA UCM
   files and codec routing are still needed.
5. **GPU (PowerVR SGX530):** no FOSS mainline Mesa 3D driver. Initial Cheip OS
   UI uses `SLINT_BACKEND=linuxkms-software`; investigate `pvrports` /
   `openpvrsgx` separately after display works.

## Bring-up checklist (with a physical Nokia N9)

1. Install `pmbootstrap` on a Linux host (`armv7`).
2. Collect stock Harmattan kernel config, board data, mixer paths, and
   firmware list into `../nokia-n9-dump/` (never commit vendor blobs).
3. Boot Nura/postmarketOS `console` using `linux-postmarketos-omap` +
   `omap3-n9.dtb` and confirm USB SSH (`ssh user@172.16.42.1`).
4. Verify `0001` (Wi-Fi on `mcspi4`) and `0002` (`twl_audio`), one patch per boot.
5. Add `0003` (display/AMOLED), `0004` (touch), and `0005` (battery/charging)
   using verified RM-696 GPIOs and timings.
6. Build Cheip OS with `sh scripts/pmaports-cheip.sh` and test `cheip-shell`
   with `linuxkms-software`.
