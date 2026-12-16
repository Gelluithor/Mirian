#!/bin/sh
# Installs what building and testing an image needs on a GitHub Actions Ubuntu
# runner (pc on amd64, rpi on arm64), and lets QEMU use KVM.
#
#   packaging/image/ci-tools.sh <pc|rpi>
set -eu
target="${1:?target: pc or rpi}"
sudo apt-get update -q
case "$target" in
pc)
	sudo apt-get install -y -q qemu-system-x86 xz-utils
	echo 'KERNEL=="kvm", GROUP="kvm", MODE="0666", OPTIONS+="static_node=kvm"' |
		sudo tee /etc/udev/rules.d/99-kvm.rules >/dev/null
	sudo udevadm control --reload-rules
	sudo udevadm trigger --name-match=kvm
	;;
rpi) sudo apt-get install -y -q systemd-container xz-utils file ;;
*)
	echo "ci-tools.sh: unknown target $target" >&2
	exit 1
	;;
esac
