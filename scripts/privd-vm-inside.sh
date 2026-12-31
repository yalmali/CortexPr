# Runs as root inside the virtual machine of `privd-vm-test.sh`.
failed=0
is() { # what is checked, expected, what came
    if [ "$2" == "$3" ]; then echo "ok    $1"; else
        echo "FAIL  $1"; echo "      expected: $2"; echo "      came:     $3"; failed=1
    fi
}
has() { # what is checked, part, what came
    case $3 in *"$2"*) echo "ok    $1" ;; *)
        echo "FAIL  $1"; echo "      wanted: $2"; echo "      came:   $3"; failed=1 ;;
    esac
}
as_tester() { setpriv --reuid=1000 --regid=1000 --clear-groups "$@"; }
# A program with the identity of the server: it opens files as the owner, but is
# not one of the owner's programs.
as_server() {
    setpriv --ruid="$(id -u cortex-server)" --euid=1000 --rgid="$(id -g cortex-server)" \
        --egid=1000 --groups="1000,$(id -g cortex-server)" "$@"
}
# A request as the server sends it: one line there, lines back.
ask() {
    as_server python3 -I -c '
import socket, sys
s = socket.socket(socket.AF_UNIX)
s.connect("/run/cortex-privd.sock")
s.sendall(sys.argv[1].encode() + b"\n")
while data := s.recv(65536):
    sys.stdout.write(data.decode())
' "$1" 2>&1
}
finish() {
    [ $failed == 0 ] && echo "ALL PASSED"
    sync
    systemctl poweroff --force
    exit
}
trap finish EXIT
chown -R 1000:1000 /home/tester
cp /share/cortex-privd /home/tester/cortex-privd
cp /share/cortex-server /home/tester/cortex-server
chown 1000:1000 /home/tester/cortex-*
own_server() { as_tester env HOME=/home/tester XDG_RUNTIME_DIR=/run/user/1000 "$@" 2>&1; }
mkdir -p /var/lib/systemd/linger && touch /var/lib/systemd/linger/tester
systemctl start user@1000.service

# A server as it is without administrator rights
own_server /home/tester/cortex-server start >/dev/null
has "a server of the owner runs" "running at port" "$(own_server /home/tester/cortex-server status)"
key_before=$(cat /home/tester/.local/share/cortex-server/terminal-key)

# The remote desktop, with the real Selkies
desktop() { # how the server is called, its key, words for the log
    local server=$1 key=$2 who=$3 token
    from_server() {
        curl -s -X "$1" -H "Authorization: Bearer $key" -d "${3:-}" "http://127.0.0.1:47615/api/desk$2"
    }
    seen() { curl -s -o /dev/null -w '%{http_code}' -H "Authorization: Bearer $1" http://127.0.0.1:48615/api/screenshot; }
    has "$who: the desktop starts" "on; " "$($server desk on 2>&1)"
    token=$(from_server POST /open '{"control":true}' | python3 -I -c 'import json,sys; print(json.load(sys.stdin)["token"])')
    is "$who: a token shows it at once" 200 "$(seen "$token")"
    is "$who: without one nothing is seen" 401 "$(seen wrong)"
    has "$who: it is told who may" '"control":true' "$(from_server GET '')"
    has "$who: the line leads to it" "HTTP/1.1 200" "$(python3 -I -c '
import socket, sys
s = socket.create_connection(("127.0.0.1", 47615))
s.sendall(b"GET /api/desk/line HTTP/1.1\r\nHost: 127.0.0.1\r\nAuthorization: Bearer " + sys.argv[1].encode() + b"\r\n\r\n")
assert b" 101 " in s.recv(4096)
s.sendall(b"GET /api/health HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\n\r\n")
print(s.recv(4096).decode())' "$key" 2>&1)"
    is "$who: it runs as the owner, without the group of the server" "1000 1000" \
        "$(ps -o ruid=,rgid= -C selkies | head -1 | xargs)"
    is "$who: only this computer reaches it" "127.0.0.1:48615" \
        "$(ss -Hltn | awk '$4 ~ /:48615$/ {print $4}' | xargs)"
    has "$who: it ends" "off; " "$($server desk off 2>&1)"
    is "$who: nothing of it is left" "" "$(pgrep -u 1000 -l 'selkies|labwc|pcmanfm')"
}
if [ -e /share/cortex-desk ]; then
    cp /share/cortex-desk /usr/bin/
    data=/home/tester/.local/share/cortex-desk
    own_server mkdir -p "$data/$(cat /share/selkies-name)"
    mount -t 9p -o trans=virtio,version=9p2000.L,ro selkies "$data/$(cat /share/selkies-name)"
    desktop "own_server /home/tester/cortex-server" "$key_before" "own server"
fi

# Setting up
has "not without administrator rights" "needs administrator" \
    "$(as_tester /home/tester/cortex-privd on 2>&1)"
has "not without knowing for whom" "as the user of the server" \
    "$(/home/tester/cortex-privd on 2>&1)"
has "set up" "can use administrator rights now" \
    "$(SUDO_UID=1000 /home/tester/cortex-privd on 2>&1)"
is "the program is where only root writes" "root 755" \
    "$(stat -c '%U %a' /usr/local/lib/cortex/cortex-privd)"
is "the socket belongs to the server alone" "root cortex-server 660" \
    "$(stat -c '%U %G %a' /run/cortex-privd.sock)"
has "not to the other programs of its owner" "ermission denied" "$(as_tester python3 -I -c \
    'import socket
socket.socket(socket.AF_UNIX).connect("/run/cortex-privd.sock")' 2>&1)"

# The server under its own system user
mine=/usr/local/lib/cortex/cortex-server
sleep 2
is "the service runs" "active" "$(systemctl is-active cortex-server.service)"
id=$(systemctl show -p MainPID --value cortex-server.service)
is "real user and effective user" "cortex-server tester" "$(ps -o ruser:20=,euser= -p "$id" | xargs)"
is "the old service is gone" "" "$(ls /home/tester/.config/systemd/user/cortex-server.service 2>/dev/null)"
is "nothing is left in the home folder" "" "$(ls -A /home/tester/.local/share/cortex-server)"
has "its owner cannot read its data" "ermission denied" "$(as_tester ls /var/lib/cortex-server/data 2>&1)"
has "nor look into it" "ermission denied" "$(as_tester cat "/proc/$id/environ" 2>&1)"
has "nor end it" "not permitted" "$(as_tester kill "$id" 2>&1)"
has "nor put another folder in its place" "ermission denied" \
    "$(as_tester mv /var/lib/cortex-server/data /var/lib/cortex-server/x 2>&1)"
has "the owner is told how to reach it" "sudo $mine" "$(own_server $mine chats)"
has "an administrator reaches it" "running at port" "$($mine status 2>&1)"
key=$(cat /var/lib/cortex-server/data/terminal-key)
is "with a new key" "yes" "$([ "$key" != "$key_before" ] && echo yes || echo no)"
api() { # method, path, content
    python3 -I - "$key" "$@" <<'PY'
import sys, urllib.request
key, method, path = sys.argv[1:4]
data = sys.argv[4].encode() if len(sys.argv) > 4 else None
r = urllib.request.Request("http://127.0.0.1:47615" + path, data, {"Authorization": "Bearer " + key,
    "Content-Type": "application/json", "X-Cortex": "1"}, method=method)
try: print(urllib.request.urlopen(r).read().decode())
except urllib.error.HTTPError as e: print(e.code, e.read().decode())
PY
}
has "it has administrator rights" '"admin":true' "$(api GET /api/agent)"
has "commands of the agent can be shut in" '"canAct":true' "$(api GET /api/agent)"
api POST /api/projects '{"name":"trial"}' >/dev/null
has "and checks of shared projects" '"problem":null' \
    "$(api POST /api/projects/1/rules '{"rule":"check","check":{"script":"true","minutes":1}}')"
# A pack, whose program and skill belong to the owner
as_tester cp -r /share/pack /home/tester/pack
seen=$(api POST /api/packs '{"place":"/home/tester/pack"}')
mark=$(echo "$seen" | grep -oE '"mark":"[^"]*"')
has "a pack gets in" '"id":' "$(api POST /api/packs "{\"place\":\"/home/tester/pack\",$mark}")"
has "its screen shows a table" '"columns":["date","days","name"]' \
    "$(api POST /api/packs/1/screens/0 '{"input":{}}')"
has "its skill is there" '"countdown"' "$(api GET /api/skills)"
api DELETE /api/packs/1 >/dev/null
has "and it goes" '"packs":[]' "$(api GET /api/packs)"
api POST /api/boot '{"on":false}' >/dev/null
is "start with the computer: off" "disabled" "$(systemctl is-enabled cortex-server.service)"
api POST /api/boot '{"on":true}' >/dev/null
is "and on again" "enabled" "$(systemctl is-enabled cortex-server.service)"
has "answers" '"version"' "$(ask '{"do":"hello"}')"
has "another user is refused" "ermission denied" "$(setpriv --reuid=65534 --regid=65534 \
    --clear-groups python3 -I -c 'import socket
socket.socket(socket.AF_UNIX).connect("/run/cortex-privd.sock")' 2>&1)"
is "nothing waits in memory" "0" "$(pgrep -c cortex-privd)"
has "nonsense" '"error"' "$(ask 'nonsense')"
has "an id that is a path" '"error"' "$(ask '{"do":"undo","id":"../x"}')"

if [ -e /share/cortex-desk ]; then
    desktop "$mine" "$(cat /var/lib/cortex-server/data/terminal-key)" "own user"
fi

# Commands
out=$(ask '{"do":"run","id":"a1","command":"id -u; echo one > /etc/new; echo err >&2; exit 3"}')
has "runs as root" '"out":"0\n' "$out"
has "with its errors" 'err\n' "$out"
has "gives the exit code" '"end":3' "$out"
has "says what changed" '/etc/new' "$out"
has "undone" '"end":0' "$(ask '{"do":"undo","id":"a1"}')"
is "the file is gone" "no" "$([ -e /etc/new ] && echo yes || echo no)"
ask '{"do":"run","id":"a2","command":"mkdir -p /mnt/x && mount -t tmpfs none /mnt/x"}' >/dev/null
is "a mount stays for the whole system" "0" "$(mountpoint -q /mnt/x; echo $?)"
start=$SECONDS
ask '{"do":"run","id":"a3","seconds":2,"command":"sleep 60 & sleep 60"}' >/dev/null
is "ends in time" "yes" "$([ $((SECONDS - start)) -lt 10 ] && echo yes || echo no)"
is "with all it started" "0" "$(pgrep -c sleep)"
ask '{"do":"run","id":"a4","command":"sleep 50"}' >/dev/null &
running=$!
sleep 1
ask '{"do":"halt"}' >/dev/null
wait $running
is "the emergency stop ends commands" "0" "$(pgrep -c sleep)"

# Looking
echo secret > /root/file; chmod 600 /root/file
echo hidden > /home/tester/keys
out=$(ask '{"do":"look","id":"b1","command":"id -u; cat /root/file"}')
is "looks not as root, and not as the user" "" "$(echo "$out" | grep -oE '"(0|1000)\\n')"
has "at every file" 'secret' "$out"
out=$(ask '{"do":"look","id":"b2","command":"cat /etc/shadow; cat /home/tester/keys; cat /var/lib/cortex-privd/record.jsonl; echo x > /home/tester/y; echo x > /etc/y; kill 1; echo end","hidden":["/home/tester/keys"]}')
has "to the end" 'end\n' "$out"
is "but not at passwords, keys and the record" "" "$(echo "$out" | grep -oE '!:1|hidden|what')"
is "and changes nothing" "" "$(ls /home/tester/y /etc/y 2>/dev/null)"
start_as_tester=$(as_tester sh -c 'sleep 300 >/dev/null 2>&1 & echo $!')
out=$(ask "{\"do\":\"look\",\"id\":\"b4\",\"command\":\"cat /proc/$start_as_tester/root/home/tester/keys; ls /dev\",\"hidden\":[\"/home/tester/keys\"]}")
is "not at hidden files through another process either" "" "$(echo "$out" | grep -o hidden)"
is "and not at the devices" "" "$(echo "$out" | grep -oE 'hvc0|vport')"
kill "$start_as_tester"
echo there > /tmp/there
has "but at the real /tmp" 'there' "$(ask '{"do":"look","id":"b5","command":"cat /tmp/there"}')"
out=$(ask "{\"do\":\"look\",\"id\":\"b6\",\"command\":\"python3 -I -c 'import socket; socket.socket(socket.AF_UNIX)'\"}")
has "and cannot reach other programs" 'not supported' "$out"

# The commands of the user himself, as the server starts them
own() {
    as_tester env XDG_RUNTIME_DIR=/run/user/1000 systemd-run --user --quiet --pipe --wait \
        --collect -p NoNewPrivileges=yes -p 'InaccessiblePaths="-/run/cortex-privd.sock"' \
        -- "$@" 2>&1
}
has "a command of the agent runs" "1000" "$(own id -u)"
has "and does not see the helper" "rror" "$(own python3 -I -c 'import socket
socket.socket(socket.AF_UNIX).connect("/run/cortex-privd.sock")')"

# Files
has "writes" '"end":0' "$(ask '{"do":"write","id":"c1","path":"/etc/motd","content":"hello"}')"
is "the content" "hello" "$(cat /etc/motd)"
echo other > /etc/motd
has "later work is kept" '"why":"changed"' "$(ask '{"do":"undo","id":"c1"}')"
is "it is still there" "other" "$(cat /etc/motd)"
has "not into the record" '"error"' \
    "$(ask '{"do":"write","id":"c2","path":"/var/lib/cortex-privd/record.jsonl","content":""}')"
ln -s /var/lib/cortex-privd /etc/way
has "not by a link either" '"error"' \
    "$(ask '{"do":"write","id":"c3","path":"/etc/way/record.jsonl","content":""}')"
rm /etc/way

# What can lock the owner out
ssh-keygen -A >/dev/null; systemctl start sshd
out=$(ask '{"do":"write","id":"d1","path":"/etc/ssh/sshd_config","content":"Port 2222\n"}')
has "SSH: comes back by itself" '"returnsIn":300' "$out"
is "a timer is set" "active" "$(systemctl is-active cortex-return-d1.timer)"
has "it is said on asking" 'd1' "$(ask '{"do":"hello"}')"
has "not taken away while it waits" "waits for your confirmation" \
    "$(SUDO_UID=1000 /usr/local/lib/cortex/cortex-privd off 2>&1)"
systemctl start cortex-privd-return.service
is "back after a restart" "PermitRootLogin no" "$(cat /etc/ssh/sshd_config)"
has "nothing waits any more" '"waiting":[]' "$(ask '{"do":"hello"}')"

out=$(ask '{"do":"run","id":"d2","command":"systemctl stop sshd"}')
has "SSH stopped: comes back" '"returnsIn":300' "$out"
/usr/local/lib/cortex/cortex-privd return d2
is "SSH runs again" "active" "$(systemctl is-active sshd)"

nft add table inet mine
rules=$(nft -s list ruleset)
ask '{"do":"run","id":"d3","command":"nft add table inet lock; nft flush ruleset; nft add table inet other"}' >/dev/null
/usr/local/lib/cortex/cortex-privd return d3
is "the firewall is as before" "$rules" "$(nft -s list ruleset)"

ask '{"do":"run","id":"d4","command":"nft add table inet good"}' >/dev/null
has "confirmed" '"kept":true' "$(ask '{"do":"keep","id":"d4"}')"
/usr/local/lib/cortex/cortex-privd return d4
has "what is confirmed stays" "table inet good" "$(nft list ruleset)"
is "without a timer" "inactive" "$(systemctl is-active cortex-return-d4.timer)"

if [ "$WAIT" == "--wait" ]; then
    ask '{"do":"run","id":"d5","command":"systemctl stop sshd"}' >/dev/null
    sleep 310
    is "after five minutes SSH runs again" "active" "$(systemctl is-active sshd)"
fi

# The record
has "the record is whole" '"whole":true' "$(ask '{"do":"log"}')"
sed -i '2s/a1/a9/' /var/lib/cortex-privd/record.jsonl
has "a changed line is noticed" '"whole":false' "$(ask '{"do":"log"}')"

# A new version that did not work in two starts. The one before is the same
# program here: what counts is that it is put in place, by the helper as well.
data=/var/lib/cortex-server/data
folder=/usr/local/lib/cortex
backup=$(api POST /api/backup | python3 -I -c 'import json,sys; print(json.load(sys.stdin)["name"])')
version=$($mine --version | cut -d' ' -f2)
systemctl stop cortex-server.service
mkdir -m 755 $folder/.cortex-before
cp -p $mine $folder/.cortex-before/
echo -n 0.0.9 > $folder/.cortex-before/version
before=$(stat -c %i $folder/.cortex-before/cortex-server)
echo "{\"trial\":{\"version\":\"$version\",\"backup\":\"$data/backups/$backup\",\"starts\":2}}" > $data/update.json
chown 1000:1000 $data/update.json
systemctl start cortex-server.service
for _ in $(seq 30); do [ -e $folder/.cortex-before ] || break; sleep 1; done
sleep 3
key=$(cat $data/terminal-key)
is "the program of before is in place" "$before" "$(stat -c %i $mine)"
is "the service runs again" "active" "$(systemctl is-active cortex-server.service)"
has "with the data of before and its key" '"admin":true' "$(api GET /api/agent)"
has "that version is not offered again" "\"left\":\"$version\"" "$(cat $data/update.json)"

# Taking it back
has "taken back" "taken back" "$(SUDO_UID=1000 /usr/local/lib/cortex/cortex-privd off 2>&1)"
is "nothing is left but the record" "/var/lib/cortex-privd" \
    "$(ls -d /etc/systemd/system/*cortex* /usr/local/lib/cortex /run/cortex-privd.sock \
        /var/lib/cortex-server /etc/sysusers.d/cortex* /var/lib/cortex-privd 2>/dev/null)"
is "nor the system user" "" "$(getent passwd cortex-server)"
is "the data is its owner's again" "tester" \
    "$(stat -c %U /home/tester/.local/share/cortex-server/server.db)"
own_server /home/tester/cortex-server start >/dev/null
has "and the server runs as before" "running at port" \
    "$(own_server /home/tester/cortex-server status)"
