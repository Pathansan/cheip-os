#!/bin/sh
# In debian:trixie, arm64: the Adreno 4xx Vulkan driver built against glibc, put in /opt/fd4vk of this
# very container, with the libraries ARMSX2's Linux build loads. The container is then the root folder.
# /src the Mesa source (already patched)
set -eu
export DEBIAN_FRONTEND=noninteractive
apt-get update -qq
RUN="libcurl4t64 libudev1 libdbus-1-3 libstdc++6 zlib1g libvulkan1 libwayland-client0 libwayland-cursor0 libwayland-egl1
	libxkbcommon0 libdecor-0-0 libegl1 libgles2 libgl1-mesa-dri libasound2t64 libpulse0 ca-certificates libdrm2 libexpat1 libzstd1 mesa-vulkan-drivers
	libfontconfig1 libfreetype6 libharfbuzz0b libglx0 libopengl0 libx11-6 libx11-xcb1 libxcb1 libice6 libsm6 libgmp10
	libgpg-error0 libcom-err2 fonts-dejavu-core"
apt-get install -y -qq --no-install-recommends $RUN >/dev/null
apt-mark showmanual > /tmp/before
BUILD="build-essential meson ninja-build pkg-config python3-mako python3-yaml python3-packaging bison flex glslang-tools
	libdrm-dev libwayland-dev wayland-protocols libexpat1-dev zlib1g-dev libzstd-dev libelf-dev libarchive-dev libxml2-dev"
apt-get install -y -qq --no-install-recommends $BUILD >/dev/null
meson setup /b /src -Dc_args=-Dtypeof=__typeof__ --prefix=/opt/fd4vk --libdir=lib -Dbuildtype=release -Db_ndebug=true \
	-Dgallium-drivers= -Dvulkan-drivers=freedreno -Dfreedreno-vk-a4xx=true -Dfreedreno-kmds=msm -Dplatforms=wayland \
	-Dllvm=disabled -Dopengl=false -Dgles1=disabled -Dgles2=disabled -Degl=disabled -Dgbm=disabled -Dglx=disabled \
	-Dgallium-va=disabled -Dvalgrind=disabled -Dlibunwind=disabled -Dbuild-tests=false
ninja -C /b
ninja -C /b install >/dev/null
rm -rf /opt/fd4vk/include /opt/fd4vk/lib/pkgconfig
strip --strip-unneeded /opt/fd4vk/lib/*.so
mkdir -p /opt/fd4vk/share/vulkan/icd.d
echo '{ "file_format_version": "1.0.0", "ICD": { "library_path": "/opt/fd4vk/lib/libvulkan_freedreno.so", "api_version": "1.3.0" } }' \
	> /opt/fd4vk/share/vulkan/icd.d/freedreno_icd.aarch64.json
apt-get purge -y -qq --auto-remove $BUILD >/dev/null
apt-get clean; rm -rf /var/lib/apt/lists/* /b /usr/share/doc /usr/share/man
ldd /opt/fd4vk/lib/libvulkan_freedreno.so
! ldd /opt/fd4vk/lib/libvulkan_freedreno.so | grep -q "not found"
