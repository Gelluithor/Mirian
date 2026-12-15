#!/bin/sh
# Runs inside the test container (see run.sh): creates the account through the
# API and installs a regtest node with the wizard, then checks the result.
set -eu
electrs=false
if [ "${1:-}" = --electrs ]; then electrs=true; fi

api=https://127.0.0.1:8443/api
jar=/root/cookies
call() {
	method="$1"
	path="$2"
	shift 2
	curl -fsS -k -b "$jar" -c "$jar" -X "$method" -H 'x-mirian-csrf: 1' \
		-H 'content-type: application/json' "$@" "$api$path"
}
field() { python3 -c "import json, sys; print(json.load(sys.stdin)$1)"; }

for _ in $(seq 1 60); do
	if curl -fsk "$api/health" >/dev/null 2>&1 && [ -f /var/lib/mirian/setup-code ]; then break; fi
	sleep 1
done

code="$(cat /var/lib/mirian/setup-code)"
token="$(call POST /setup/verify -d "{\"code\":\"$code\"}" | field "['setup_token']")"
call POST /setup/complete -H "x-mirian-setup-token: $token" \
	-d '{"username":"satoshi","password":"velvet-quarry-otter-lantern"}' >/dev/null
echo "account created"

defaults="$(call GET /install/defaults)"
echo "defaults: $defaults"
if [ "$(echo "$defaults" | field "['helper']")" != True ]; then
	echo "the helper does not answer"
	exit 1
fi
check="$(call GET "/install/check?network=regtest&base_dir=/srv/mirian&electrs=$electrs")"
echo "check: $(echo "$check" | field "['issues']")"
echo "release: $(call GET /install/release)"

call POST /install/job \
	-d "{\"network\":\"regtest\",\"base_dir\":\"/srv/mirian\",\"electrs\":$electrs,\"min_signatures\":3}" >/dev/null
last=""
state=running
for _ in $(seq 1 360); do
	job="$(call GET /install/job)"
	state="$(echo "$job" | field "['state']")"
	now="$(echo "$job" | python3 -c '
import json, sys
steps = [s for s in json.load(sys.stdin)["steps"] if s["state"] == "running"]
if steps:
    s = steps[0]
    print(s["id"], "%d/%d" % (s["done"], s["total"]) if s["total"] else "")')"
	if [ "$now" != "$last" ]; then
		echo "  $now"
		last="$now"
	fi
	case "$state" in done | failed) break ;; esac
	sleep 10
done
echo "$job" | python3 -m json.tool
if [ "$state" != done ]; then
	journalctl -u mirian-helper -u mirian -u bitcoind -u electrs --no-pager | tail -60
	exit 1
fi

# The services run under their own accounts.
systemctl is-active bitcoind.service
user="$(ps -o user= -p "$(systemctl show -P MainPID bitcoind.service)")"
[ "$user" = bitcoin ] || { echo "bitcoind runs as $user"; exit 1; }
for _ in $(seq 1 30); do
	if /opt/mirian/bitcoin/bin/bitcoin-cli -regtest -rpcport=18443 \
		-rpccookiefile=/run/bitcoind/bitcoind.cookie getblockchaininfo >/root/chain 2>&1; then break; fi
	sleep 2
done
head -4 /root/chain
grep -q '"chain": "regtest"' /root/chain
grep -q '^server=1' /etc/bitcoin/bitcoin.conf
if grep -q rpcpassword /etc/bitcoin/bitcoin.conf; then echo "rpcpassword in bitcoin.conf"; exit 1; fi

if [ "$electrs" = true ]; then
	# A fresh regtest chain counts as still syncing, and electrs waits for the
	# sync to finish: one block ends it.
	cli() {
		/opt/mirian/bitcoin/bin/bitcoin-cli -regtest -rpcport=18443 \
			-rpccookiefile=/run/bitcoind/bitcoind.cookie "$@"
	}
	descriptor="$(cli getdescriptorinfo 'raw(51)' | field "['descriptor']")"
	cli generatetodescriptor 1 "$descriptor" >/dev/null
	systemctl is-active electrs.service
	user="$(ps -o user= -p "$(systemctl show -P MainPID electrs.service)")"
	[ "$user" = electrs ] || { echo "electrs runs as $user"; exit 1; }
	ok=no
	for _ in $(seq 1 60); do
		if python3 -c '
import socket
s = socket.create_connection(("127.0.0.1", 60401), 3)
s.sendall(b"{\"id\":1,\"method\":\"server.version\",\"params\":[\"test\",\"1.4\"]}\n")
answer = s.recv(4096).decode().strip()
assert "electrs/" in answer, answer
print("electrum:", answer)' 2>/dev/null; then
			ok=yes
			break
		fi
		sleep 5
	done
	[ "$ok" = yes ] || { journalctl -u electrs --no-pager | tail -30; exit 1; }
fi

# The panel is connected to the new node.
call GET /node/connection
echo
echo "the wizard installed a working node"
