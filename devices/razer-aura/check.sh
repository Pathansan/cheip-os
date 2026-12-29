#!/bin/sh
# Check the base board and opt-in USB experiment without editing kernel sources.
set -eu
board=$(CDPATH= cd "$(dirname "$0")" && pwd)
tmp=$(mktemp -d)
trap 'rm "$tmp"/*.tmp; rmdir "$tmp"' EXIT
for variant in base usb rgb; do
    flag=-UAURA_USB_CONSOLE
    if [ "$variant" = usb ]; then flag=-DAURA_USB_CONSOLE; fi
    rgb=-UAURA_RGB_LOGO
    if [ "$variant" = rgb ]; then flag=-DAURA_USB_CONSOLE; rgb=-DAURA_RGB_LOGO; fi
    cpp "$flag" "$rgb" -nostdinc -undef -D__DTS__ -x assembler-with-cpp \
        -I "${1:?directory containing sdm845.dtsi}" -I "${2:?kernel include directory}" \
        "$board/sdm845-razer-aura.dts" > "$tmp/source.tmp"
    dtc -@ -I dts -O dtb -o "$tmp/tree.tmp" "$tmp/source.tmp"
    test "$(fdtget "$tmp/tree.tmp" / compatible)" = "razer,aura qcom,sdm845"
    test "$(fdtget -tx "$tmp/tree.tmp" / qcom,msm-id)" = "141 20000"
    test "$(fdtget -tx "$tmp/tree.tmp" / qcom,board-id)" = "8 0"
    python3 "$board/check_memory.py" "$tmp/tree.tmp"
    if [ "$variant" != base ]; then
        python3 "$board/check_usb.py" "$tmp/tree.tmp"
        if [ "$variant" = rgb ]; then
            python3 "$board/check_rgb.py" "$tmp/tree.tmp"
        fi
        if [ -n "${3:-}" ]; then cp "$tmp/tree.tmp" "$3/sdm845-razer-aura-$variant.dtb"; fi
    else
        usb=$(fdtget "$tmp/tree.tmp" /__symbols__ usb_1)
        test "$(fdtget "$tmp/tree.tmp" "$usb" status)" = disabled
    fi
done
