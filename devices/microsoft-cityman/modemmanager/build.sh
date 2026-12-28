#!/bin/sh
# ModemManager as Alpine edge builds it, with the patches here. Runs in alpine:edge (aarch64).
set -e
apk add -q alpine-sdk bash-completion-dev dbus-dev elogind-dev gobject-introspection-dev libgudev-dev libmbim-dev \
	libqmi-dev linux-headers meson polkit-dev vala git patch
cd /src
patch -p1 < /k/no-dpm.patch
patch -p1 < /k/signal-reports-off.patch
meson setup --prefix=/usr --sysconfdir=/etc --localstatedir=/var --libexecdir=/usr/lib/ModemManager --buildtype=release \
	-Db_lto=true -Dbuiltin_plugins=true -Dsystemdsystemunitdir=no -Ddbus_policy_dir=/usr/share/dbus-1/system.d \
	-Dgtk_doc=false -Dpolkit=permissive -Dsystemd_journal=false -Dsystemd_suspend_resume=true -Dvapi=true . output
meson compile -C output
strip -o /out/ModemManager output/src/ModemManager
apk list -I 2>/dev/null | grep -E '^(libqmi|libmbim|glib)-[0-9]' > /out/built-with.txt
/out/ModemManager --version | head -1 >> /out/built-with.txt
cat /out/built-with.txt; cd /out; sha256sum ModemManager > SHA256SUMS
