#!/bin/sh
# Mesa with the Adreno 4xx work of the msm8994-mainline project, for a prefix of its own.
# /src their source, /out the result, /ccache the compiler cache; runs in Alpine edge, arm64
set -eu
apk add -q --no-cache build-base ccache meson ninja-build py3-mako py3-yaml py3-packaging bison flex glslang wayland-dev \
	wayland-protocols libdrm-dev expat-dev zlib-dev zstd-dev elfutils-dev linux-headers libx11-dev libxext-dev libxfixes-dev \
	libxshmfence-dev libxxf86vm-dev libxrandr-dev libxcb-dev xcb-util-keysyms-dev xorgproto spirv-tools-dev libxml2-dev libarchive-dev zstd tar binutils
export CCACHE_DIR=/ccache CCACHE_MAXSIZE=1G CC="ccache gcc" CXX="ccache g++"
PATH=$PATH:/usr/lib/ninja-build/bin
P=/opt/mesa-a4xx
# their Vulkan driver uses typeof, which Android builds have as an extension
# their meson.build does not define the window systems either: without these the
# driver builds, but cannot draw to a window
WSI="-DVK_USE_PLATFORM_WAYLAND_KHR -DVK_USE_PLATFORM_XCB_KHR -DVK_USE_PLATFORM_XLIB_KHR"
meson setup /b /src -Dc_args="-Dtypeof=__typeof__ $WSI" -Dcpp_args="$WSI" --prefix=$P --libdir=lib -Dbuildtype=release -Db_ndebug=true -Dgallium-drivers=freedreno,zink \
	-Dvulkan-drivers=freedreno -Dfreedreno-vk-a4xx=true -Dfreedreno-kmds=msm -Dplatforms=wayland,x11 -Dllvm=disabled \
	-Dglx=dri -Dgbm=enabled -Degl=enabled -Dgles1=enabled -Dgles2=enabled -Dglvnd=disabled \
	-Dgallium-va=disabled -Dvalgrind=disabled -Dlibunwind=disabled -Dbuild-tests=false
ninja -k 0 -C /b
DESTDIR=/d ninja -C /b install >/dev/null
rm -rf /d$P/include /d$P/lib/pkgconfig
find /d -name '*.so*' -type f -exec strip --strip-unneeded {} +
find /d -type f -o -type l | sort
# this driver comes without a manifest for the Vulkan loader
mkdir -p /d$P/share/vulkan/icd.d
cat > /d$P/share/vulkan/icd.d/freedreno_icd.aarch64.json <<J
{ "file_format_version": "1.0.0", "ICD": { "library_path": "$P/lib/libvulkan_freedreno.so", "api_version": "1.3.0" } }
J
tar -C /d -cf - opt | gzip -9 > /out/mesa-a4xx.tar.gz
sha256sum /out/mesa-a4xx.tar.gz; ccache -s
