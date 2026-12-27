#!/bin/sh
# Builds what the Lumia 950 XL needs besides the shared system: the
# msm8994 kernel with the patches of kernel/ and its two packages.
#   build.sh <pmaports-dir> <repo-dir>
# pmbootstrap must be installed and initialised. Contains no vendor files.
set -eu
sh "$2/devices/microsoft-cityman/build/prepare-aports.sh" "$1" "$2"
pmbootstrap config device microsoft-cityman
pmbootstrap checksum linux-postmarketos-qcom-msm8994
pmbootstrap checksum device-microsoft-cityman
pmbootstrap checksum cheip-device-microsoft-cityman
pmbootstrap checksum mesa
# --force: the mirror may have a kernel of the same version without the patches
pmbootstrap -y build --force --arch aarch64 linux-postmarketos-qcom-msm8994
pmbootstrap -y build --arch aarch64 mesa
pmbootstrap -y build --arch aarch64 device-microsoft-cityman cheip-device-microsoft-cityman
