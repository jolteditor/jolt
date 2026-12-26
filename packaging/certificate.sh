#!/bin/sh
# The certificate that Jolt's macOS app is signed with, which we make ourselves: docs/distribution.md tells why.
#
#   packaging/certificate.sh new FILE
#
# makes one. The private key and the certificate go to FILE, and the certificate alone to certificate.crt beside this
# script. Only do this once: macOS takes an app with another certificate for another app.
#
#   packaging/certificate.sh import
#
# puts it where codesign finds it, on a CI machine that is thrown away afterwards, and prints the JOLT_SIGN_IDENTITY for
# macos.sh. The contents of FILE are in MACOS_CERTIFICATE; without them it makes one for this run alone.
set -eu
umask 077
known=$(dirname "$0")/certificate.crt
# The system's: files of newer versions of OpenSSL are not for keychains.
openssl=/usr/bin/openssl

make() {
    $openssl req -x509 -newkey rsa:3072 -nodes -days 10950 -sha256 -subj "/CN=The Jolt authors" \
        -addext keyUsage=critical,digitalSignature -addext extendedKeyUsage=critical,codeSigning \
        -keyout "$1.key" -out "$1.crt" 2> /dev/null
    cat "$1.key" "$1.crt" > "$1"
    rm "$1.key"
}

identity() {
    $openssl x509 -in "$1" -noout -fingerprint -sha1 | sed 's/.*=//' | tr -d :
}

case ${1:-} in
new)
    for file in "$2" "$known"; do
        [ ! -e "$file" ] || { echo "$file is there already" >&2; exit 1; }
    done
    make "$2"
    mv "$2.crt" "$known"
    chmod 644 "$known"
    identity "$known"
    ;;
import)
    [ -n "${CI:-}" ] || { echo "This changes the keychains of the user. It is only for CI." >&2; exit 1; }
    work=$(mktemp -d)
    trap 'rm -rf "$work"' EXIT
    if [ -n "${MACOS_CERTIFICATE:-}" ]; then
        echo "$MACOS_CERTIFICATE" > "$work/pem"
        [ "$(identity "$work/pem")" = "$(identity "$known")" ] || { echo "MACOS_CERTIFICATE is not certificate.crt" >&2; exit 1; }
    else
        make "$work/pem"
    fi
    password=$($openssl rand -hex 20)
    keychain=$HOME/Library/Keychains/jolt.keychain-db
    $openssl pkcs12 -export -in "$work/pem" -out "$work/p12" -passout "pass:$password"
    {
        security create-keychain -p "$password" "$keychain"
        # Not locked while the build goes on.
        security set-keychain-settings "$keychain"
        security import "$work/p12" -f pkcs12 -k "$keychain" -P "$password" -T /usr/bin/codesign
        # Without this, codesign asks on the screen whether it may use the key.
        security set-key-partition-list -S apple-tool:,apple: -s -k "$password" "$keychain"
        security list-keychains -d user -s "$keychain" login.keychain-db
    } > /dev/null
    identity "$work/pem"
    ;;
*)
    echo "expected: new FILE, or: import" >&2
    exit 1
    ;;
esac
