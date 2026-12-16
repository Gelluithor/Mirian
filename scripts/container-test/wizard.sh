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

# A node of its own, as many people run one: another account, its data and
# bitcoin.conf in a folder of its own. The helper must find that file, read and
# write it as that account, and refuse anything else.
useradd --create-home nodeuser
install -d -o nodeuser -g nodeuser -m 0750 /home/nodeuser/own
printf 'regtest=1\n[regtest]\nport=18555\nrpcport=18556\nlisten=0\n' >/home/nodeuser/own/bitcoin.conf
chown nodeuser:nodeuser /home/nodeuser/own/bitcoin.conf
chmod 0600 /home/nodeuser/own/bitcoin.conf
setpriv --reuid nodeuser --regid nodeuser --init-groups \
	/opt/mirian/bitcoin/bin/bitcoind -datadir=/home/nodeuser/own -daemon
sleep 2
python3 - <<'PY'
import json, socket

def helper(request):
    s = socket.socket(socket.AF_UNIX)
    s.connect("/run/mirian-helper/helper.sock")
    s.sendall(json.dumps(request).encode() + b"\n")
    answer = s.makefile().readline()
    return json.loads(answer)

conf = "/home/nodeuser/own/bitcoin.conf"
paths = helper({"op": "paths"})
assert conf in [f["path"] for f in paths["running"]], paths
read = helper({"op": "read_config", "file": "bitcoin", "path": conf})
assert read.get("content", "").startswith("regtest=1"), read
text = read["content"] + "rest=1\n"
written = helper({"op": "write_config", "file": "bitcoin", "path": conf, "content": text})
assert written == {"result": "written", "path": conf}, written
refused = helper({"op": "write_config", "file": "bitcoin", "path": "/etc/bitcoin.conf", "content": ""})
assert refused.get("code") == "not_allowed", refused
print("helper edits the running node's own bitcoin.conf")
PY
[ "$(stat -c %U:%a /home/nodeuser/own/bitcoin.conf)" = nodeuser:600 ] || { stat /home/nodeuser/own/bitcoin.conf; exit 1; }
grep -q '^rest=1' /home/nodeuser/own/bitcoin.conf
[ ! -e /etc/bitcoin.conf ]
pkill -u nodeuser bitcoind || true

# The same node run from that account's own copy of Bitcoin Core as a systemd
# service: the helper updates it in place with the verified release (as that
# account), restarts the service and can go back.
version="$(basename "$(readlink /opt/mirian/bitcoin)")"
version="${version#bitcoin-}"
install -d -o nodeuser -g nodeuser /home/nodeuser/bin
for program in bitcoind bitcoin-cli; do
	install -o nodeuser -g nodeuser -m 0755 "/opt/mirian/bitcoin/bin/$program" /home/nodeuser/bin/
done
for _ in $(seq 1 30); do pgrep -u nodeuser bitcoind >/dev/null || break; sleep 1; done
systemd-run --unit own-bitcoind --uid nodeuser --gid nodeuser \
	/home/nodeuser/bin/bitcoind -datadir=/home/nodeuser/own
# Wait until it answers over RPC rather than a fixed time; if it stops instead,
# show why.
for _ in $(seq 1 60); do
	if /home/nodeuser/bin/bitcoin-cli -datadir=/home/nodeuser/own getblockcount >/dev/null 2>&1; then
		break
	fi
	if ! systemctl is-active --quiet own-bitcoind.service; then
		journalctl --no-pager -u own-bitcoind.service | tail -n 30
		tail -n 30 /home/nodeuser/own/regtest/debug.log 2>/dev/null || true
		exit 1
	fi
	sleep 1
done
before="$(stat -c %i /home/nodeuser/bin/bitcoind)"
VERSION="$version" python3 - <<'PY'
import json, os, socket

def helper(request):
    s = socket.socket(socket.AF_UNIX)
    s.connect("/run/mirian-helper/helper.sock")
    s.sendall(json.dumps(request).encode() + b"\n")
    for line in s.makefile():
        answer = json.loads(line)
        if answer.get("result") != "progress":
            return answer

info = helper({"op": "external_info", "software": "bitcoin"})
assert info.get("exe") == "/home/nodeuser/bin/bitcoind", info
assert info.get("units") == ["own-bitcoind.service"], info
updated = helper({"op": "update_external", "software": "bitcoin", "version": os.environ["VERSION"],
                  "min_signatures": 3, "from": os.environ["VERSION"]})
assert updated.get("result") == "external", updated
assert len(updated.get("signers", [])) >= 3, updated
print("helper updated the node's own Bitcoin Core")
PY
after="$(stat -c %i /home/nodeuser/bin/bitcoind)"
[ "$before" != "$after" ] || { echo "bitcoind was not replaced"; exit 1; }
[ "$(stat -c %U:%a /home/nodeuser/bin/bitcoind)" = nodeuser:755 ] || { stat /home/nodeuser/bin/bitcoind; exit 1; }
cmp /home/nodeuser/bin/bitcoind /opt/mirian/bitcoin/bin/bitcoind
# Wait until the service runs the new file (no longer "… (deleted)").
for _ in $(seq 1 60); do
	pid="$(systemctl show -P MainPID own-bitcoind.service)"
	if [ "$pid" != 0 ] && ! readlink "/proc/$pid/exe" | grep -q deleted; then break; fi
	sleep 1
done
systemctl is-active own-bitcoind.service
python3 - <<'PY'
import json, socket
s = socket.socket(socket.AF_UNIX)
s.connect("/run/mirian-helper/helper.sock")
s.sendall(b'{"op": "restore_external", "software": "bitcoin"}\n')
answer = json.loads(s.makefile().readline())
assert answer.get("result") == "external", answer
print("helper went back to the kept version")
PY
systemctl stop own-bitcoind.service || true

echo "the wizard installed a working node"
