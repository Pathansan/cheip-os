#!/bin/sh
# Builds what the Lumia 950 XL needs besides the shared system: the
# kernel 7.3 with the patches of kernel73/, libcamera and its two packages.
#   build.sh <pmaports-dir> <repo-dir>
# pmbootstrap must be installed and initialised. Contains no vendor files.
set -eu
sh "$2/devices/microsoft-cityman/build/prepare-aports.sh" "$1" "$2"
pmbootstrap config device microsoft-cityman
pmbootstrap checksum linux-microsoft-cityman
pmbootstrap checksum device-microsoft-cityman
pmbootstrap checksum cheip-device-microsoft-cityman
pmbootstrap checksum cheip-modemmanager-cityman
pmbootstrap checksum cheip-gst-v4l2-cityman
pmbootstrap -y build --arch aarch64 linux-microsoft-cityman
pmbootstrap -y build --arch aarch64 libcamera
pmbootstrap -y build --arch aarch64 cheip-modemmanager-cityman cheip-gst-v4l2-cityman device-microsoft-cityman cheip-device-microsoft-cityman
