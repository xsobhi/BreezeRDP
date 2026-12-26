#!/usr/bin/env bash
# sign-update.sh <installer.msi> <key.pem>: writes update.txt and update.sig beside
# the installer. Upload all three to the release. Sign the installer itself first.
set -euo pipefail
msi=$(realpath "$1") key=$(realpath "$2")
source=$(realpath "$(dirname "${BASH_SOURCE[0]}")/../src/update.rs")
cd "$(dirname "$msi")"
file=$(basename "$msi")
[[ "$file" =~ ^BreezeRDP-([0-9]+\.[0-9]+\.[0-9]+)-x64\.msi$ ]]
version=${BASH_REMATCH[1]}
printf 'BreezeRDP %s\n%s %s %s\n' "$version" "$file" "$(stat -c %s "$file")" \
  "$(sha256sum "$file" | cut -d' ' -f1)" > update.txt
work=$(mktemp)
trap 'rm -f "$work"' EXIT
openssl pkeyutl -sign -rawin -inkey "$key" -in update.txt -out "$work"
# The program must know this key.
public=$(openssl pkey -in "$key" -pubout -outform DER | tail -c 32 | od -An -v -tx1 | tr -d ' \n')
grep -q "\"$public\"" "$source" ||
  { echo "This is not the key in src/update.rs" >&2; rm -f update.txt; exit 1; }
od -An -v -tx1 "$work" | tr -d ' \n' > update.sig
cat update.txt
