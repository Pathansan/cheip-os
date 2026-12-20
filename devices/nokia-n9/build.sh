#!/bin/sh
# Builds the N9's kernel, device package and Cheip OS settings package with
# pmbootstrap ("pmbootstrap init" done once).
#
#   sh devices/nokia-n9/build.sh
#
# cheip-device-nokia-n9 depends on cheip-shell: run scripts/pmaports-cheip.sh
# first, or have the package in $APORTS/cheip already.
set -eu
D=$(dirname "$(readlink -f "$0")")
APORTS=${1:-$(pmbootstrap config aports | tail -n 1)}
T="$APORTS/device/testing"
mkdir -p "$T" "$APORTS/cheip"
rm -rf "$T/linux-nokia-n9" "$T/device-nokia-n9" "$APORTS/cheip/cheip-device-nokia-n9"
# pmaports still has the abandoned 4.17 port under the same names, and
# pmbootstrap stops at a name it finds twice
rm -rf "$APORTS/device/archived/linux-nokia-n9" "$APORTS/device/archived/device-nokia-n9"
cp -r "$D/pmaports/linux-nokia-n9" "$D/pmaports/device-nokia-n9" "$T/"
tar -czf "$T/linux-nokia-n9/nokia-n9-kernel.tar.gz" -C "$D" kernel
mkdir "$APORTS/cheip/cheip-device-nokia-n9"
cp "$D/APKBUILD" "$D"/files/* "$APORTS/cheip/cheip-device-nokia-n9/"

pmbootstrap checksum linux-nokia-n9 device-nokia-n9 cheip-device-nokia-n9
pmbootstrap build --arch armv7 linux-nokia-n9 device-nokia-n9
pmbootstrap build cheip-device-nokia-n9
