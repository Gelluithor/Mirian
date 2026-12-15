#!/bin/sh
# Checks a Mirian OS rpi image on an arm64 Linux machine (as root): the files
# are in place, nothing of the build machine was left behind, and booted as a
# container (systemd-nspawn) the system starts Mirian, which answers on port
# 8443 and puts its setup code on the console and the boot partition.
#
#   sudo packaging/image/test-rpi.sh <mirian-…-rpi-arm64.img.xz>
set -eu
image_xz="${1:?the rpi image (.img.xz)}"
work="$(mktemp -d)"
mnt="$work/root"
loop=""
machine=mirian-image-test
finish() {
	status=$?
	machinectl terminate "$machine" >/dev/null 2>&1 || :
	sleep 2
	if [ "$status" != 0 ] && [ -f "$work/boot.log" ]; then
		echo "--- container console (last 60 lines)"
		tail -60 "$work/boot.log"
	fi
	if mountpoint -q "$mnt/boot/firmware" 2>/dev/null; then umount "$mnt/boot/firmware" || :; fi
	if mountpoint -q "$mnt" 2>/dev/null; then umount "$mnt" || umount -l "$mnt" || :; fi
	if [ -n "$loop" ]; then losetup -d "$loop" || :; fi
	rm -rf "$work"
}
trap finish EXIT

xz -dc "$image_xz" >"$work/disk.img"
loop="$(losetup -Pf --show "$work/disk.img")"
udevadm settle 2>/dev/null || :
mkdir -p "$mnt"
mount "${loop}p2" "$mnt"
mount "${loop}p1" "$mnt/boot/firmware"

fail() {
	echo "image check: $*" >&2
	exit 1
}
file "$mnt/usr/bin/mirian" | grep -q 'ARM aarch64' || fail "mirian is not an arm64 program"
for unit in mirian.service mirian-helper.service mirian-console.service avahi-daemon.service; do
	[ -L "$mnt/etc/systemd/system/multi-user.target.wants/$unit" ] || fail "$unit is not enabled"
done
[ "$(cat "$mnt/etc/hostname")" = mirian ] || fail "the host name is not mirian"
[ ! -s "$mnt/etc/machine-id" ] || fail "the image has a machine-id"
[ ! -e "$mnt/var/lib/mirian" ] || fail "the image has panel data"
[ ! -e "$mnt/usr/sbin/policy-rc.d" ] || fail "policy-rc.d was left behind"
echo "files are in place"

# Boot it. The container shares this machine's network, so port 8443 is local.
systemd-nspawn --quiet --boot --machine "$machine" --directory "$mnt" \
	--bind "$mnt/boot/firmware:/boot/firmware" >"$work/boot.log" 2>&1 &
up=no
for _ in $(seq 1 90); do
	if curl -fsk --max-time 5 https://127.0.0.1:8443/api/health >/dev/null; then
		up=yes
		break
	fi
	sleep 2
done
[ "$up" = yes ] || fail "the panel did not answer"
echo "the panel answers"
ok=no
for _ in $(seq 1 30); do
	if grep -q 'Mirian setup code: [A-Z0-9]' "$mnt/boot/firmware/mirian-setup-code.txt" 2>/dev/null; then
		ok=yes
		break
	fi
	sleep 2
done
[ "$ok" = yes ] || fail "the boot partition has no setup code"
systemd-run --machine "$machine" --wait --quiet --pipe \
	/bin/grep -q 'Setup code: [A-Z0-9]' /run/issue.d/50-mirian.issue ||
	fail "the console shows no setup code"
echo "the setup code is on the console and the boot partition: Mirian OS works"
