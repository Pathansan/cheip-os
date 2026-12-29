#!/bin/sh
# Signs an update folder and writes its index. Runs where abuild and apk are
# (the release's chroot, or an Alpine container for the trial).
#
#   sign_ota.sh FOLDER PRIVATE_KEY
#
# A device package comes here in two parts, NAME.control and NAME.data
# (tools/device_packages.py unsign). An .apk's signature covers the control
# part only: abuild-sign on the whole .apk gives a "BAD signature" and no
# index at all (0.6.44).
set -e
cd "$1"
key="$2"
for c in cheip-device-*.control; do
	[ -f "$c" ] || continue
	n="${c%.control}"
	if abuild-sign -q -k "$key" "$c" && cat "$c" "$n.data" > "$n.apk" && apk verify "$n.apk"; then
		echo "$n.apk signed"
	else
		echo "::warning::$n could not be signed: left out"
		rm -f "$n.apk"
	fi
	rm -f "$c" "$n.data"
done
apk index --allow-untrusted -o APKINDEX.tar.gz ./*.apk
abuild-sign -k "$key" APKINDEX.tar.gz
