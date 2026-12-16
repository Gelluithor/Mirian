#!/bin/sh
# Tests install.sh and the installation wizard in a systemd container:
#
#   scripts/container-test/run.sh <image> <dist-dir> [--electrs]
#
# or, with --packages, the .deb / .rpm package from <dist-dir> instead: install,
# reinstall (the upgrade path), remove.
#
# <dist-dir> holds mirian-<tag>-<target>.tar.gz and SHA256SUMS for this
# machine's architecture. The container installs Mirian with install.sh,
# creates the account through the API and installs a regtest node with the
# wizard: the real Bitcoin Core release from bitcoincore.org, verified against
# the pinned builder keys, and with --electrs the real Rust toolchain and an
# electrs build. Regtest only, never mainnet. KEEP=1 keeps the container.
set -eu

image="${1:?image, like debian:12}"
dist="${2:?directory with the release archive and SHA256SUMS}"
electrs="${3:-}"
here="$(cd "$(dirname "$0")" && pwd)"
root="$(cd "$here/../.." && pwd)"
tag="mirian-test-$(printf '%s' "$image" | tr -c 'a-z0-9' '-')"
name="${tag}-$$"

# Docker Hub images come through Google's mirror when it has them: Docker Hub
# limits anonymous pulls from shared CI runners (429 Too Many Requests).
base="$image"
case "$image" in
*/*)
	case "${image%%/*}" in
	*.* | *:* | localhost) mirrored="" ;; # already names a registry
	*) mirrored="mirror.gcr.io/$image" ;;
	esac
	;;
*) mirrored="mirror.gcr.io/library/$image" ;;
esac
if [ -n "$mirrored" ] && docker pull -q "$mirrored" >/dev/null 2>&1; then
	base="$mirrored"
fi

# Quiet unless the build fails; then show why (apt or dnf output included).
build_log="$(mktemp)"
if ! docker build --progress=plain --build-arg "IMAGE=$base" -t "$tag" "$here" >"$build_log" 2>&1; then
	tail -n 60 "$build_log" >&2
	exit 1
fi
rm -f "$build_log"
cleanup() {
	if [ "${KEEP:-}" != 1 ]; then docker rm -f "$name" >/dev/null 2>&1 || true; fi
}
trap cleanup EXIT
docker run -d --name "$name" --privileged --cgroupns=host \
	-v /sys/fs/cgroup:/sys/fs/cgroup:rw --tmpfs /run --tmpfs /run/lock \
	"$tag" >/dev/null

# Wait for systemd.
for _ in $(seq 1 60); do
	state="$(docker exec "$name" systemctl is-system-running 2>/dev/null || true)"
	case "$state" in running | degraded) break ;; esac
	sleep 1
done

docker exec "$name" mkdir -p /dist
docker cp "$dist/." "$name:/dist/"
docker cp "$root/packaging/install.sh" "$name:/install.sh"
docker cp "$here/wizard.sh" "$name:/wizard.sh"

if [ "$electrs" = --packages ]; then
	echo "== $image: package"
	docker exec "$name" sh -c '
		set -e
		if command -v apt-get >/dev/null; then
			apt-get install -y /dist/*.deb
		else
			dnf install -y /dist/*.rpm
		fi'
	healthy() {
		for _ in $(seq 1 30); do
			if docker exec "$name" curl -fsk https://127.0.0.1:8443/api/health >/dev/null 2>&1; then
				return 0
			fi
			sleep 1
		done
		echo "the panel did not answer"
		docker exec "$name" journalctl -u mirian -u mirian-helper --no-pager | tail -40
		return 1
	}
	healthy
	docker exec "$name" sh -c '
		set -e
		test -x /usr/bin/mirian && test -x /usr/bin/mirian-helper
		systemctl is-active --quiet mirian-helper.service
		test -S /run/mirian-helper/helper.sock
		id -nG mirian | grep -qw bitcoin
		test -s /var/lib/mirian/setup-code
		test "$(stat -c %U:%a /etc/mirian/helper.toml)" = root:644
		test -f /usr/share/polkit-1/rules.d/50-mirian.rules
		echo "# changed by the test" >>/etc/mirian/helper.toml'
	echo "== $image: package again (upgrade path)"
	docker exec "$name" sh -c '
		set -e
		if command -v apt-get >/dev/null; then
			apt-get install -y --reinstall /dist/*.deb
		else
			dnf reinstall -y /dist/*.rpm
		fi
		grep -q "changed by the test" /etc/mirian/helper.toml' >/dev/null
	healthy
	echo "== $image: remove"
	docker exec "$name" sh -c '
		set -e
		if command -v apt-get >/dev/null; then
			apt-get remove -y mirian
		else
			dnf remove -y mirian
		fi
		if systemctl is-active --quiet mirian.service; then echo "still running"; exit 1; fi
		test ! -e /usr/bin/mirian
		test -d /var/lib/mirian' >/dev/null
	echo "== $image: passed"
	exit 0
fi

echo "== $image: install.sh"
docker exec "$name" sh /install.sh --from /dist
echo "== $image: install.sh again (upgrade path)"
docker exec "$name" sh /install.sh --from /dist >/dev/null
echo "== $image: a damaged archive is refused"
docker exec "$name" sh -c '
	mkdir -p /bad && cp /dist/* /bad/
	for f in /bad/*.tar.gz; do printf x >>"$f"; done
	if sh /install.sh --from /bad 2>/bad/err; then echo "accepted a damaged archive"; exit 1; fi
	grep -q "checksum mismatch" /bad/err'
echo "== $image: wizard"
docker exec "$name" sh /wizard.sh $electrs
echo "== $image: passed"
