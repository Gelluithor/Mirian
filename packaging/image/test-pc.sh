#!/bin/sh
# Boots a Mirian OS pc image in QEMU like a fresh PC and checks what the owner
# sees: the panel answers on port 8443, the screen (here the serial console)
# shows the setup code, and that code really opens the first-run setup.
#
#   packaging/image/test-pc.sh <mirian-…-pc-amd64.img.xz>
set -eu
image_xz="${1:?the pc image (.img.xz)}"
work="$(mktemp -d)"
pid=""
finish() {
	status=$?
	if [ -n "$pid" ]; then kill "$pid" 2>/dev/null || :; fi
	if [ "$status" != 0 ] && [ -f "$work/serial.log" ]; then
		echo "--- serial console (last 80 lines)"
		tail -80 "$work/serial.log" | tr -d '\r' | sed 's/\x1b\[[0-9;?]*[a-zA-Z]//g'
	fi
	rm -rf "$work"
}
trap finish EXIT

xz -dc "$image_xz" >"$work/disk.img"
# A disk larger than the image, like a real one: the root file system grows.
truncate -s 16G "$work/disk.img"
accel=tcg
if [ -w /dev/kvm ]; then accel=kvm; fi
echo "booting with $accel"
qemu-system-x86_64 -accel "$accel" -m 2048 -smp 2 \
	-drive "file=$work/disk.img,format=raw,if=virtio" \
	-nic user,model=virtio-net-pci,hostfwd=tcp:127.0.0.1:18443-:8443 \
	-serial "file:$work/serial.log" -display none \
	-daemonize -pidfile "$work/qemu.pid"
pid="$(cat "$work/qemu.pid")"

api=https://127.0.0.1:18443/api
up=no
for _ in $(seq 1 120); do
	if health="$(curl -fsk --max-time 5 "$api/health")"; then up=yes; break; fi
	sleep 5
done
[ "$up" = yes ] || { echo "the panel did not answer"; exit 1; }
echo "health: $health"

code=""
for _ in $(seq 1 60); do
	code="$(tr -d '\r' <"$work/serial.log" | grep -ao 'Setup code: [A-Z0-9-]*' | tail -1 | cut -d' ' -f3)"
	[ -n "$code" ] && break
	sleep 5
done
[ -n "$code" ] || { echo "the console shows no setup code"; exit 1; }
echo "console shows the setup code"
tr -d '\r' <"$work/serial.log" | grep -aq 'https://mirian.local:8443' ||
	{ echo "the console shows no address"; exit 1; }

answer="$(curl -fsk -X POST -H 'x-mirian-csrf: 1' -H 'content-type: application/json' \
	-d "{\"code\":\"$code\"}" "$api/setup/verify")"
echo "$answer" | grep -q '"setup_token"' || { echo "the code was refused: $answer"; exit 1; }
echo "the code from the screen opens the setup: Mirian OS works"
