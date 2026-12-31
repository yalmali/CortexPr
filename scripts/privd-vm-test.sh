#!/usr/bin/env bash
# Try `cortex-privd` as root without touching this computer: in a virtual
# machine that has no disk and no network. It starts the kernel of this
# computer, sees its /usr read-only, and keeps every change in its memory.
#
# usage: scripts/privd-vm-test.sh [path of cortex-privd] [--wait]
#   cortex-server has to lie beside it
#   SELKIES=FOLDER  also try the remote desktop: the folder that
#           `cortex-desk get` made, with cortex-desk beside cortex-server
#   --wait  also wait the five minutes until a change is taken back by itself
# needs: qemu, KVM, systemd, cpio, nft, sshd
set -euo pipefail

here=$(cd "$(dirname "$0")" && pwd)
program=${1:-target/debug/cortex-privd}
wait=${2:-}
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
root=$work/initramfs
share=$work/share
modules=/usr/lib/modules/$(uname -r)
mkdir -p "$root"/{usr/bin,usr/lib,proc,sys,dev,new,ro,share} "$share/etc"
ln -s usr/bin "$root/bin"
ln -s usr/lib "$root/lib"
ln -s usr/lib "$root/lib64"

for tool in bash mount insmod switch_root cp mkdir ln; do
    cp -L "/usr/bin/$tool" "$root/usr/bin/"
    ldd "/usr/bin/$tool" | grep -o '/[^ ]*' | while read -r lib; do
        cp -Ln "$lib" "$root/usr/lib/" 2>/dev/null || true
    done
done

# The modules in the order in which they need each other.
for name in 9pnet_virtio 9p overlay; do
    modprobe --show-depends -S "$(uname -r)" "$name" | awk '$1 == "insmod" {print $2}'
done | awk '!seen[$0]++' > "$work/modules"
while read -r module; do
    file=$(basename "$module" .zst)
    case $module in
        *.zst) zstd -dqc "$module" > "$root/$file" ;;
        *.ko) cp "$module" "$root/$file" ;;
        *) echo "cannot unpack $module" >&2; exit 1 ;;
    esac
    echo "insmod /$file" >> "$work/insmod"
done < "$work/modules"

cat > "$root/init" <<INIT
#!/bin/bash
mount -t proc proc /proc
mount -t sysfs sysfs /sys
mount -t devtmpfs dev /dev
$(cat "$work/insmod" 2>/dev/null)
mount -t tmpfs -o size=60%,mode=755 tmpfs /new
mkdir -p /new/{usr,proc,sys,dev,run,tmp,etc,var/lib,root,home/tester,.usr/ro,.usr/up,.usr/work,share}
mount -t 9p -o trans=virtio,version=9p2000.L,ro,msize=512000,cache=loose usr /new/.usr/ro
mount -t overlay -o lowerdir=/new/.usr/ro,upperdir=/new/.usr/up,workdir=/new/.usr/work overlay /new/usr
mount -t 9p -o trans=virtio,version=9p2000.L,ro share /new/share
ln -s usr/bin /new/bin; ln -s usr/bin /new/sbin; ln -s usr/lib /new/lib; ln -s usr/lib /new/lib64
cp -r /new/share/etc/. /new/etc/
exec switch_root /new /usr/lib/systemd/systemd
INIT
chmod 755 "$root/init"

# As little of /etc as a system needs, and none of this computer's accounts.
for item in ld.so.cache ld.so.conf nsswitch.conf pam.d security; do
    cp -rL "/etc/$item" "$share/etc/" 2>/dev/null || true
done
grep -vE ':[0-9]{4,}:' /etc/passwd > "$share/etc/passwd"
grep -vE ':[0-9]{4,}:' /etc/group > "$share/etc/group"
echo 'tester:x:1000:1000::/home/tester:/bin/bash' >> "$share/etc/passwd"
echo 'tester:x:1000:' >> "$share/etc/group"
printf 'root:!:1::::::\ntester:!:1::::::\n' > "$share/etc/shadow"
mkdir -p "$share/etc/systemd/system/multi-user.target.wants" "$share/etc/ssh"
echo 0123456789abcdef0123456789abcdef > "$share/etc/machine-id"
echo 'PermitRootLogin no' > "$share/etc/ssh/sshd_config"
cat > "$share/etc/systemd/system/vm-test.service" <<UNIT
[Unit]
After=multi-user.target
[Service]
Type=oneshot
Environment=WAIT=$wait
ExecStart=/bin/bash /share/inside.sh
StandardOutput=tty
StandardError=tty
TTYPath=/dev/hvc0
UNIT
ln -s ../vm-test.service "$share/etc/systemd/system/multi-user.target.wants/"
ln -s /usr/lib/systemd/system/multi-user.target "$share/etc/systemd/system/default.target"
cp "$program" "$share/cortex-privd"
cp "$(dirname "$program")/cortex-server" "$share/"
desktop=()
if [[ -n ${SELKIES:-} ]]; then
    cp "$(dirname "$program")/cortex-desk" "$share/"
    basename "$SELKIES" > "$share/selkies-name"
    desktop=(-virtfs "local,path=$SELKIES,mount_tag=selkies,security_model=none,readonly=on")
fi
cp "$here/privd-vm-inside.sh" "$share/inside.sh"
cp -r "$here/../crates/link/pack-example" "$share/pack"

(cd "$root" && find . | cpio -o -H newc --quiet) > "$work/initramfs.img"
timeout 600 qemu-system-x86_64 -enable-kvm -cpu host -smp 2 -m 2048 -nic none \
    -display none -no-reboot -monitor none -serial "file:$work/console" \
    -kernel "$modules/vmlinuz" -initrd "$work/initramfs.img" \
    -append "console=ttyS0 panic=1 systemd.firstboot=0 systemd.getty_auto=0 plymouth.enable=0 systemd.show_status=0 quiet" \
    -virtfs local,path=/usr,mount_tag=usr,security_model=none,readonly=on,multidevs=remap \
    -virtfs "local,path=$share,mount_tag=share,security_model=none,readonly=on" \
    "${desktop[@]}" -device virtio-serial -chardev "file,id=out,path=$work/out" -device virtconsole,chardev=out \
    || true
tr -d '\r' < "$work/out"
if ! grep -q '^ALL PASSED' "$work/out"; then
    [ -s "$work/out" ] || tail -n 40 "$work/console" >&2
    exit 1
fi
