#!/bin/sh
# Cargo runner for macOS: signs cometdesk-gui with the keychain's Developer ID, else a stable
# self-signed identity, then runs it.
# The keychain trusts an app by its signature; an unsigned binary gets a new hash on every
# build and macOS asks for the keychain password again. Creates the identity on first use.
set -e
NAME="cometdesk-dev"
bin="$1"
if [ "$(basename "$bin")" = cometdesk-gui ] && [ "$(uname)" = Darwin ]; then
    # Developer ID if the keychain has one, with the dmg app's identifier so keychain trust is
    # shared with it. No hardened runtime or timestamp: debuggers and profilers must attach.
    DEVID=$(security find-identity -v -p codesigning 2>/dev/null |
        sed -n 's/.*"\(Developer ID Application.*\)"/\1/p' | head -1)
    if [ -n "$DEVID" ]; then
        codesign -f -s "$DEVID" -i rs.cometdesk.console "$bin" >&2 ||
            echo "sign-run: codesign failed, running unsigned" >&2
        exec "$@"
    fi
    if ! security find-certificate -c "$NAME" >/dev/null 2>&1; then
        d=$(mktemp -d)
        cat >"$d/o.cnf" <<CNF
[req]
distinguished_name=dn
x509_extensions=ext
prompt=no
[dn]
CN=$NAME
[ext]
keyUsage=critical,digitalSignature
extendedKeyUsage=critical,codeSigning
CNF
        /usr/bin/openssl req -x509 -newkey rsa:2048 -nodes -days 3650 -config "$d/o.cnf" \
            -keyout "$d/k.pem" -out "$d/c.pem" 2>/dev/null
        /usr/bin/openssl pkcs12 -export -inkey "$d/k.pem" -in "$d/c.pem" -out "$d/i.p12" -passout pass:cometdesk
        security import "$d/i.p12" -k "$HOME/Library/Keychains/login.keychain-db" \
            -P cometdesk -T /usr/bin/codesign >/dev/null
        rm -rf "$d"
    fi
    codesign -f -s "$NAME" "$bin" >&2 || echo "sign-run: codesign failed, running unsigned" >&2
fi
exec "$@"
