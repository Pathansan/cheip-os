#!/bin/sh
# Packs initramfs-init and a static armhf busybox into the initramfs that is
# built into the N9's kernel (its bootloader takes no separate one). Nothing
# in it is run here, so any computer can pack it. Needs cpio, and dpkg-deb or ar, tar and xz.
#
#   sh make-initramfs.sh BUSYBOX_STATIC.deb OUT.cpio
set -eu
K=$(cd "$(dirname "$0")" && pwd)
deb=$(realpath "$1")
case "$2" in /*) out=$2 ;; *) out=$PWD/$2 ;; esac
T=$(mktemp -d); trap 'rm -rf "$T"' EXIT
mkdir -p "$T/bb" "$T/root"
if command -v dpkg-deb >/dev/null; then dpkg-deb -x "$deb" "$T/bb"
else (cd "$T/bb" && ar x "$deb" && tar -xf data.tar.*); fi
bb=$(find "$T/bb" -type f -path '*/bin/busybox' | head -n 1)
[ -n "$bb" ] && [ "$(wc -c < "$bb")" -gt 500000 ] || { echo "no static busybox in $1" >&2; exit 1; }
cd "$T/root"
mkdir -p bin sbin proc sys dev mnt/mydocs mnt/cheip newroot
install -m755 "$bb" bin/busybox
# the script itself calls /bin/busybox NAME; these are for the rescue shell
for c in sh mount umount mkdir sleep switch_root losetup mdev cat ls echo ifconfig ip telnetd dmesg sync; do
	ln -s /bin/busybox "bin/$c"
done
install -m755 "$K/initramfs-init" init
find . | sort | cpio -o -H newc -R 0:0 > "$out"
