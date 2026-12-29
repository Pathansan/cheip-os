# Xiaomi Redmi 4A (`xiaomi-rolex`)

Snapdragon 425 (MSM8917), 2 GB RAM, Adreno 308, 720×1280 panel. 64-bit
(aarch64). It uses the generic postmarketOS port `qcom-msm89x7`
(`linux-postmarketos-qcom-msm89x7`), started by
[lk2nd](https://github.com/msm8916-mainline/lk2nd) from the boot
partition. Cheip OS lives on `userdata`.

Status: `port`. It boots to the Cheip OS shell; touch and Bluetooth work.
Wi-Fi works on a kernel with two wcn36xx settings changed, which the
kernel package does not have yet (see below).

## Install

Cheip OS replaces MIUI: everything on the phone is erased. Back up first.
Write only to `boot` and `userdata`: never to `aboot`, `sbl1`, `rpm`,
`tz` or `modem`, which can brick the phone. Steps for the installer are in
[`install.json`](install.json). By hand:

1. Unlock the bootloader with Mi Unlock.
2. Get `lk2nd.img` for msm8952 (it covers MSM8917) from the lk2nd releases.
3. Start fastboot: with the phone off, hold Volume Down + Power.
4. Write lk2nd, start its fastboot, write Cheip OS:

   ```
   fastboot flash boot lk2nd.img
   fastboot reboot                    # hold Volume Down: the lk2nd menu
   fastboot flash userdata xiaomi-rolex.img
   fastboot reboot
   ```

Charge the battery to at least 50% before installing: the charger
drivers only load 30 seconds after the first boot.

Back to MIUI: flash a stock MIUI fastboot ROM with Mi Flash.

## What's here

- [`device.json`](device.json): status and what works.
- [`pkg/`](pkg): the `cheip-device-xiaomi-rolex` package, installed next to
  `postmarketos-ui-cheip`:
  - `rolex-touch-dtb`: fixes the touchscreen in the device tree. The rolex
    DTB enables two touch controllers on `i2c@78b7000`, FocalTech at
    `0x38` and Goodix at `0x5d`, and both ask for GPIO 64 (reset). The
    second one fails with `pin GPIO_64 already requested` and touch is
    dead. The script turns FocalTech on as `edt,edt-ft5306` with its
    supplies (L10, L5) and turns Goodix off. The Goodix node's compatible
    is renamed too: lk2nd turns on the node that matches the panel's
    `touchscreen-compatible`, which is `goodix,gt911` for every rolex panel
    in the lk2nd releases, and that put both controllers back on GPIO 64.
    With the rename the plain lk2nd release works, no rebuilt lk2nd needed
    (tested: with the lk2nd release the running tree keeps the Goodix node
    renamed and disabled, only the FocalTech one probes, touch works). Its pinctrl state is left as
    it is: the driver probes with gpio64 in it, no "already requested". It runs at
    install and from a trigger after every kernel update (`/boot`,
    `/usr/share/dtbs`). Running it twice changes nothing; a DTB that does
    not recompile is never replaced.
  - `rolex-charger-dtb`: adds the SMB358 charger (`charger@57`) and the
    CW2015 fuel gauge (`battery@62`, with the Sunwoda battery profile of
    the Xiaomi kernel) on `i2c@7af5000`, a battery node
    (4.35 V, 1.3 A, 3030 mAh), the pinctrl states (GPIO 61, and GPIO 18/19
    when the bus has none) and keeps l17 and l5 on (they feed the gauge).
    Input limit 1.5 A in both nibbles of register 01h (see Status). Runs
    with `rolex-touch-dtb`, same rules.
  - `rolex-leds-dtb`: adds the flashlight (SGM3780 on GPIO 93 enable and
    GPIO 90 flash, mainline `sgm3140` driver, LED `white:flash`) and the
    RGB notification LED (AW2013 at 0x45 on `i2c@78b6000`, supplies l10
    and l5, `red/green/blue:status`; red follows charging, green a full
    battery). Same rules as the scripts above.
  - `rolex-charge-led` (run by udev, `90-rolex-charge-led.rules`): the
    notification LED while charging as on MIUI, red below 90 %, green from
    90 % or full, off on battery. The kernel triggers had no threshold
    (green only at 100 %). It runs on the gauge's and the charger's change
    events, nothing polls.
  - `rolex-camera-dtb`: sets the front camera's `rotation` to 270 (the
    generic tree says 90, which showed the picture upside down). Same
    rules as the scripts above; it uses `fdtput` from dtc.
  - the `firmware-qcom-adreno-a300` dependency: postmarketOS's package of
    the Adreno a3xx microcode from linux-firmware (`a300_pm4.fw`,
    `a300_pfp.fw` in `/usr/lib/firmware/qcom`), which the Adreno 308 uses.
    Without it the msm driver cannot start the GPU and the shell renders on
    the CPU; `linux-firmware-qcom` is 210 MB for these two files.
  - `rolex-charger-load` with `/etc/init.d/rolex-charger` and a modprobe
    blacklist: the charger drivers load 30 seconds after boot, not with
    udev at boot (that once ended in a boot loop). If the phone restarts
    while loading, the next boots skip them
    (`/var/lib/cheip/rolex-charger-try`).
  - `shell.env`: the panel is on the msm DRM driver, so the plain
    `linuxkms-*` backends: Skia OpenGL when the shell was built with Skia,
    else FemtoVG (also after one GPU failure, or with `femtovg` in
    `/var/lib/cheip/renderer`), the CPU after two; scale factor 2 (360
    points wide).
  - `rolex-audio.start` (`/etc/local.d`): enables the UCM profile at boot
    and follows the headphone jack (see Status).
  - `rolex-asound.conf` (`/etc/alsa/conf.d/50-rolex.conf`): what apps play
    goes to the card as 16 bit (see Status).
  - `rolex-touchkeys` with `/etc/init.d/rolex-touchkeys`: the three
    capacitive keys below the screen as Recents, Home and Back (see
    Status).

## Status

Works: display, touch (FT5306-class panel), USB network, Bluetooth
(pairing, audio; sending files needs a shell feature, see below),
speaker and headphones, auto-rotate, charging and battery level,
flashlight, notification LED, vibration, front camera, GPU rendering,
suspend, the capacitive keys.

Keys: the FocalTech firmware reports a touch on one of the three keys
below the screen as a contact at y 2000 (the screen ends at 1279), x 120
for recent apps on the left, 360 for home, 600 for back on the right; the
mainline driver passes them on as plain touches. `rolex-touchkeys` reads
the touchscreen (found by its driver, `edt_ft5x06`) and sends KEY_MENU,
KEY_HOME and KEY_BACK from a uinput device, "rolex touch keys", which the
shell reads as Recents, Home and Back. A key counts when the finger lifts:
a finger that goes from a key up onto the screen is a swipe, one that came
down onto the keys is no key, and nothing is sent while the screen is off
(Home would wake the phone in a pocket). The service starts before
`cheip-shell`, which looks for key devices once, and waits until the
device is there. The shell also takes each key as a touch on the bottom
row of the screen (it keeps a touch past the edge inside the window): with
3-button navigation that row holds the on-screen buttons (back on the
left, recent apps on the right), so use gesture navigation. A navigation
mode with nothing on the screen, for phones with such keys, is a shell
change for its own pull request. Tested on the phone: the three keys, with
gesture navigation.

Suspend: Cheip's automatic sleep calls `cheip-sleep` from the device
package when the screen is off. It refuses for the first 3 minutes after
boot (right after boot, sleeping made the power button slow and the phone
hard to wake), while plugged in, while sound plays, with the flashlight on,
during apk, with an SSH session open or a modem in use. It sleeps for at
most 30 minutes at a time (mail and messages are fetched at each wake) and binds the touch driver again after waking
(the FT5306 does not answer otherwise). The shell turns the screen off with
the backlight's `bl_power` only, and waking from its alarm the
display driver lit the backlight again on a blank panel; the helper puts
`bl_power` back as it was after an alarm wake. Tested: it waited out the first 3
minutes, slept, woke on the power button with touch working; suspend held
all night on the porter's earlier builds. Log: `/var/log/cheip-sleep.log`.

Front camera (OV5675): libcamera's soft ISP debayers its raw frames on the
GPU (2592x1944 at about 30 fps with `cam`), the Camera app previews, takes
photos and records video. The device package pulls in `libcamera`,
`libcamera-gstreamer` and `libcamera-ipa`, and `rolex-camera-dtb` sets the
sensor's `rotation` to 270: with the 90 of the generic tree the picture was
upside down. On this phone the app is slow to open and the preview is not
smooth, the GPU does both the debayering and the shell.

GPU (Adreno 308): with the firmware above both files load when the shell
opens the GPU and the GPU clock goes up to 598 MHz. With FemtoVG (the
renderer of Cheip's aarch64 shells today) scrolling stays at about 30 fps:
a frame takes 29.4 ms, 20.9 ms of it waiting for the GPU. A shell built
with Skia (the `device-skia` feature, as on the Lumia; tested in the
porter's builds) scrolls at 60 fps: 15.9 ms per frame, 7.7 ms waiting, the
same CPU time. Both measured on the phone with frame statistics added to
the plain femtovg and skia renderers. `shell.env` picks Skia when the
shell has it.

Auto-rotate: the accelerometer is `qcom-smgr-accel` behind the DSP (with
`qcom-smgr-prox`, `-gyro` and `-mag`). It only has an IIO buffer, no
`in_accel_*_raw`, so the shell reads it through `iio-sensor-proxy`, which
the device package pulls in and enables at boot. Upright, left and right
come out right without a mount matrix.

Audio: the device package enables the UCM profile at boot
(`/etc/local.d/rolex-audio.start`: HiFi with Speaker and Headphones) and
switches between speaker and headphones with the jack. Without it nothing
plays ("no backend DAIs enabled for MultiMedia1"), and headphones get only
the right channel. The speaker is an AW8738 amplifier fed from HPHR (RX2).
The card also says it takes 24 bit (S24_LE) and seems to play it, but
nothing is heard. ALSA picks that for apps that hand over floating point
samples, so `rolex-asound.conf` sends everything as 16 bit.
Cheip's volume slider is tuned for the Lumia (speaker on RX3), so here it
moves RX1/RX2 only up to -4 dB and the speaker stays quieter than it can
be. Tested on the phone: 0 dB on RX2 is loud and clean, +10 dB already
distorts; headphones are comfortable up to +15 dB. A shell change with
these limits (0 dB speaker, +15 dB headphones, chosen by the jack) works
in the porter's builds and comes in its own pull request.

Charging and battery: the rolex charger is an external SMB358
(I2C 0x57 on `i2c@7af5000`, IRQ GPIO 61) with a CW2015 fuel gauge
(0x62), not the PMIC charger. `rolex-charger-dtb` adds both, and no
kernel change is needed. Tested: status Charging and Discharging follow
plug and unplug, about 1% every 1.6 minutes with a 1.5 A charger, red LED
while charging. Two details matter:

- `summit,mains-current-limit-microamp` on the charger: the SMB358 has
  one input and takes its input current limit from the upper nibble of
  register 01h, which the driver only writes from that property. With
  only the USB limit set it stays at 500 mA (register 01h = 0x14,
  3Fh = 0x11, about 1% every 6 minutes; with it 0x44 and 0x14);
- `power-supplies` from the gauge to the charger: without it
  `power_supply_am_i_supplied()` returns -19 and the gauge always reports
  Discharging. The link only works with the "mains" supply left off
  (no `summit,enable-mains-charging`); with two supplies from one node it
  crashed.

The package uses a 4.35 V float (tested with 4.4 V), so a replacement
battery that is not 4.4 V rated is not overcharged.

Battery profile: the Xiaomi kernel has two CW2015 profiles, "xinwangda"
(Sunwoda pack) and "feimaotui" (Scud pack), and picks one by the
battery's ID. The package uses Sunwoda for every phone. It only shapes
the percentage, not charging (the SMB358 limits stay the same), but on a
Scud or an aftermarket battery the level may be off. Tested only on an
aftermarket battery so far.

The device tree nodes for the charger, the gauge, the flashlight and the
LED are reported for the kernel package too:
[nura/pmaports#5134](https://gitlab.nura.eco/nura/pmaports/-/work_items/5134).

Missing:

- **Wi-Fi with the stock kernel** (wcn36xx, WCN3620, firmware
  `CNSS-PR-4-0-412-128484-1`). The phone associates and gets an address,
  but most incoming unicast packets are lost: 60–100% ping loss, DNS
  fails often, TCP connections stall. `dmesg` repeats
  `wcn36xx: ERROR SMD_EVENT (312) not supported` while connected.

  **Fix found:** the same two settings that fix the WCN3610 (the
  "wifi: wcn36xx: Add support for WCN3610" series on linux-wireless),
  in `wcn36xx_cfg_vals` (`drivers/net/wireless/ath/wcn36xx/smd.c`):

  ```
  WCN36XX_CFG_VAL(ENABLE_DYNAMIC_RA_START_RATE, 0),   /* was 133 */
  WCN36XX_CFG_VAL(BTC_EXECUTION_MODE, 2),             /* PTA only */
  ```

  On kernel 7.1.3 rebuilt with them: 0% loss (30/30 to 1.1.1.1 and
  8.8.8.8, 40/40 with Bluetooth off), the rolex NV file not needed. While
  Bluetooth is busy a few percent are lost (the radios share the antenna).
  `linux-postmarketos-qcom-msm89x7` does not have the change yet:
  reported in [nura/pmaports#5127](https://gitlab.nura.eco/nura/pmaports/-/work_items/5127).
  Cheip OS images use the packaged kernel, so Wi-Fi stays on this list
  until the kernel package has it.

  Ruled out before the fix: access points (two, and an open network),
  power save, MAC randomization, background scans, the chip in the DTB
  (`qcom,wcn3620`), the NV file, the kernel version (7.1.3 and 6.17.8) and
  the wcnss firmware (identical to `firmware-xiaomi-rolex`).
- **Touch panel variants**: the rolex device tree has two touch
  controllers, FocalTech (0x38) and Goodix (0x5d), so some Redmi 4A units
  probably ship with a Goodix panel. `rolex-touch-dtb` keeps FocalTech and
  disables Goodix: tested on a FocalTech unit only. On a Goodix unit touch
  would not work; keeping both nodes and only taking gpio64 out of their
  pinctrl states should let the right one probe, but nobody could test it
  yet.
- Not tested yet: microphone, the other sensors.
- **Bluetooth file transfer**: the radio side works (OBEX Object Push,
  both ways, tested with obexd on the porter's builds), but Cheip OS has no
  send or receive in its apps yet; that is a shell change for its own pull
  request, not part of this device.
- **Rear camera**: not in the device tree yet (the second CCI bus is
  empty) and its 13 MP sensor has no mainline driver, so only the front
  camera works.
- Modem (mobile data, calls, SMS): cannot be tested on the porter's unit,
  its radio hardware is broken. Neither in "works" nor in "missing".

## Notes for the image build

lk2nd starts the kernel through extlinux from the boot partition inside
the image, so `pmbootstrap export` gives the `qcom-msm89x7.img` image but no
`boot.img`. The port image workflow copies `boot.img` for every device;
for rolex that step has to be skipped, and lk2nd comes from the lk2nd
releases (a shared-system change, in its own pull request).
