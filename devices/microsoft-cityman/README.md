# Lumia 950 XL (`microsoft-cityman`)

Status: **starts on a real phone** (RM-1085, 25 December 2026): screen,
touch, Wi-Fi, USB, brightness, sensors, battery, charging and the GPU work,
the loudspeaker plays, the cameras take pictures and films, mobile data works
and the phone sleeps deeply. The first real call rang; talking was not tried yet.

Since 28 December 2026 it runs Linux 7.3 with the MSM8994 work of
[giannoccarol/linux](https://github.com/giannoccarol/linux) (branch
`lineage-24-cityman`, the LineageOS port for this phone), plus the patches in
`kernel73/`; `linux-microsoft-cityman/` makes the package of it for the image. The
table names the patches of the kernel before it (6.16, `kernel/`), where the part
has not changed.

Snapdragon 810 (MSM8994, 4x Cortex-A53 and 4x Cortex-A57), 3 GB of RAM,
32 GB eMMC, microSD, 5.7" AMOLED, aarch64. Cheip OS goes on the microSD card
and Windows 10 Mobile stays on the phone.

## How it starts

```
Qualcomm UEFI -> Windows Boot Manager -> BootShim.efi (32-bit)
  -> UEFI.elf (Lumia950XLPkg, arm64 UEFI) -> systemd-boot on the microSD
  -> mainline kernel + device tree -> Cheip OS
```

- [Lumia950XLPkg](https://github.com/WOA-Project/Lumia950XLPkg) is the arm64
  firmware of the Windows on ARM project. It turns on the screen, the eMMC,
  the microSD and the PCIe port of the Wi-Fi.
- [BootShim](https://github.com/Mainline4Lumia/boot-shim/tree/msm8994-pcie)
  starts it from the Windows Boot Manager.
- No lk2nd: the phone starts a normal EFI system.

## What to expect

| Part | State | From |
|---|---|---|
| Screen | real display driver at 1440x2560; brightness | `kernel73/`, `display-handover.patch` |
| GPU (Adreno 430) | OpenGL ES with Mesa's freedreno; the shell and the pictures of apps go through it (web page scrolling 36 to 43 pictures a second, 12 before) | giannoccarol/linux |
| Android apps (Waydroid) | start, with touch and internet, drawn by the GPU in its own tile memory: F-Droid scrolls at 44 to 56 pictures a second (the home screen at 60), shown at the screen's exact size | `pkg/device-android`, giannoccarol/linux |
| Microphones, earpiece | work, checked with tones. Four digital microphones; apps get the one at the bottom, two may listen at once. Headphones and headset microphone are wired up but not tried | `kernel/0126`, `kernel/0127`, `pkg/60-cityman.conf` |
| Loudspeaker | works, heard by the owner of the phone. Needs the DSP firmware, copied from the phone's own Windows | `kernel/0113`, `kernel/0117`, `kernel/0122` |
| Cameras | front 5 MP, rear 20 MP, through the image processor of the chip; video 960x1280 at 15 to 30 a second with sound, coded by the video chip. The focus motor of the rear camera is driven; focus and colours have not been checked in daylight | giannoccarol/linux, `libcamera/`, `kernel73/video-encoder-buffers.patch` |
| Modem | registers by itself with a SIM; 4G data works. An incoming call rings; talking, calling out and text messages are not tried yet | `kernel73/modem-windows-firmware.patch`, `pkg/cityman-modem.start` |
| Start | a device whose driver got lost in the start is found and started again (`cityman-devices`); a stuck device search no longer holds the start up for two minutes | `pkg/cityman-devices.initd` |
| Random numbers | from the chip, ready after 3 seconds | `kernel/0115` |
| Flashlight | the white light at the back, from the button in the shell; checked with the rear camera | `kernel/0124` |
| Vibration | works, in three strengths (measured with the motion sensor) | `kernel/0121` |
| GPS | the receiver in the modem runs, with time and satellite predictions loaded, and reports every second. Indoors it heard no satellite; not tried outside yet, so whether its antenna path works is open | `pkg/cheip-location` |
| Battery use | about 4 mA asleep, 140 to 200 mA awake with the screen off, 350 to 500 mA with it on and nothing moving (measured on the battery) | `cpuidle-msm8994` of giannoccarol/linux, `pkg/cheip-sleep` |
| Brightness | works, by the color stage of the display controller; with the screen off the panel sleeps | `kernel/0107`, `kernel/0120` |
| Touch | works. Double tap to wake: Settings > Display & touch. 6.16: with the DMA of its bus off (the DMA controller fails with error -22) | `kernel/0104` |
| eMMC, microSD | work | mainline |
| Power key | works | mainline |
| Volume down key | works: described in mainline, but left off there | `kernel/0108` |
| Volume up, camera key | polled: their interrupts never fire | `kernel/0103` |
| Battery level, voltage, current | works, driver ported from 5.7 | `kernel/0101` |
| USB network (SSH, report) | works, driver ported from 5.7 | `kernel/0102` |
| Wi-Fi (QCA6174) | works, about 7 seconds after the start; device tree ported from 5.7 | `kernel/0103` |
| Bluetooth | finds devices nearby, pairing not tried; it needs the address `cityman.start` reads from the DPP partition | mainline |
| Rotation | works: the motion sensor is not the MPU6500 mainline names, its registers are those of an ICM-20648 | `kernel/0105` |
| Light, proximity | work, with the DMA of their bus off | `kernel/0108` |
| CPU speed | all cores from 768 to 1536 MHz (the big ones up to 1958 MHz as a trial, off by default: `max_khz` of the module; it froze the phone when the big cores went off and on), with the voltages from the fuses of each chip; full speed at a touch, slower when hot: cores and GPU by their own sensors (78 to 80 °C), and by the power chip (66 °C big, 72 °C small cores) | `kernel/0106`, `kernel/0129`, `kernel/0130`, `kernel/0131`, `kernel/0132` |
| Big cores (4x Cortex-A57) | online from boot with `maxcpus=8`, off with the screen. The firmware leaves them at 384 MHz | `kernel/0129`, `kernel/0130` |
| Charging | up to 4.20 V and 1 A, less when hot. A weak USB port gives less than the phone uses | `kernel/cityman-charge` |

Not proven: sound in calls, SMS, GPS outside, headphones, Bluetooth sound. Missing: USB host.

Automatic sleep (`pkg/cheip-sleep`): 30 s after the screen goes off, and only
without a cable, the phone suspends to idle. The idle driver then switches off
the cores, the L2 caches, the interconnect and the crystal. It refuses to while
any core is unplugged. The power button, the alarm and the modem wake the phone;
if the modem has neither a call nor a message it goes back to sleep after a few
seconds. Wi-Fi is gone meanwhile and comes back by itself. The switch is in
Settings > System.

The drivers ported from Linux 5.7 come from
[netrotion/lumia950xl-linux](https://github.com/netrotion/lumia950xl-linux)
(GPL-2.0), where they work on an RM-1085. Here they are rewritten for the
mainline kernel.

## Build

On a Linux PC with [pmbootstrap](https://wiki.postmarketos.org/wiki/Pmbootstrap),
from the root of this repository, with your changes committed:

```sh
pmbootstrap init          # any device: build.sh picks this one
PMA=$(pmbootstrap config aports)
sh scripts/pmaports-cheip.sh
sh devices/microsoft-cityman/build.sh "$PMA" "$PWD"
pmbootstrap config ui cheip
pmbootstrap install --add cheip-device-microsoft-cityman
pmbootstrap export
```

Without a Linux PC: in a fork, Actions, **Port images**, Run workflow, devices
`microsoft-cityman`. The image is in the release `ports` of the fork
(`microsoft-cityman.img.xz`). Its `boot.img` is not used by this phone.

## Install

You need a charged battery, a microSD card of 16 GB or more that can be
erased, and a Windows PC.

**Before anything: a full backup of the phone's eMMC**, made with
[WPInternals](https://github.com/ReneLergner/WPinternals) in Mass Storage
mode, and an FFU of your exact model to go back to.

1. Unlock the bootloader with WPInternals.
2. Write the image to the microSD card (Rufus or balenaEtcher), and put the
   card in the phone.
3. Start the phone in Mass Storage mode from WPInternals. Find the drive
   letter of the small **EFIESP** partition. Here it is `E:`.
4. Copy the whole `E:` drive to a folder on the PC.
5. Copy `UEFI.elf` (from `MSM8994.UEFI.Lumia.950.XL.zip`,
   [release 2.24b](https://github.com/WOA-Project/Lumia950XLPkg/releases/tag/2.24b))
   to `E:\UEFI.elf`, and `BootShim.efi` to `E:\EFI\boot\BootShim.efi`.
6. In PowerShell as administrator, with the right letter in the first line:

   ```powershell
   $E = 'E:'
   $bcd = "$E\EFI\Microsoft\Boot\BCD"
   $id = '{7619dcca-fafe-11d9-b411-000476eba25f}'
   bcdedit /store $bcd /enum all
   bcdedit /store $bcd /create $id /d 'Cheip OS' /application BOOTAPP
   bcdedit /store $bcd /set $id path '\EFI\boot\BootShim.efi'
   bcdedit /store $bcd /set $id device "partition=$E"
   bcdedit /store $bcd /set $id nointegritychecks on
   bcdedit /store $bcd /set '{bootmgr}' displaybootmenu on
   bcdedit /store $bcd /displayorder $id /addlast
   bcdedit /store $bcd /timeout 15
   ```

   Always with `/store $bcd`: without it, `bcdedit` changes the PC.
   If the first command shows that `$id` is there already (Windows on ARM
   uses the same one), do not create it again.
7. Eject the drive, restart the phone and choose **Cheip OS**. Windows 10
   Mobile stays the default.

If the volume keys open other tools instead of moving in the menu:
`bcdedit /store $bcd /deletevalue '{bootmgr}' customactions`.

A phone with Windows on ARM or Linux in the eMMC already has an EFI system
there, and the firmware may start that one instead of the card.

**Another way to choose, tried on a phone:** leave the boot menu off and
point the boot manager's second custom action (`0x54000002`, volume down
held at power on, "Reset My Phone" from the factory) at the Cheip OS entry.
A normal start is then exactly the one of Windows 10 Mobile. The
`BootShim.efi` used is build 174 of the
[LumiaWoA pipeline](https://dev.azure.com/LumiaWoA/Boot%20Shim/_build/results?buildId=174).

Unplug the USB cable before switching the phone off: with the cable in, it
starts again by itself, into Windows.

**Way back:** take the card out and choose Windows 10 Mobile. To remove it
all, copy the saved EFIESP files back.

## If it does not start

The card has a FAT partition that a PC can open. The kernel options are the
`options` line of the `.conf` file in `loader/entries/`:

- stops while starting: add
  `module_blacklist=pci_host_generic,phy_qcom_msm8994_hs`, then take one out
  at a time;
- keep `sysctl.kernel.firmware_config.ignore_sysfs_fallback=1`: without it
  the Wi-Fi driver waits a minute for each calibration file this phone does
  not have;
- Linux 7.3 runs without `clk_ignore_unused pd_ignore_unused`. With them every
  clock request of the start stays in force during sleep, which costs about
  25 mA (60 instead of 35 mA). Only the old 6.16 kernel needs them: there the
  first Wi-Fi access hangs the phone without them.

- waits two minutes now and then: `udevadm settle` in the initramfs misses an
  answer. In `/usr/share/initramfs/init_functions_2nd.sh` give it
  `--timeout=10` and rebuild the initramfs (`mkinitfs`).

Once it is up, with the USB cable: `http://172.16.42.1/log.txt`.

Wi-Fi uses the board data of this phone (`bdwlan30.bin`), which `cityman.start`
copies from the Windows partition at the first start, read only. The addresses
of Wi-Fi and Bluetooth come from the DPP partition the same way.

## Open work, in this order

1. Deeper sleep: the crystal and the last supplies stay on, which needs the
   wake-up interrupts routed through the MPM.
2. With a SIM: network, SMS, calls and mobile data.
3. Headphones and headset microphone: try them, and notice the plug.
4. The screen itself: MDSS, DSI and the panel, to switch off the display
   controller too. For now the panel sleeps and the controller does not.
5. Camera: focus (the lens motor of the rear module), optical stabiliser, colour
   tuning for libcamera.

**For work on the audio DSP or the modem:** the secure firmware decides which
memory they may read. A forbidden read used to reset the phone at once,
without a message; since `kernel/0117` it is refused and counted. The audio DSP may read the shared memory (SMEM) and nothing else that
was tried, so its sound buffers are there.
