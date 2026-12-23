# Lumia 950 XL (`microsoft-cityman`)

Status: **written, not built and not started on a phone yet.** Every item
below says where it comes from. Do not install it on a phone you need.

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
| Screen | firmware picture at 1080x1920, drawn by the CPU: slow, no brightness, never really off | simpledrm |
| Touch, eMMC, microSD, power and volume down keys | in mainline for this phone | mainline |
| Volume up, camera key | polled: their interrupts never fire | `kernel/0103` |
| Battery level, voltage, current | driver ported from 5.7 | `kernel/0101` |
| USB network (SSH, report) | driver ported from 5.7 | `kernel/0102` |
| Wi-Fi (QCA6174) | device tree ported from 5.7 | `kernel/0103` |
| Bluetooth | in mainline for this phone | mainline |
| Rotation, light, proximity | sensors in the mainline device tree, not checked in the shell | mainline |
| Charging | on its own, at the 500 mA the firmware sets: slower than the phone uses it | firmware |

Missing: GPU, brightness, sound, calls, SMS, mobile data, GPS, camera,
vibration, USB host, suspend, CPU frequencies (all cores stay at 768 MHz).

The drivers ported from Linux 5.7 come from
[netrotion/lumia950xl-linux](https://github.com/netrotion/lumia950xl-linux)
(GPL-2.0), where they work on an RM-1085. Here they are rewritten for the
mainline kernel of postmarketOS, `linux-postmarketos-qcom-msm8994`.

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

**Way back:** take the card out and choose Windows 10 Mobile. To remove it
all, copy the saved EFIESP files back.

## If it does not start

The card has a FAT partition that a PC can open. The kernel options are the
`options` line of the `.conf` file in `loader/entries/`:

- stops while starting: add
  `module_blacklist=pci_host_generic,phy_qcom_msm8994_hs`, then take one out
  at a time;
- keep `clk_ignore_unused pd_ignore_unused`: without them the screen and the
  Wi-Fi port lose their clocks, and the first Wi-Fi access hangs the phone.

Once it is up, with the USB cable: `http://172.16.42.1/log.txt`.

Wi-Fi uses the board data of this phone (`bdwlan30.bin`), which `cityman.start`
copies from the Windows partition at the first start, read only.

## Open work, in this order

1. First start, and the report of it.
2. CPU frequencies: `work/cpufreq` in lumia950xl-linux switches the A53 to
   1536 MHz with the Windows voltages. It writes PMIC voltages, so it stays
   out until the rest is stable.
3. Charging above 500 mA: `work/charger` there, with its temperature limits.
4. Screen and GPU: MDSS, DSI and the panel, then the Adreno 430. None of it is
   in mainline for the MSM8994.
5. Sound, modem: the ADSP and modem remote processors.
