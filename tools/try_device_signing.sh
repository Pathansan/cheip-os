#!/bin/bash
# Signs the device packages the way the release does, with a throwaway key in
# an Alpine container, then takes each one from that repository the way a
# phone does. Fails if one does not come through.
#
#   try_device_signing.sh device-packages/     (needs docker)
set -e
here="$(cd "$(dirname "$0")" && pwd)"
src="$(cd "$1" && pwd)"
t="$(mktemp -d)"
for arch in armv7 aarch64; do
  mkdir -p "$t/$arch"
  for f in "$src/$arch"/cheip-device-*.apk; do
    [ -f "$f" ] || continue
    code=$(basename "$f" | sed -E 's/^cheip-device-(.*)-[0-9][^-]*-r[0-9]+\.apk$/\1/')
    # a refused one is left out of the release too, with its reason in the log
    python3 "$here/device_packages.py" unsign "$f" "$t/$arch/$(basename "$f" .apk)" "$code" || echo "::warning::$(basename "$f") refused"
  done
done
cp "$here/sign_ota.sh" "$t/"
docker run --rm -v "$t:/w" alpine:edge sh -ec '
  apk add -q abuild openssl
  openssl genrsa -out /tmp/trial.rsa 2048 2>/dev/null
  openssl rsa -in /tmp/trial.rsa -pubout -out /etc/apk/keys/trial.rsa.pub 2>/dev/null
  cp /etc/apk/keys/trial.rsa.pub /tmp/trial.rsa.pub
  for arch in armv7 aarch64; do
    want=$(ls /w/$arch/*.control 2>/dev/null | sed "s,.*/,,; s,\.control$,," )
    [ -n "$want" ] || continue
    sh /w/sign_ota.sh /w/$arch /tmp/trial.rsa
    mkdir -p /w/noarch /tmp/root/$arch/etc/apk /tmp/got
    cp /w/$arch/cheip-device-*.apk /w/noarch/
    apk --root /tmp/root/$arch --arch $arch --initdb --no-network add -q >/dev/null 2>&1 || true
    cp -r /etc/apk/keys /tmp/root/$arch/etc/apk/
    for n in $want; do
      name=${n%-*-r*}
      apk --root /tmp/root/$arch --arch $arch --repositories-file /dev/null -X /w fetch -o /tmp/got "$name"
      test -s "/tmp/got/$n.apk"
      echo "::notice::$n ($arch): signed and fetched"
    done
  done'
sudo rm -rf "$t" 2>/dev/null || rm -rf "$t"
