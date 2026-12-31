#!/usr/bin/env bash
# Build Cortex for Linux in four forms:
#   cortex                  for a computer: the window and the terminal program
#   cortex-server           for a server, terminal only
#   cortex-server-desktop   for a server: also the window, the page and the menu
#   cortex-desk             beside either: a desktop of the server in the browser
# Each is packed twice: a .deb, which file managers of Debian and Ubuntu install
# with a click, and a .tar.gz for others. The two of the server share their
# data, and one .deb takes the place of the other; the first lies beside either.
# The programs run on systems from glibc 2.34 on (Debian 12, Ubuntu 22.04, RHEL 9),
# wherever they are built; see older-glibc.py.
# Needs cargo, a C compiler, python3, binutils (ar, objdump, readelf), tar and
# gzip. Uploads nothing.
#
#   scripts/package.sh [output folder]     default: target/package
set -euo pipefail
cd "$(dirname "$0")/.."
target=${CARGO_TARGET_DIR:-target}
out=${1:-$target/package}
version=$(sed -n '/^\[workspace.package\]/,/^\[/s/^version = "\(.*\)"/\1/p' Cargo.toml)
[[ -n $version ]] || { echo "no version in Cargo.toml" >&2; exit 1; }
case $(uname -m) in
  x86_64) arch=amd64 ;;
  aarch64) arch=arm64 ;;
  *) echo "not tried on $(uname -m)" >&2; exit 1 ;;
esac

mkdir -p "$target"
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
mkdir -p "$out"
# Same input, same archive.
export SOURCE_DATE_EPOCH=${SOURCE_DATE_EPOCH:-$(git log -1 --format=%ct 2>/dev/null || echo 0)}
pack() { tar -C "$1" --sort=name --owner=0 --group=0 --numeric-owner --mtime="@$SOURCE_DATE_EPOCH" -cf - "$2" | gzip -9n; }
made=()

older=$(cd "$target" && pwd)/older-glibc
[[ $older != *[[:space:]]* ]] || { echo "the build folder must not have a space in its path" >&2; exit 1; }
eval "$(scripts/older-glibc.py "$older")"

# The same source gives the same program in any folder, and the programs do not
# tell where they were built. Later rules win, so the inner folder comes last.
moved=()
for from in "$HOME=/home/builder" "${CARGO_HOME:-$HOME/.cargo}=/cargo" "$PWD=/cortex" "$(cd "$target" && pwd)=/target"; do
  [[ $from != *[[:space:]]* ]] || { echo "a folder of the build must not have a space in its path" >&2; exit 1; }
  RUSTFLAGS+=" --remap-path-prefix=$from"
  CFLAGS+=" -ffile-prefix-map=$from"
  moved+=("${from%=*}")
done
export RUSTFLAGS CFLAGS CXXFLAGS="${CXXFLAGS-} $CFLAGS"

build() { cargo build --locked ${CARGO_OFFLINE:+--offline} "$@"; }

# What the window loads when it starts; without a way to draw, the edition for
# a server opens the browser instead.
draws='libvulkan1, libwayland-client0, libxkbcommon0'

# make <package> <build option of the server> <description>, then the text of
# the archive on the standard input
make() {
  local package=$1 option=$2 description=$3
  local program dir=$work/$package name=$package-$version-linux-$(uname -m)
  local root=$dir/deb files=$dir/$name
  mkdir -p "$dir/control" "$files" "$root/usr/bin" "$root/usr/share/doc/$package"

  local programs=() depends='' recommends='' relations='' about
  if [[ $package == cortex ]]; then
    build --release -p cortex-cli -p cortex-app
    programs=("$target/release/cortex" "$target/release/cortex-app")
    depends=", $draws"
    recommends='mesa-vulkan-drivers, git (>= 1:2.38)'
    about=' It keeps what you and your coding agents learned about your projects, on this
 computer only, shows it as a brain, and connects to your own Cortex server.'
  elif [[ $package == cortex-desk ]]; then
    build --release -p cortex-desk
    programs=("$target/release/cortex-desk")
    depends=', tar, systemd'
    recommends='xdg-utils, fonts-dejavu-core'
    about=' Shows a desktop of its own on this computer in a browser, for who is signed in
 at the Cortex server. It is off until somebody starts it. Selkies, which draws
 it, is fetched once after a question and checked.'
  else
    build --profile server -p cortex-server $option
    # Does nothing until the owner runs `sudo cortex-privd on`.
    build --release -p cortex-privd
    programs=("$target/server/cortex-server" "$target/release/cortex-privd")
    # Only shared projects need git.
    recommends='git (>= 1:2.38)'
    about=' Chat with a model of your choice, an agent that can take care of the computer,
 files, state of the machine, and backups. It runs in the background and, after
 its first start, starts with the computer.'
    local other=cortex-server-desktop
    [[ $package == *-desktop ]] && other=cortex-server
    relations=$'\n'"Conflicts: $other"$'\n'"Replaces: $other"
    # Without the program its units would point to nothing.
    cat > "$dir/control/prerm" <<'END'
#!/bin/sh
set -e
if [ "$1" = remove ] && [ -e /etc/systemd/system/cortex-privd.socket ]; then
  cortex-privd off
fi
END
    # Under a user of its own the server is a service of the system.
    cat > "$dir/control/postinst" <<'END'
#!/bin/sh
set -e
if [ "$1" = configure ] && [ -e /etc/systemd/system/cortex-server.service ]; then
  systemctl daemon-reload
  systemctl try-restart --no-block cortex-server.service
fi
END
    chmod 755 "$dir/control/prerm" "$dir/control/postinst"
  fi
  local crates=()
  case $package in
    cortex) crates=(cortex-cli cortex-app) ;;
    cortex-server) crates=(cortex-server cortex-privd) ;;
    cortex-server-desktop) crates=(cortex-server cortex-privd cortex-app) ;;
    cortex-desk) crates=(cortex-desk) ;;
  esac
  scripts/third-party.py "$dir" "${crates[@]}" -- $option
  install -m 755 "${programs[@]}" "$root/usr/bin/"
  install -m 755 "${programs[@]}" "$files/"
  if [[ $package == *-desktop ]]; then
    build --release -p cortex-app
    programs+=("$target/release/cortex-app")
    recommends+=", xdg-utils, mesa-vulkan-drivers, $draws"
    # Not beside the others: the package `cortex` has the same program there.
    install -D -m 755 "$target/release/cortex-app" "$root/usr/lib/cortex-server/cortex-app"
    install -m 755 "$target/release/cortex-app" "$files/"
  fi

  local entry=
  case $package in
    cortex) entry=cortex; program=$target/release/cortex-app ;;
    *-desktop) entry=cortex-server; program=$target/server/cortex-server ;;
  esac
  if [[ -n $entry ]]; then
    install -D -m 644 crates/gui/icons/128x128.png \
      "$root/usr/share/icons/hicolor/128x128/apps/$entry.png"
    mkdir -p "$root/usr/share/applications"
    # Both programs write the entry of their package themselves.
    "$program" menu-entry $([[ $entry == cortex-server ]] && echo cortex-server) \
      > "$root/usr/share/applications/$entry.desktop"
  fi

  # What is marked 0x02 is only used where it exists.
  local glibc from
  for from in "${moved[@]}"; do
    if grep -qaF "$from" "${programs[@]}"; then
      echo "$from is written into a program" >&2
      exit 1
    fi
  done
  glibc=$(objdump -p "${programs[@]}" | awk '$2 == "0x00" { print $4 }' | grep -E '^GLIBC_[0-9.]+$' | sort -Vu | tail -1)
  glibc=${glibc#GLIBC_}
  [[ -n $glibc ]] || { echo "the needed C library is not known" >&2; exit 1; }

  install -m 644 LICENSE "$root/usr/share/doc/$package/copyright"
  install -m 644 NOTICE "$dir/THIRD-PARTY.txt" "$dir/sbom.cdx.json" "$root/usr/share/doc/$package/"
  cat > "$dir/control/control" <<END
Package: $package
Version: $version
Architecture: $arch
Maintainer: Cortex Contributors <cortex@localhost>
Installed-Size: $(du -sk "$root" | cut -f1)
Depends: libc6 (>= $glibc), libgcc-s1$depends
Recommends: $recommends$relations
Section: devel
Priority: optional
Description: $description
$about
END
  echo 2.0 > "$dir/debian-binary"
  pack "$dir/control" . > "$dir/control.tar.gz"
  pack "$root" . > "$dir/data.tar.gz"
  local deb=${package}_${version}_$arch.deb
  rm -f "$out/$deb"
  (cd "$dir" && ar rcD "$deb" debian-binary control.tar.gz data.tar.gz)
  mv "$dir/$deb" "$out/$deb"

  install -m 644 LICENSE NOTICE "$dir/THIRD-PARTY.txt" "$dir/sbom.cdx.json" "$files/"
  cat > "$files/README.txt"
  pack "$dir" "$name" > "$out/$name.tar.gz"
  made+=("$deb" "$name.tar.gz")
  echo "$package needs glibc $glibc or newer"
}

make cortex "" "Cortex, memory for your projects and coding agents" <<'END'
Cortex for Linux

  ./cortex-app install      adds it to the application menu
  ./cortex-app              opens the window
  ./cortex --help           everything in the terminal
  ./cortex upgrade          looks for a new version and installs it
  ./cortex-app uninstall    takes the menu entry away; your data stays

Keep both programs in this folder. The window needs a graphics card with Vulkan.

Türkçe: "./cortex-app install" uygulama menüsüne ekler, "./cortex-app"
pencereyi açar. İki program aynı klasörde kalmalı.
END
make cortex-server --no-default-features "Cortex server, used in the terminal" <<'END'
Cortex server for Linux, terminal only

  ./cortex-server                      starts it in the background
  ./cortex-server autostart off        it no longer starts with the computer
  ./cortex-server model list           models of Ollama on this computer
  ./cortex-server model use NAME       lets one answer
  ./cortex-server chat "a question"    asks it
  ./cortex-server agent                what the agent may do and did
  ./cortex-server upgrade              looks for a new version and installs it
  sudo ./cortex-privd on               lets the agent manage the whole system;
                                       "off" takes that back; while it is on,
                                       the other commands need sudo, too
  ./cortex-server --help               everything else

Keep the program in its folder: the service points to it.

Türkçe: "./cortex-server" sunucuyu arka planda başlatır, "autostart off"
otomatik başlatmayı kapatır, "chat" modele soru sorar.
END
make cortex-server-desktop "" "Cortex server, used in a window or the browser" <<'END'
Cortex server for Linux, with its window

  ./cortex-server install              adds it to the application menu
  ./cortex-server                      starts it and opens its window
  ./cortex-server autostart off        it no longer starts with the computer
  ./cortex-server autostart-page on    the window also opens when you log in
  ./cortex-server agent                what the agent may do and did
  ./cortex-server upgrade              looks for a new version and installs it
  sudo ./cortex-privd on               lets the agent manage the whole system;
                                       "off" takes that back; while it is on,
                                       the other commands need sudo, too
  ./cortex-server --help               everything else

Both choices are also in the window, under "Server". Without a graphics card the
second command opens the page in the browser, and without a desktop it prints a
link that signs in one browser. Keep the programs in this folder.

Türkçe: "./cortex-server install" uygulama menüsüne ekler, "./cortex-server"
sunucuyu başlatır ve penceresini açar. Otomatik başlatma penceredeki "Sunucu"
bölümünden de kapatılır.
END
make cortex-desk "" "Remote desktop for a Cortex server, in the browser" <<'END'
Remote desktop for a Cortex server

  sudo install cortex-desk /usr/bin/   where the server finds it
  cortex-desk get                      fetches Selkies, which draws the desktop
  cortex-desk on                       starts it; "off" ends it
  cortex-desk open                     shows it in the browser of this computer

The same is in the window and on the page of the server, under "Machine", and on
a connected computer: cortex server desk

Türkçe: "cortex-desk get" gereken programı indirir, "on" masaüstünü başlatır,
"open" tarayıcıda gösterir, "off" kapatır. Pencerede: "Makine" bölümü.
END
(cd "$out" && sha256sum "${made[@]}" | tee SHA256SUMS)
