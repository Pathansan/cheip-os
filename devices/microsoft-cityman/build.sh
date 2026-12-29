#!/bin/sh
# Builds what the Lumia 950 XL needs besides the shared system: the
# kernel 7.3 with the patches of kernel/, libcamera and its two packages.
#   build.sh <pmaports-dir> <repo-dir>
# pmbootstrap must be installed and initialised. Contains no vendor files.
set -eu
sh "$2/devices/microsoft-cityman/build/prepare-aports.sh" "$1" "$2"
pmbootstrap config device microsoft-cityman
pmbootstrap checksum linux-microsoft-cityman
pmbootstrap checksum device-microsoft-cityman
pmbootstrap checksum cheip-device-microsoft-cityman
pmbootstrap checksum cityman-modemmanager
pmbootstrap checksum cityman-gst-v4l2
pmbootstrap -y build --arch aarch64 linux-microsoft-cityman
pmbootstrap -y build --arch aarch64 libcamera
pmbootstrap -y build --arch aarch64 cityman-modemmanager cityman-gst-v4l2 device-microsoft-cityman cheip-device-microsoft-cityman
