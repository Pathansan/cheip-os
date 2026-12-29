#!/bin/bash
# Lumia 950 XL: kernel, device tree and the modules that differ from the ones
# on the phone (GPU, sound, modem, camera, flashlight, charger).
# Runs in the container of ci/Containerfile:
#   /src  a clean Linux 6.16 without its .git (that would change the version)
#   /k    this repository's devices/microsoft-cityman/kernel, read only
#   /out  the result          /ccache  the compiler cache
# The base config is the one of the kernel that runs on the phone.
set -euo pipefail
cd /src
for p in /k/0*.patch; do echo "== ${p##*/}"; patch -p1 -N < "$p"; done
cp /k/ci/config .config
export CCACHE_DIR=/ccache CCACHE_MAXSIZE=1G CCACHE_COMPILERCHECK=content
export KBUILD_BUILD_USER=cheip KBUILD_BUILD_HOST=ci KBUILD_BUILD_VERSION="${BUILD_TAG:-ci}"
# only the modules listed below are linked, so symbols of the others are missing
m() { make -j"$(nproc)" ARCH=arm64 LLVM=1 CC="ccache clang" HOSTLDFLAGS=-fuse-ld=lld KBUILD_MODPOST_WARN=1 LOCALVERSION=-a "$@"; }
ccache -z >/dev/null
m olddefconfig
# every setting the phone needs has to be there: one build came without its deep idle driver
bad=0
while IFS= read -r l; do
	case "$l" in CONFIG_*=n) l="# ${l%=n} is not set" ;; CONFIG_*) ;; *) continue ;; esac
	grep -qxF "$l" .config || { echo "not in the kernel's settings: $l"; bad=1; }
done < /k/config-additions
[ $bad = 0 ] || exit 1
DTB=qcom/msm8994-msft-lumia-octagon-cityman.dtb
m vmlinuz.efi "$DTB"
MODS="drivers/cpufreq/cityman-cpufreq drivers/gpu/drm/msm/msm drivers/leds/leds-cityman-torch drivers/remoteproc/qcom_q6v5_pas
	sound/soc/codecs/snd-soc-tas2552 sound/soc/qcom/snd-soc-apq8096 sound/soc/qcom/qdsp6/q6asm-dai
	drivers/remoteproc/qcom_q6v5_mss drivers/net/ipa2-lite/ipa2-lite
	drivers/net/wwan/wwan drivers/net/wwan/rpmsg_wwan_ctrl drivers/rpmsg/rpmsg_ctrl drivers/rpmsg/rpmsg_char
	drivers/i2c/busses/i2c-qcom-cci drivers/media/v4l2-core/v4l2-cci drivers/media/i2c/cityman-cam
	drivers/media/platform/qcom/camss/qcom-camss drivers/video/backlight/cityman-backlight
	drivers/input/misc/pmi8994-haptics drivers/base/regmap/regmap-slimbus
	drivers/slimbus/slim-qcom-ngd-ctrl sound/soc/codecs/snd-soc-wcd9330"
for k in $MODS; do m "$k.ko"; done
cp -r /k/cityman-charge /tmp/cityman-charge
m M=/tmp/cityman-charge modules
# Android's options change the layout of kernel structures: the version says so (-a), and every
# module has to come from this build. The phone has those of the first one.
[ "$(cat include/config/kernel.release)" = 6.16.0-a ] || { echo "wrong kernel version, the phone's modules would not load"; exit 1; }
mkdir -p /out
cp arch/arm64/boot/vmlinuz.efi "arch/arm64/boot/dts/$DTB" .config /out/
mv /out/.config /out/config
for k in $MODS /tmp/cityman-charge/cityman-charge; do llvm-strip --strip-debug -o "/out/${k##*/}.ko" "$k.ko"; done
(cd /out && sha256sum vmlinuz.efi ./*.dtb ./*.ko config > SHA256SUMS && cat SHA256SUMS)
ccache -s
