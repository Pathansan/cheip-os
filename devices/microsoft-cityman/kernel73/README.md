# Trial: Linux 7.3 for the Lumia 950 XL

Built from https://github.com/giannoccarol/linux, branch `lineage-24-cityman`; the
commit is in the workflow. One change: `cheip.dtsi`, memory of the UEFI firmware and names of the firmware files. That branch is based on https://github.com/msm8994-mainline/linux
(davigamer987) and on the work of Android4Lumia950 (sonic011gamer and others), EpicLPer, hraj9258
and the authors named in its `.github/README.md`. GPL-2.0.

- `start-trace.patch`: marks of the start in RAM that outlives a reset, to find why it stops
- `display-handover.patch`: stops the display refresh the UEFI leaves on, before the display is set up again
- `modem-windows-firmware.patch`: starts the modem with the firmware of the phone's own Windows
- `sound-dmix.patch`: several apps play at once, and no endless queue after a stutter
- `motion-sensor.patch`: rotation, the driver of the 6.16 kernel
- `config`: the settings of the 6.16 kernel of Cheip OS
- `chip.config`: drivers of the chip, from the LineageOS device tree
- `lumia.config`: what the phone and the start from UEFI need
- `video-encoder-buffers.patch`: the video encoder takes no buffers after it started, its firmware stops then
- `video-decoder-seek.patch`: the video decoder gives pictures again after a jump, whichever queue starts first
- `charger-force-discharge.patch`: runs the phone from the battery with the cable in, to measure what it uses
- `v4l2loopback/`: v4l2loopback 0.15.4 (https://github.com/umlaeute/v4l2loopback, commit 1023148, GPL-2.0, authors in
  `AUTHORS`), virtual webcams through which Android apps get the phone's cameras. One change: JPEG pictures get a
  buffer of twice the pixels, Android refuses a bigger one
