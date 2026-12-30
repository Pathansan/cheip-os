#!/bin/sh
# PPSSPP with the SDL frontend, which has Vulkan (Alpine's package is the Qt one: OpenGL only).
# The video library is PPSSPP's own (FFmpeg 3.0): with Alpine's FFmpeg 7 a game's intro video
# looped for ever inside libavformat. Options as Alpine's APKBUILD otherwise. /out the result, /ccache the compiler cache.
set -eu
V=1.19.3
SUM=4c6af875cb3867bed8618fc289b5391fc49fbfcb884ccbc3fe7ad33b7cf3f2f538b3e4e6e01d5234dba12b64b2f1196c68f60c95d564286ca2e2626ffd9ecdaa
apk add -q --no-cache build-base ccache cmake samurai python3 glew-dev libzip-dev mesa-dev miniupnpc-dev sdl2-dev \
	sdl2_ttf-dev snappy-dev zlib-dev zstd-dev libpng-dev wayland-dev wayland-protocols libx11-dev libxext-dev xorgproto linux-headers xz bash git make
export CCACHE_DIR=/ccache CCACHE_MAXSIZE=1G
mkdir /s && cd /s
wget -q "https://github.com/hrydgard/ppsspp/releases/download/v$V/ppsspp-$V.tar.xz"
echo "$SUM  ppsspp-$V.tar.xz" | sha512sum -c -
tar -xJf "ppsspp-$V.tar.xz" && cd "ppsspp-$V"
# the commit PPSSPP 1.19.3 names as its ffmpeg submodule
F=82049cca2e4c1516ed00a77b502a21f91b7843f4
rm -rf ffmpeg && git init -q ffmpeg && git -C ffmpeg fetch -q --depth 1 https://github.com/hrydgard/ppsspp-ffmpeg "$F" && git -C ffmpeg checkout -q FETCH_HEAD
test "$(git -C ffmpeg rev-parse HEAD)" = "$F"
( cd ffmpeg
  rm -rf linux/aarch64
  # their script cross-compiles with glibc tools: build here, with this system's
  sed -i -e '/--enable-cross-compile/d' -e '/--extra-libs=/d' -e '/--arch=aarch64 \\/d' -e '/--cc=aarch64/d' -e '/--cross-prefix=aarch64/d' \
    -e 's/--nm=aarch64-linux-gnu-gcc-nm"/--cc=gcc"/' -e 's/-finline-limit=300 /-finline-limit=300 -Wno-incompatible-pointer-types -Wno-int-conversion -Wno-implicit-function-declaration /' \
    -e 's/^make install/make -j"$(nproc)" install/' linux_arm64.sh
  bash linux_arm64.sh > /tmp/ffmpeg.log 2>&1 || { tail -40 /tmp/ffmpeg.log; exit 1; }
  ls linux/aarch64/lib )
cmake -B /b -G Ninja -DCMAKE_INSTALL_PREFIX=/opt/ppsspp-vk -DCMAKE_BUILD_TYPE=Release -DCMAKE_POLICY_VERSION_MINIMUM=3.5 \
	-DUSE_DISCORD=OFF -DUSE_SYSTEM_FFMPEG=OFF -DUSE_SYSTEM_LIBPNG=ON -DUSE_SYSTEM_LIBSDL2=ON -DUSE_SYSTEM_LIBZIP=ON \
	-DUSE_SYSTEM_MINIUPNPC=ON -DUSE_SYSTEM_SNAPPY=ON -DUSE_SYSTEM_ZSTD=ON -DUSING_QT_UI=OFF -DUSING_GLES2=ON -DUSING_EGL=ON \
	-DUSE_WAYLAND_WSI=ON -Wno-dev
cmake --build /b
DESTDIR=/d cmake --install /b >/dev/null
find /d/opt/ppsspp-vk/bin -type f -exec strip --strip-unneeded {} + 2>/dev/null || true
find /d -maxdepth 4
tar -C /d -cf - opt | gzip -9 > /out/ppsspp-vk.tar.gz
sha256sum /out/ppsspp-vk.tar.gz; ccache -s
