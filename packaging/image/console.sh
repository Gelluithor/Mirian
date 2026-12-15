#!/bin/sh
# Mirian OS: shows on the screen how to reach the panel and, until the first
# account exists, its setup code. On a Raspberry Pi the code is also written to
# the boot partition (mirian-setup-code.txt), so it can be read without a screen
# by putting the SD card into another computer. Run by mirian-console.service.
set -eu
code_file=/var/lib/mirian/setup-code
issue_dir=/run/issue.d
boot_file=/boot/firmware/mirian-setup-code.txt

# Mirian writes the code a moment after it starts.
for _ in $(seq 1 30); do
	[ -s "$code_file" ] && break
	systemctl is-active -q mirian.service || break
	sleep 1
done

mkdir -p "$issue_dir"
{
	printf '\n  Mirian: https://mirian.local:8443  or  https://\\4:8443\n'
	if [ -s "$code_file" ]; then
		printf '  Setup code: %s\n' "$(tr -cd 'A-Z0-9-' <"$code_file")"
	fi
	printf '\n'
} >"$issue_dir/50-mirian.issue"

if [ -d /boot/firmware ]; then
	if [ -s "$code_file" ]; then
		{
			printf 'Mirian setup code: %s\r\n' "$(tr -cd 'A-Z0-9-' <"$code_file")"
			printf 'Open https://mirian.local:8443 and enter it.\r\n'
			printf 'This file disappears once the account is created.\r\n'
		} >"$boot_file.tmp"
		mv "$boot_file.tmp" "$boot_file"
	else
		rm -f "$boot_file"
	fi
fi

# Redraw the login prompts with the new text.
agetty --reload 2>/dev/null || :
