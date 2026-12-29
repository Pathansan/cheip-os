# Linux 7.3 for the Lumia 950 XL

Built from https://github.com/giannoccarol/linux, branch `lineage-24-cityman`; the
commit is in `../linux-microsoft-cityman/APKBUILD`. One change: `cheip.dtsi`, memory of the UEFI firmware and names of the firmware files. That branch is based on https://github.com/msm8994-mainline/linux
(davigamer987) and on the work of Android4Lumia950 (sonic011gamer and others), EpicLPer, hraj9258
and the authors named in its `.github/README.md`. GPL-2.0.

- `0001-charger-force-discharge.patch`: runs the phone from the battery with the cable in, to measure what it uses
- `0002-display-handover.patch`: stops the display refresh the UEFI leaves on, before the display is set up again
- `0003-modem-windows-firmware.patch`: starts the modem with the firmware of the phone's own Windows
- `0004-motion-sensor.patch`: rotation, the driver first written for Linux 6.16
- `0005-sound-dmix.patch`: several apps play at once, and no endless queue after a stutter
- `0007-video-decoder-seek.patch`: the video decoder gives pictures again after a jump, whichever queue starts first
- `0008-video-encoder-buffers.patch`: the video encoder takes no buffers after it started, its firmware stops then
- - `0006-start-trace.patch`: marks of the start in RAM that outlives a reset, to find why it stops
- `config`: the settings the Cheip OS kernel for this phone started from
- `chip.config`: drivers of the chip, from the LineageOS device tree
- `lumia.config`: what the phone and the start from UEFI need
- `v4l2loopback/`: v4l2loopback 0.15.4 (https://github.com/umlaeute/v4l2loopback, commit 1023148, GPL-2.0, authors in
  `AUTHORS`), virtual webcams through which Android apps get the phone's cameras. One change: JPEG pictures get a
  buffer of twice the pixels, Android refuses a bigger one
