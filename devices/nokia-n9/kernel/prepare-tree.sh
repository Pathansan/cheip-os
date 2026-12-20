#!/bin/sh
# Turns a plain Linux 6.6 tree into the N9's: the RM-696 patch, the PowerVR
# driver and its fixes. Used by the CI workflow and by the linux-nokia-n9
# package, so both build the same kernel.
#
#   sh prepare-tree.sh LINUX_TREE
set -eu
K=$(cd "$(dirname "$0")" && pwd)
cd "${1:?usage: prepare-tree.sh LINUX_TREE}"
[ -f Kbuild ] && [ ! -e drivers/gpu/drm/pvrsgx ] || { echo "$1: not a clean Linux tree" >&2; exit 1; }

# -F0: a patch that fits only roughly stops the build
patch -p1 -F0 -f < "$K/0001-ARM-omap3-n9-display-touch-wifi-audio-power.patch"

# openpvrsgx 1.17.4948957 (GPL-2.0 or MIT)
cp -R "$K/pvrsgx" drivers/gpu/drm/pvrsgx
for p in "$K"/pvrsgx-patches/*.patch; do patch -p1 -F0 -f < "$p"; done
echo 'source "drivers/gpu/drm/pvrsgx/Kconfig"' >> drivers/gpu/drm/Kconfig
echo 'obj-y			+= pvrsgx/' >> drivers/gpu/drm/Makefile
grep -q '^EXPORT_SYMBOL(__vmalloc_node_range);' mm/vmalloc.c ||
	echo 'EXPORT_SYMBOL(__vmalloc_node_range);' >> mm/vmalloc.c
