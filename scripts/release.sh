#!/usr/bin/env bash
# What the makers of Cortex do so that others get a new version. Uploads nothing.
#
#   scripts/release.sh setup ADDRESS
#       Once. Makes the key that signs every release and asks for a password for
#       it. The key stays outside this folder; without it nobody can offer a new
#       version any more, so keep a second copy on another disk. ADDRESS is
#       where `release.json` will lie, on GitHub for example
#       https://github.com/OWNER/REPOSITORY/releases/latest/download/release.json
#       Commit the file that it changes: programs built from then on know both.
#
#   scripts/release.sh make NOTES.en NOTES.tr [folder of the packages]
#       Each time, after `scripts/package.sh`: writes a signed `release.json`
#       beside the packages. Both files say in a few lines what is new.
#
# Needs openssl 3 and python3.
set -euo pipefail
cd "$(dirname "$0")/.."
key=${CORTEX_RELEASE_KEY:-$HOME/.config/cortex-release/key.pem}
from=crates/link/release-from.txt
# The same words as in crates/link/src/update.rs.
purpose='cortex release 1'
password=(${CORTEX_RELEASE_PASSWORD:+-passin env:CORTEX_RELEASE_PASSWORD})

public() { openssl pkey -in "$key" "${password[@]}" -pubout -outform DER | tail -c 32 | base64 -w0; }

case ${1:-} in
  setup)
    address=${2:?the address of release.json is missing}
    [[ $address == https://*/release.json ]] || { echo "the address has to be https://…/release.json" >&2; exit 1; }
    if [[ -e $key ]]; then
      echo "the key $key is there already and stays"
    else
      (umask 077; mkdir -p "$(dirname "$key")"
       openssl genpkey -algorithm ed25519 -aes256 ${CORTEX_RELEASE_PASSWORD:+-pass env:CORTEX_RELEASE_PASSWORD} -out "$key")
      echo "made the key $key; keep a second copy of it on another disk"
    fi
    made=$(public)
    { grep '^#' "$from"; echo "address $address"; echo "key $made"; } > "$from.new"
    mv "$from.new" "$from"
    echo "wrote $from; commit it, then build the packages"
    ;;
  make)
    english=${2:?a file that says in English what is new}
    turkish=${3:?a file that says in Turkish what is new}
    folder=${4:-${CARGO_TARGET_DIR:-target}/package}
    grep -qF "key $(public)" "$from" || { echo "$from holds another key than $key" >&2; exit 1; }
    work=$(mktemp -d); trap 'rm -rf "$work"' EXIT
    python3 -I - "$folder" "$english" "$turkish" > "$work/list" <<'PY'
import datetime, hashlib, json, pathlib, re, sys
folder, english, turkish = map(pathlib.Path, sys.argv[1:])
files, versions = [], set()
for path in sorted(folder.iterdir()):
    archive = re.fullmatch(r"(cortex[a-z-]*)-(\d+\.\d+\.\d+)-linux-(\w+)\.tar\.gz", path.name)
    deb = re.fullmatch(r"(cortex[a-z-]*)_(\d+\.\d+\.\d+)_(\w+)\.deb", path.name)
    found = archive or deb
    if not found:
        continue
    package, version, arch = found.groups()
    versions.add(version)
    data = path.read_bytes()
    files.append({
        "package": package, "arch": {"amd64": "x86_64", "arm64": "aarch64"}.get(arch, arch),
        "kind": "tar.gz" if archive else "deb", "name": path.name, "size": len(data),
        "sha256": hashlib.sha256(data).hexdigest(),
    })
if len(versions) != 1:
    sys.exit(f"packages of one version are needed in {folder}, found: {sorted(versions)}")
notes = {"en": english.read_text().strip(), "tr": turkish.read_text().strip()}
if not all(notes.values()):
    sys.exit("say what is new in both languages")
print(json.dumps({"version": versions.pop(), "date": datetime.date.today().isoformat(),
                  "notes": notes, "files": files}, ensure_ascii=False), end="")
PY
    { echo "$purpose"; cat "$work/list"; } > "$work/text"
    openssl pkeyutl -sign -rawin -inkey "$key" "${password[@]}" -in "$work/text" -out "$work/signature"
    python3 -I - "$work/list" "$work/signature" > "$folder/release.json" <<'PY'
import base64, json, pathlib, sys
text, signature = (pathlib.Path(p).read_bytes() for p in sys.argv[1:])
print(json.dumps({"signed": text.decode(), "signature": base64.b64encode(signature).decode()}))
PY
    version=$(python3 -I -c 'import json,sys; print(json.loads(json.load(open(sys.argv[1]))["signed"])["version"])' "$folder/release.json")
    echo "signed version $version in $folder/release.json"
    echo "On GitHub, make the release v$version with all files of that folder."
    ;;
  *) sed -n '2,18p' "$0" | cut -c3- ;;
esac
