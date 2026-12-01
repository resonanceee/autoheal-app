#!/bin/bash
# Creates the local self-signed code-signing identity "Autoheal Local Signing" in the login keychain (once per Mac
# that builds Autoheal). Same identity on every build = same designated requirement (certificate leaf hash), so macOS
# privacy permissions (microphone, camera, Accessibility, Bluetooth) survive rebuilds. Not trusted by any other Mac:
# there, Gatekeeper treats the app like any unidentified developer's (docs/DESIGN.md).
# The private key never leaves the keychain: the temp files are deleted, the key is non-extractable (-x) and only
# codesign may use it without asking (-T).
set -euo pipefail
NAME="Autoheal Local Signing"
if security find-certificate -c "$NAME" >/dev/null 2>&1; then
  echo "$NAME already exists"; exit 0
fi
tmp=$(mktemp -d "${TMPDIR:-$HOME/.cache}/autoheal-sign.XXXXXX")
trap 'rm -rf "$tmp"' EXIT
cat >"$tmp/cs.conf" <<EOF
[ req ]
distinguished_name = dn
prompt = no
[ dn ]
CN = $NAME
O = Autoheal
[ ext ]
basicConstraints = critical,CA:false
keyUsage = critical,digitalSignature
extendedKeyUsage = critical,codeSigning
EOF
# /usr/bin/openssl is LibreSSL: its PKCS#12 is one `security import` reads (OpenSSL 3 would need -legacy).
/usr/bin/openssl req -x509 -newkey rsa:2048 -nodes -keyout "$tmp/cs.key" -out "$tmp/cs.crt" -days 3650 \
  -config "$tmp/cs.conf" -extensions ext -sha256
pw=$(/usr/bin/openssl rand -hex 16)
/usr/bin/openssl pkcs12 -export -inkey "$tmp/cs.key" -in "$tmp/cs.crt" -name "$NAME" -out "$tmp/cs.p12" -passout "pass:$pw"
security import "$tmp/cs.p12" -k "$HOME/Library/Keychains/login.keychain-db" -f pkcs12 -P "$pw" -x -T /usr/bin/codesign
echo "created $NAME: $(/usr/bin/openssl x509 -in "$tmp/cs.crt" -noout -fingerprint -sha1)"
