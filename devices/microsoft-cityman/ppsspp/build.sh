#!/bin/sh
# PPSSPP with the SDL frontend, which has Vulkan (Alpine's package is the Qt one: OpenGL only).
# Options as Alpine's APKBUILD otherwise. /out the result, /ccache the compiler cache.
set -eu
V=1.19.3
SUM=4c6af875cb3867bed8618fc289b5391fc49fbfcb884ccbc3fe7ad33b7cf3f2f538b3e4e6e01d5234dba12b64b2f1196c68f60c95d564286ca2e2626ffd9ecdaa
apk add -q --no-cache build-base ccache cmake samurai python3 ffmpeg7-dev glew-dev libzip-dev mesa-dev miniupnpc-dev sdl2-dev \
	sdl2_ttf-dev snappy-dev zlib-dev zstd-dev libpng-dev wayland-dev wayland-protocols libx11-dev libxext-dev xorgproto linux-headers xz
export CCACHE_DIR=/ccache CCACHE_MAXSIZE=1G
mkdir /s && cd /s
wget -q "https://github.com/hrydgard/ppsspp/releases/download/v$V/ppsspp-$V.tar.xz"
echo "$SUM  ppsspp-$V.tar.xz" | sha512sum -c -
tar -xJf "ppsspp-$V.tar.xz" && cd "ppsspp-$V"
cmake -B /b -G Ninja -DCMAKE_INSTALL_PREFIX=/opt/ppsspp-vk -DCMAKE_BUILD_TYPE=Release -DCMAKE_POLICY_VERSION_MINIMUM=3.5 \
	-DUSE_DISCORD=OFF -DUSE_SYSTEM_FFMPEG=ON -DUSE_SYSTEM_LIBPNG=ON -DUSE_SYSTEM_LIBSDL2=ON -DUSE_SYSTEM_LIBZIP=ON \
	-DUSE_SYSTEM_MINIUPNPC=ON -DUSE_SYSTEM_SNAPPY=ON -DUSE_SYSTEM_ZSTD=ON -DUSING_QT_UI=OFF -DUSING_GLES2=ON -DUSING_EGL=ON \
	-DUSE_WAYLAND_WSI=ON -Wno-dev
cmake --build /b
DESTDIR=/d cmake --install /b >/dev/null
find /d/opt/ppsspp-vk/bin -type f -exec strip --strip-unneeded {} + 2>/dev/null || true
find /d -maxdepth 4
tar -C /d -cf - opt | gzip -9 > /out/ppsspp-vk.tar.gz
sha256sum /out/ppsspp-vk.tar.gz; ccache -s
