#!/bin/sh
# In alpine:edge, arm64: the two packages and their signed index.
# /in the build results, /k this folder, /key the signing key, /out the repository
set -eu
apk add -q --no-cache alpine-sdk zstd tar
cp /k/cheip-apps.rsa.pub /etc/apk/keys/
mkdir -p /w/apps && cp -r /k/ppsspp-cheip /k/armsx2-cheip /w/apps/
export PACKAGER="Pathansan" PACKAGER_PRIVKEY=/key/cheip-apps.rsa REPODEST=/out SRCDEST=/tmp/src
cp /k/cheip-apps.rsa.pub /key/cheip-apps.rsa.pub
for p in ppsspp-cheip armsx2-cheip; do (cd /w/apps/$p && abuild -F checksum && abuild -F -r); done
ls -l /out/apps/aarch64
