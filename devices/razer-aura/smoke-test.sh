#!/bin/sh
# Boot the same Image and initramfs with QEMU's virtual hardware and DT.
set -eu
cd "${1:?console output directory}"
rc=0
timeout 20s qemu-system-aarch64 -machine virt -cpu cortex-a72 -m 512M \
    -nodefaults -display none -serial stdio -no-reboot -nic none \
    -kernel arch/arm64/boot/Image -initrd aura.cpio.gz \
    -append 'console=ttyAMA0 loglevel=8 panic=1' > virt.log 2>&1 || rc=$?
if [ "$rc" != 124 ] || ! grep -q 'aura-init: Linux .*waiting for USB' virt.log ||
    ! grep -q 'aura-init: ACM function configured' virt.log ||
    grep -Eq 'Kernel panic|BUG:|Oops:|aura-init: .*: ' virt.log; then
    tail -40 virt.log >&2
    exit 1
fi
grep 'aura-init:' virt.log
