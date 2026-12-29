#!/bin/sh
# Compile a test kernel and DTB only. Never invoke adb or fastboot.
set -eu
board=$(CDPATH= cd "$(dirname "$0")" && pwd)
src=$(realpath "${1:?Linux source directory}")
out=$(realpath -m "${2:?dedicated build directory}")
test -f "$src/arch/arm64/boot/dts/qcom/sdm845.dtsi"
test "$src" != "$out"
mkdir -p "$out"
if [ -e "$out/.config" ] && [ ! -f "$out/.aura-console" ]; then
    echo "Refusing to replace an unrelated kernel configuration" >&2
    exit 1
fi
touch "$out/.aura-console"
export ARCH=arm64 CROSS_COMPILE=${CROSS_COMPILE:-aarch64-linux-gnu-}
export KBUILD_OUTPUT="$out"
make -C "$src" tinyconfig
"$src/scripts/kconfig/merge_config.sh" -m -O "$out" "$out/.config" "$board/console.config"
make -C "$src" olddefconfig
while IFS= read -r option; do
    case "$option" in
        CONFIG_*) grep -Fxq "$option" "$out/.config" || {
            echo "Missing kernel setting $option" >&2
            exit 1
        } ;;
    esac
done < "$board/console.config"
"$board/check.sh" "$src/arch/arm64/boot/dts/qcom" "$src/include" "$out"
make -C "$src" -j"${JOBS:-4}" Image
if grep -q '^CONFIG_BLOCK=y' "$out/.config"; then
    echo "Unexpected block device support" >&2
    exit 1
fi
cd "$out"
"${CROSS_COMPILE}gcc" -static -Os -Wall -Wextra -Werror -s "$board/console-init.c" -o aura-init
cat > aura.list <<'MANIFEST'
dir /dev 0755 0 0
dir /sys 0755 0 0
dir /config 0755 0 0
nod /dev/console 0600 0 0 c 5 1
file /init aura-init 0755 0 0
MANIFEST
usr/gen_init_cpio -t 0 aura.list > aura.cpio
gzip -n -f aura.cpio
sha256sum arch/arm64/boot/Image sdm845-razer-aura-usb.dtb sdm845-razer-aura-rgb.dtb aura.cpio.gz
