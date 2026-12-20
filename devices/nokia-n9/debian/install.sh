#!/bin/sh
# Puts the N9's settings and the Cheip OS session into a Debian armhf system
# made by debootstrap. The shell itself and the kernel modules come separately
# (.github/workflows/build-nokia-n9-glibc.yml).
#
#   sudo sh devices/nokia-n9/debian/install.sh ROOT
set -eu
ROOT=${1:?usage: install.sh ROOT}
[ -x "$ROOT/usr/bin/dpkg" ] || { echo "$ROOT is not a Debian system" >&2; exit 1; }
cd "$(dirname "$0")/.."
put() { install -Dm"$1" "$2" "$ROOT$3"; }

# the phone's own settings, shared with the postmarketOS image. Not
# files/shell.env: it asks for the linuxkms backend, which this build of the
# shell (X11) does not have
put 644 files/91-n9-backlight.rules /etc/udev/rules.d/91-n9-backlight.rules
put 644 files/92-n9-torch.rules /etc/udev/rules.d/92-n9-torch.rules
put 644 files/modules-load-nokia-n9.conf /etc/modules-load.d/nokia-n9.conf
put 644 files/modprobe-nokia-n9.conf /etc/modprobe.d/nokia-n9.conf
put 644 ucm2/N950.conf /usr/share/alsa/ucm2/conf.d/N950/N950.conf
put 644 ucm2/Nokia/N950/HiFi.conf /usr/share/alsa/ucm2/Nokia/N950/HiFi.conf
put 644 ucm2/Nokia/N950/VoiceCall.conf /usr/share/alsa/ucm2/Nokia/N950/VoiceCall.conf

# session, USB network, start counter
put 755 debian/cheip-session-x11 /usr/libexec/cheip/cheip-session-x11
put 755 debian/n9-usb0 /usr/libexec/cheip/n9-usb0
put 755 debian/n9-boot-ok /usr/libexec/cheip/n9-boot-ok
put 644 debian/openbox-rc.xml /etc/cheip/openbox-rc.xml
put 644 debian/10-n9-display.conf /etc/X11/xorg.conf.d/10-n9-display.conf
for u in cheip-xorg cheip-shell n9-usb0 n9-boot-ok; do
	put 644 "debian/$u.service" "/etc/systemd/system/$u.service"
done
systemctl --root="$ROOT" enable cheip-xorg cheip-shell n9-usb0 n9-boot-ok
install -d "$ROOT/var/lib/n9" "$ROOT/var/lib/cheip"

# the kernel feeds the watchdogs: systemd must not open them
install -d "$ROOT/etc/systemd/system.conf.d"
printf '[Manager]\nRuntimeWatchdogSec=off\n' > "$ROOT/etc/systemd/system.conf.d/10-watchdog.conf"
echo nokia-n9 > "$ROOT/etc/hostname"
printf '127.0.0.1 localhost\n127.0.1.1 nokia-n9\n' > "$ROOT/etc/hosts"

# SSH: test passwords (README), host keys made on the phone, none shipped
install -d "$ROOT/etc/ssh/sshd_config.d"
printf 'PermitRootLogin yes\nPasswordAuthentication yes\n' > "$ROOT/etc/ssh/sshd_config.d/10-n9.conf"
put 644 debian/10-n9-hostkeys.conf /etc/systemd/system/ssh.service.d/10-n9-hostkeys.conf
rm -f "$ROOT"/etc/ssh/ssh_host_*
# same for the machine id: empty, systemd fills it in
: > "$ROOT/etc/machine-id"
rm -f "$ROOT/var/lib/dbus/machine-id"
