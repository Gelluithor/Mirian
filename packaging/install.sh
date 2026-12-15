#!/bin/sh
# Installs Mirian on a Linux server with systemd:
#
#   curl -fsSL https://github.com/Gelluithor/Mirian/releases/latest/download/install.sh | sudo sh
#
# Downloads the release for this machine, checks it against the release's
# SHA256SUMS, installs mirian and mirian-helper to /usr/local/bin, creates
# the "mirian" account (and the "bitcoin" and "electrs" groups the node will
# use), installs the systemd units, the polkit rule and /etc/mirian/helper.toml,
# and starts both services. Running it again upgrades the binaries and keeps the
# configuration.
#
# Options (with curl ... | sudo sh -s -- <options>):
#   --version <tag>   install this release (default: the latest)
#   --from <dir>      use mirian-<tag>-<target>.tar.gz and SHA256SUMS from <dir>
#                     instead of downloading them
#   --sha256 <hash>   also require the archive to have this SHA-256 (from a source
#                     you trust more than the download, such as the release page)
#   --no-start        install, but do not enable or start the services
#
# Nothing here opens router ports; the panel listens on port 8443 (HTTPS).

set -eu

REPO="${MIRIAN_REPO:-Gelluithor/Mirian}"
PREFIX=/usr/local/bin

say() { printf '%s\n' "$*"; }
fail() {
	printf 'mirian install: %s\n' "$*" >&2
	exit 1
}

# Everything runs from main, so a download cut short never runs half a script.
main() {
	version=""
	from=""
	expected=""
	start=yes
	while [ $# -gt 0 ]; do
		case "$1" in
		--version)
			[ $# -ge 2 ] || fail "--version needs a tag"
			version="$2"
			shift 2
			;;
		--from)
			[ $# -ge 2 ] || fail "--from needs a directory"
			from="$2"
			shift 2
			;;
		--sha256)
			[ $# -ge 2 ] || fail "--sha256 needs a hash"
			expected="$2"
			shift 2
			;;
		--no-start)
			start=no
			shift
			;;
		*) fail "unknown option $1 (options: --version, --from, --sha256, --no-start)" ;;
		esac
	done
	case "$version" in
	"" | v[0-9]*) ;;
	*) fail "a release tag looks like v0.1.0" ;;
	esac
	case "$version" in *[!A-Za-z0-9.-]*) fail "invalid release tag $version" ;; esac

	[ "$(id -u)" -eq 0 ] || fail "run as root (for example: curl ... | sudo sh)"
	[ "$(uname -s)" = Linux ] || fail "Mirian runs on Linux only"
	[ -d /run/systemd/system ] || fail "systemd is not running on this machine"
	for tool in sha256sum tar install useradd groupadd usermod getent systemctl; do
		command -v "$tool" >/dev/null 2>&1 || fail "$tool is missing"
	done

	case "$(uname -m)" in
	x86_64 | amd64) target=x86_64-unknown-linux-musl ;;
	aarch64 | arm64) target=aarch64-unknown-linux-musl ;;
	*) fail "unsupported processor $(uname -m) (x86_64 and aarch64 are supported)" ;;
	esac

	work="$(mktemp -d)"
	trap 'rm -rf "$work"' EXIT
	trap 'exit 1' INT TERM

	if [ -n "$from" ]; then
		[ -d "$from" ] || fail "$from is not a directory"
		if [ -z "$version" ]; then
			count="$(find "$from" -maxdepth 1 -name "mirian-v*-${target}.tar.gz" | wc -l)"
			[ "$count" -eq 1 ] || fail "expected one mirian-*-${target}.tar.gz in $from (found $count); pick one with --version"
			name="$(basename "$(find "$from" -maxdepth 1 -name "mirian-v*-${target}.tar.gz")" .tar.gz)"
		else
			name="mirian-${version}-${target}"
		fi
		[ -f "$from/$name.tar.gz" ] || fail "$from/$name.tar.gz is missing"
		[ -f "$from/SHA256SUMS" ] || fail "$from/SHA256SUMS is missing"
		cp "$from/$name.tar.gz" "$from/SHA256SUMS" "$work/"
	else
		command -v curl >/dev/null 2>&1 || fail "curl is missing"
		if [ -z "$version" ]; then
			# The latest release redirects to .../releases/tag/<tag>.
			url="$(curl -fsSL --proto '=https' -o /dev/null -w '%{url_effective}' \
				"https://github.com/${REPO}/releases/latest")" || fail "cannot reach GitHub"
			version="${url##*/}"
			case "$version" in
			v[0-9]*) ;;
			*) fail "no release found" ;;
			esac
			case "$version" in *[!A-Za-z0-9.-]*) fail "unexpected release tag" ;; esac
		fi
		name="mirian-${version}-${target}"
		base="https://github.com/${REPO}/releases/download/${version}"
		say "Downloading Mirian ${version} for ${target}..."
		curl -fsSL --proto '=https' --tlsv1.2 -o "$work/$name.tar.gz" "$base/$name.tar.gz" ||
			fail "downloading $name.tar.gz failed"
		curl -fsSL --proto '=https' --tlsv1.2 -o "$work/SHA256SUMS" "$base/SHA256SUMS" ||
			fail "downloading SHA256SUMS failed"
	fi

	# Verify before unpacking anything.
	line="$(grep -E "^[0-9a-f]{64} [ *]${name}\.tar\.gz\$" "$work/SHA256SUMS" || true)"
	[ -n "$line" ] || fail "SHA256SUMS does not list $name.tar.gz"
	(cd "$work" && printf '%s\n' "$line" | sha256sum -c --status) ||
		fail "checksum mismatch for $name.tar.gz: the download is damaged or was altered"
	if [ -n "$expected" ]; then
		actual="$(sha256sum "$work/$name.tar.gz" | cut -d' ' -f1)"
		[ "$actual" = "$expected" ] || fail "$name.tar.gz does not have the SHA-256 given with --sha256"
	fi
	say "Checksum verified: $name.tar.gz"

	tar -xzf "$work/$name.tar.gz" -C "$work" --no-same-owner
	src="$work/$name"
	for file in mirian mirian-helper packaging/helper.toml \
		packaging/systemd/mirian.service packaging/systemd/mirian-helper.service \
		packaging/polkit/50-mirian.rules; do
		[ -f "$src/$file" ] || fail "the archive has no $file"
	done

	# Accounts: the panel runs as "mirian"; it reads the node's RPC cookie
	# through the "bitcoin" group, electrs' files through "electrs" and logs
	# through "systemd-journal". The helper creates the bitcoin and electrs
	# users when it installs a node.
	for group in bitcoin electrs; do
		getent group "$group" >/dev/null || groupadd --system "$group"
	done
	if ! getent passwd mirian >/dev/null; then
		getent group mirian >/dev/null || groupadd --system mirian
		nologin="$(command -v nologin || echo /usr/sbin/nologin)"
		useradd --system --gid mirian --home-dir /var/lib/mirian --no-create-home \
			--shell "$nologin" --comment "Mirian web panel" mirian
	fi
	groups=bitcoin,electrs
	if getent group systemd-journal >/dev/null; then groups="$groups,systemd-journal"; fi
	usermod -aG "$groups" mirian

	running=""
	for unit in mirian-helper mirian; do
		if systemctl is-active --quiet "$unit"; then running="$running $unit"; fi
	done

	install -d -m 0755 "$PREFIX"
	# Replace binaries by rename, so running ones are never overwritten in place.
	install -m 0755 "$src/mirian" "$PREFIX/.mirian.new"
	install -m 0755 "$src/mirian-helper" "$PREFIX/.mirian-helper.new"
	mv -f "$PREFIX/.mirian.new" "$PREFIX/mirian"
	mv -f "$PREFIX/.mirian-helper.new" "$PREFIX/mirian-helper"
	install -m 0644 "$src/packaging/systemd/mirian.service" \
		"$src/packaging/systemd/mirian-helper.service" /etc/systemd/system/
	if [ -d /etc/polkit-1/rules.d ]; then
		install -m 0644 "$src/packaging/polkit/50-mirian.rules" /etc/polkit-1/rules.d/
	else
		say "Note: polkit is not installed, so the panel cannot start or stop services."
	fi
	install -d -o root -g root -m 0755 /etc/mirian
	if [ ! -e /etc/mirian/helper.toml ]; then
		install -o root -g root -m 0644 "$src/packaging/helper.toml" /etc/mirian/helper.toml
	fi
	say "Installed $("$PREFIX/mirian" --version) to $PREFIX."

	systemctl daemon-reload
	if [ "$start" = no ]; then
		say "Start it with: systemctl enable --now mirian-helper mirian"
		return
	fi
	systemctl enable --now mirian-helper.service mirian.service
	# An upgrade needs a restart to run the new binaries.
	for unit in $running; do systemctl restart "$unit"; done
	say ""
	say "Mirian is running on port 8443 (HTTPS, self-signed certificate)."
	if [ -z "$running" ]; then
		say "Open https://<this server>:8443 and enter the setup code shown by:"
		say "  sudo cat /var/lib/mirian/setup-code"
	fi
}

main "$@"
