#!/bin/sh
# Prepares the Lumia 950 XL packages inside a pmaports clone.
#   prepare-aports.sh <pmaports-dir> <repo-dir>
# - linux-postmarketos-qcom-msm8994: the patches and options of kernel/.
# - libcamera: ours, which knows the two cameras, in place of pmaports' own.
# - device-microsoft-cityman and cheip-device-microsoft-cityman: copied.
# Safe to run twice: the image workflow calls it, then build.sh does again.
set -eu
PMA="$1"; REPO="$2"; DEV="$REPO/devices/microsoft-cityman"
K="$PMA/device/testing/linux-postmarketos-qcom-msm8994"
A="$K/APKBUILD"; CFG="$K/config-postmarketos-qcom-msm8994.aarch64"
[ -f "$A" ] || { echo "no linux-postmarketos-qcom-msm8994 in $PMA/device/testing" >&2; exit 1; }

cp "$DEV"/kernel/*.patch "$K/"
while IFS= read -r line; do
	[ -n "$line" ] || continue
	key=${line%%=*}
	sed -i "/^$key=/d; /^# $key is not set/d" "$CFG"
	echo "$line" >> "$CFG"
done < "$DEV/kernel/config-additions"

PATCHES=$(cd "$DEV/kernel" && ls [0-9]*.patch)
python3 - "$A" "$PATCHES" <<'PY'
import re, sys
path, patches = sys.argv[1], sys.argv[2].split()
t = open(path).read()
if patches[0] not in t:
    t, a = re.subn(r'^pkgrel=(\d+)', lambda m: 'pkgrel=%d' % (int(m.group(1)) + 100), t, count=1, flags=re.M)
    t, b = re.subn(r'^(source="[^"]*?)\n"', lambda m: m.group(1) + ''.join('\n\t' + p for p in patches) + '\n"', t, count=1, flags=re.M)
    # the options above are a fragment: let Kconfig fill in what they need
    t, c = re.subn(r'^(\tcp "\$srcdir/config-\$_flavor\.\$arch" \.config)$',
                   r'\1\n\tmake ARCH="$_carch" LLVM=1 HOSTLDFLAGS="-fuse-ld=lld" olddefconfig', t, count=1, flags=re.M)
    if (a, b, c) != (1, 1, 1):
        sys.exit("the kernel APKBUILD changed, look at it by hand: %r" % ((a, b, c),))
t = re.sub(r'^sha512sums="[^"]*"', 'sha512sums=""', t, flags=re.M)
open(path, "w").write(t)
PY

rm -rf "$PMA/device/testing/device-microsoft-cityman" "$PMA/cheip/cheip-device-microsoft-cityman"
rm -rf "$PMA/temp/libcamera" "$PMA/device/testing/libcamera"
mkdir -p "$PMA/cheip"
cp -r "$DEV/libcamera" "$PMA/device/testing/"
cp -r "$DEV/device-microsoft-cityman" "$PMA/device/testing/"
cp -r "$DEV/pkg" "$PMA/cheip/cheip-device-microsoft-cityman"
echo "prepared: $K"
