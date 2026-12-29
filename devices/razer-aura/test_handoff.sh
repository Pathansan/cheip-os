#!/bin/sh
# Emulate board selection only on temporary files. No device access.
set -eu
board=$(CDPATH= cd "$(dirname "$0")" && pwd)
tmp=$(mktemp -d)
trap 'rm -f -- "$tmp/base.dtb" "$tmp/pvt.dtbo" "$tmp/result.dtb"; rmdir "$tmp"' EXIT
cp "${1:?compiled Linux USB DTB}" "$tmp/base.dtb"
fdtput -tx "$tmp/base.dtb" / qcom,board-id 0 0
fdtput -tx "$tmp/base.dtb" / fih,hw-id 0 0 0
dtc -@ -I dts -O dtb -o "$tmp/pvt.dtbo" "$board/pvt-test.dtso"
fdtoverlay -i "$tmp/base.dtb" -o "$tmp/result.dtb" "$tmp/pvt.dtbo"
for prop in qcom,msm-id qcom,board-id fih,hw-id; do
    test "$(fdtget -tx "$tmp/result.dtb" / "$prop")" = "$(fdtget -tx "$tmp/pvt.dtbo" / "$prop")"
done
test "$(fdtget -tx "$tmp/result.dtb" / fih,hw-id)" = "2 4 0"
python3 "$board/check_memory.py" "$tmp/result.dtb"
python3 "$board/check_usb.py" "$tmp/result.dtb"
echo 'PVT identity overlay merged offline'
