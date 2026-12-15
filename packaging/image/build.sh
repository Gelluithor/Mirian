#!/bin/sh
# Builds a Mirian OS disk image: an official base system with Mirian installed,
# ready to write to a disk or an SD card.
#
#   sudo packaging/image/build.sh <pc|rpi> <mirian .deb> <output .img.xz>
#
#   pc   Debian 13 for 64-bit PCs (amd64; BIOS and UEFI), from cloud.debian.org
#   rpi  Raspberry Pi OS Lite (Debian 13, arm64) for Raspberry Pi 4 and 5
#
# The base image is downloaded and checked against the hash pinned below before
# anything is unpacked; a different file stops the build. The .deb must be the
# one from the same release (amd64 for pc, arm64 for rpi). Runs on Linux as
# root (loop devices, mount, chroot); the rpi image needs qemu-user-static with
# binfmt support on an amd64 host. Nothing of the build machine ends up in the
# image: machine-id, SSH host keys, TLS certificate and setup code are created
# on the first boot of each device.
set -eu

target="${1:?target: pc or rpi}"
deb="${2:?the Mirian .deb}"
out="${3:?the output .img.xz}"
here="$(cd "$(dirname "$0")" && pwd)"

case "$target" in
pc)
	base_url=https://cloud.debian.org/images/cloud/trixie/20261209-2687/debian-13-generic-amd64-20261209-2687.tar.xz
	base_hash=f22022cef3b4f1d10ccbb4930833bf59413145a4a4b06ef0fdbafbd74d5fc65171f6d4e4811cc5be414711f54dad883b773185f51e3eea14815870b217684625
	hash_tool=sha512sum
	root_part=1
	boot_part=
	;;
rpi)
	base_url=https://downloads.raspberrypi.com/raspios_lite_arm64/images/raspios_lite_arm64-2026-12-11/2026-12-11-raspios-trixie-arm64-lite.img.xz
	base_hash=90ecad90745ae6eaaed5d3ae1641496ad076d77a9117a752ed98afbbd6ad92d4
	hash_tool=sha256sum
	root_part=2
	boot_part=1
	;;
*)
	echo "build.sh: unknown target $target (pc or rpi)" >&2
	exit 1
	;;
esac
[ "$(id -u)" = 0 ] || { echo "build.sh: run as root" >&2; exit 1; }
[ -f "$deb" ] || { echo "build.sh: $deb does not exist" >&2; exit 1; }

work="$(mktemp -d)"
mnt="$work/root"
loop=""
unmount() {
	for dir in dev/pts dev proc sys boot/firmware; do
		if mountpoint -q "$mnt/$dir" 2>/dev/null; then umount "$mnt/$dir" || umount -l "$mnt/$dir"; fi
	done
	if mountpoint -q "$mnt" 2>/dev/null; then umount "$mnt" || umount -l "$mnt"; fi
	if [ -n "$loop" ]; then losetup -d "$loop" || :; fi
	loop=""
}
cleanup() {
	set +e
	unmount
	rm -rf "$work"
}
trap cleanup EXIT INT TERM

echo "downloading $base_url"
base="$work/base.xz"
curl -fsSL --retry 3 -o "$base" "$base_url"
echo "$base_hash  $base" | "$hash_tool" -c --quiet - ||
	{ echo "build.sh: the base image does not match the pinned hash" >&2; exit 1; }

image="$work/disk.img"
case "$target" in
pc)
	tar -xJf "$base" -C "$work" disk.raw
	mv "$work/disk.raw" "$image"
	;;
rpi) xz -dc "$base" >"$image" ;;
esac
rm -f "$base"

loop="$(losetup -Pf --show "$image")"
udevadm settle 2>/dev/null || :
mkdir -p "$mnt"
mount "${loop}p${root_part}" "$mnt"
if [ -n "$boot_part" ]; then mount "${loop}p${boot_part}" "$mnt/boot/firmware"; fi
for dir in dev dev/pts proc sys; do mount --bind "/$dir" "$mnt/$dir"; done

# Name resolution for apt inside the chroot; the image's own file comes back below.
resolv="$mnt/etc/resolv.conf"
if [ -e "$resolv" ] || [ -L "$resolv" ]; then mv "$resolv" "$work/resolv.conf.image"; fi
cat /etc/resolv.conf >"$resolv"
# Services must not start inside the build.
printf '#!/bin/sh\nexit 101\n' >"$mnt/usr/sbin/policy-rc.d"
chmod 0755 "$mnt/usr/sbin/policy-rc.d"

cp "$deb" "$mnt/tmp/mirian.deb"
in_image() {
	chroot "$mnt" /usr/bin/env -i PATH=/usr/sbin:/usr/bin:/sbin:/bin \
		DEBIAN_FRONTEND=noninteractive LC_ALL=C "$@"
}
in_image apt-get update -q
in_image apt-get install -y -q --no-install-recommends /tmp/mirian.deb avahi-daemon
in_image systemctl enable mirian-helper.service mirian.service avahi-daemon.service
rm -f "$mnt/tmp/mirian.deb"

# How to reach Mirian, on the screen (and for the Raspberry Pi on its boot partition).
install -D -m 0755 "$here/console.sh" "$mnt/usr/lib/mirian-image/console.sh"
install -m 0644 "$here/mirian-console.service" "$here/mirian-console.path" \
	"$mnt/etc/systemd/system/"
in_image systemctl enable mirian-console.service mirian-console.path

printf 'mirian\n' >"$mnt/etc/hostname"
sed -i '/^127\.0\.1\.1/d' "$mnt/etc/hosts"
printf '127.0.1.1\tmirian\n' >>"$mnt/etc/hosts"

if [ "$target" = pc ]; then
	# cloud-init only grows the disk and creates SSH host keys: no cloud to ask,
	# no default user, and the name stays "mirian".
	cat >"$mnt/etc/cloud/cloud.cfg.d/90-mirian.cfg" <<-'EOF'
		datasource_list: [ None ]
		preserve_hostname: true
		users: []
		ssh_pwauth: true
	EOF
	# One administrator, who chooses a password at the first login on the
	# screen (SSH refuses the empty password until then).
	in_image useradd --create-home --shell /bin/bash --groups sudo \
		--comment "Mirian administrator" admin
	in_image passwd --delete admin
	in_image chage --lastday 0 admin
fi

# Leave nothing of this build behind.
in_image apt-get clean
rm -rf "$mnt"/var/lib/apt/lists/* "$mnt"/tmp/* "$mnt/usr/sbin/policy-rc.d"
rm -f "$resolv"
if [ -e "$work/resolv.conf.image" ] || [ -L "$work/resolv.conf.image" ]; then
	mv "$work/resolv.conf.image" "$resolv"
fi
: >"$mnt/etc/machine-id"
rm -f "$mnt/var/lib/dbus/machine-id"
rm -rf "$mnt/var/lib/mirian" "$mnt/var/lib/mirian-helper"
if [ "$target" = pc ] && ls "$mnt"/etc/ssh/ssh_host_*_key >/dev/null 2>&1; then
	echo "build.sh: SSH host keys in the image" >&2
	exit 1
fi

sync
unmount

mkdir -p "$(dirname "$out")"
echo "compressing $out"
xz -T0 -6 -c "$image" >"$out"
ls -l "$out"
