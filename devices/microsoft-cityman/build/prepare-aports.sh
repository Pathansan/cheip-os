#!/bin/sh
# Prepares the Lumia 950 XL packages inside a pmaports clone.
#   prepare-aports.sh <pmaports-dir> <repo-dir>
# - linux-microsoft-cityman: Linux 7.3 with the patches and settings of kernel73/.
# - libcamera: ours, which knows the two cameras, in place of pmaports' own.
# - cheip-modemmanager-cityman: mobile data, see modemmanager/.
# - cheip-gst-v4l2-cityman: jumps in videos, see gst-v4l2/.
# - device-microsoft-cityman and cheip-device-microsoft-cityman: copied.
# Safe to run twice: the image workflow calls it, then build.sh does again.
set -eu
PMA="$1"; REPO="$2"; DEV="$REPO/devices/microsoft-cityman"
K="$PMA/device/testing/linux-microsoft-cityman"

rm -rf "$K"; mkdir -p "$K"
cp "$DEV"/kernel73/*.patch "$DEV"/kernel73/config "$DEV"/kernel73/*.config "$DEV"/kernel73/cheip.dtsi "$DEV"/kernel73/v4l2loopback/v4l2loopback* "$K/"
cp "$DEV"/kernel73/v4l2loopback/Makefile "$K/v4l2loopback.mk"
PATCHES=$(cd "$DEV/kernel73" && ls ./*.patch | sed 's|^\./||' | tr '\n' ' ')
sed "s|@PATCHES@|$PATCHES|" "$DEV/linux-microsoft-cityman/APKBUILD" > "$K/APKBUILD"

rm -rf "$PMA/device/testing/device-microsoft-cityman" "$PMA/cheip/cheip-device-microsoft-cityman"
rm -rf "$PMA/cheip/cheip-modemmanager-cityman" "$PMA/cheip/cheip-gst-v4l2-cityman" "$PMA/temp/libcamera" "$PMA/device/testing/libcamera"
mkdir -p "$PMA/cheip"
cp -r "$DEV/libcamera" "$PMA/device/testing/"
cp -r "$DEV/device-microsoft-cityman" "$PMA/device/testing/"
cp -r "$DEV/modemmanager" "$PMA/cheip/cheip-modemmanager-cityman"
cp -r "$DEV/gst-v4l2" "$PMA/cheip/cheip-gst-v4l2-cityman"
cp -r "$DEV/pkg" "$PMA/cheip/cheip-device-microsoft-cityman"
echo "prepared: $K"
