#!/bin/bash
# Kernel 7.3 of the Lumia 950 XL port for LineageOS, with the settings of Cheip OS.
# /src their source, /k this folder, /out the result, /ccache the compiler cache
set -euo pipefail
cd /src
export CCACHE_DIR=/ccache CCACHE_MAXSIZE=2G CCACHE_COMPILERCHECK=content KBUILD_BUILD_USER=cheip KBUILD_BUILD_HOST=ci KBUILD_BUILD_VERSION="${BUILD_TAG:-ci}"
m() { make -j"$(nproc)" ARCH=arm64 LLVM=1 CC="ccache clang" HOSTLDFLAGS=-fuse-ld=lld "$@"; }
for p in /k/*.patch; do patch -p1 < "$p"; done
cat /k/cheip.dtsi >> arch/arm64/boot/dts/qcom/msm8994-msft-lumia-octagon-cityman.dts
cp /k/config .config
./scripts/kconfig/merge_config.sh -m .config /k/chip.config /k/lumia.config >/dev/null
m olddefconfig
bad=0
while IFS= read -r l; do
	case "$l" in CONFIG_*) ;; *) continue ;; esac
	o=${l%%=*}; have=$(grep "^$o=" .config || true)
	[ "$have" = "$l" ] || { [ "$l" = "$o=m" ] && [ "$have" = "$o=y" ]; } || { echo "MISSING: $l (is: ${have:-off})"; bad=1; }
done < /k/lumia.config
# devices in the phone's device tree whose driver is not in the settings
make -s ARCH=arm64 LLVM=1 HOSTLDFLAGS=-fuse-ld=lld qcom/msm8994-msft-lumia-octagon-cityman.dtb
DTB=arch/arm64/boot/dts/qcom/msm8994-msft-lumia-octagon-cityman.dtb
mkdir -p /out; cp $DTB .config /out/; mv /out/.config /out/config
scripts/dtc/dt_to_config --config .config --config-format --include-suspect --short-name --show-lists dummy >/dev/null 2>&1 || true
dtc -q -I dtb -O dts $DTB | grep -oE 'compatible = .*' | grep -oE '"[^"]+"' | tr -d '"' | sort -u > /tmp/c
while read -r c; do
	f=$(grep -rlF "\"$c\"" drivers sound --include='*.c' | head -3) || true
	for x in $f; do
		b=$(basename "$x" .c); mk=$(dirname "$x")/Makefile
		o=$(grep -E "obj-\\$\(CONFIG_[A-Z0-9_]+\).*\b$b\.o" "$mk" 2>/dev/null | grep -oE 'CONFIG_[A-Z0-9_]+' | head -1) || true
		[ -n "$o" ] && ! grep -qE "^$o=[ym]" .config && echo "NO DRIVER: $c -> $o ($x)"
	done
done < /tmp/c | sort -u || true
[ $bad = 0 ] || exit 1
m vmlinuz.efi modules
# A second device tree for trying USB host: the same, without the lines that
# hold the port as a device (cheip.dtsi). The first one stays as it was
S=arch/arm64/boot/dts/qcom/msm8994-msft-lumia-octagon-cityman.dts
cp "$S" /tmp/cityman.dts
sed -i -e '/^\tdr_mode = "peripheral";$/d' -e '/^\t\/delete-property\/ usb-role-switch;$/d' "$S"
[ "$(wc -l < "$S")" = "$(($(wc -l < /tmp/cityman.dts) - 2))" ]
rm "$DTB"; m qcom/msm8994-msft-lumia-octagon-cityman.dtb
cp "$DTB" /out/msm8994-msft-lumia-octagon-cityman-usbhost.dtb
# A third one for trying the iris camera
cat /tmp/cityman.dts /k/iris-camera/iris.dtsi > "$S"; rm "$DTB"; m qcom/msm8994-msft-lumia-octagon-cityman.dtb
cp "$DTB" /out/msm8994-msft-lumia-octagon-cityman-iris.dtb
cp /tmp/cityman.dts "$S"; rm "$DTB"; m qcom/msm8994-msft-lumia-octagon-cityman.dtb
rm -rf /tmp/mod; m INSTALL_MOD_PATH=/tmp/mod INSTALL_MOD_STRIP=1 modules_install >/dev/null
cp -r /k/v4l2loopback /tmp/v4l2loopback; m M=/tmp/v4l2loopback modules
m M=/tmp/v4l2loopback INSTALL_MOD_PATH=/tmp/mod INSTALL_MOD_STRIP=1 INSTALL_MOD_DIR=extra modules_install >/dev/null
cp -r /k/iris-power /tmp/iris-power; m M=/tmp/iris-power modules; cp /tmp/iris-power/cityman-iris-power.ko /out/
cp -r /k/iris-camera /tmp/iris-camera; m M=/tmp/iris-camera modules; cp /tmp/iris-camera/cityman-iris.ko /out/
rm -f /tmp/mod/lib/modules/*/build /tmp/mod/lib/modules/*/source
cp arch/arm64/boot/vmlinuz.efi /out/; cat include/config/kernel.release | tee /out/release
tar -C /tmp/mod -cf - lib | zstd -q -T0 -10 -o /out/modules.tar.zst
(cd /out && sha256sum ./* > /tmp/s && mv /tmp/s SHA256SUMS && cat SHA256SUMS)
ccache -s
