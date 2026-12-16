#!/usr/bin/env bash
# std:cms against OpenSSL: SignedData from sign.gu must verify with
#   openssl cms -verify -binary -noverify -inform DER
# with the certificate inside, with the certificate given separately, with a timestamp token
# attached, and over a large content; a changed content must fail. OpenSSL's own parse of the
# structure (cms -cmsout -print) must show Ed25519, SHA-512 and the three signed attributes.
# Usage: crosscheck.sh <guion> <work directory>
set -euo pipefail
guion=$1; work=$2
here=$(cd "$(dirname "$0")" && pwd)
mkdir -p "$work"; cp "$here/sign.gu" "$work/"
(cd "$work" && "$guion" run --file-root . sign.gu)
cd "$work"
fail=0
check() { if "$@" >/dev/null 2>&1; then echo "ok   $label"; else echo "FAIL $label"; fail=1; fi; }
refuse() { if "$@" >/dev/null 2>&1; then echo "FAIL $label"; fail=1; else echo "ok   $label"; fi; }
openssl x509 -inform DER -in cert.der -out cert.pem
label="with its certificate"; check openssl cms -verify -binary -noverify -inform DER -in sig.der -content content.bin -out /dev/null
label="without a certificate, the certificate given"; check openssl cms -verify -binary -noverify -inform DER -in bare.der -content content.bin -certfile cert.pem -out /dev/null
label="with a timestamp token attached"; check openssl cms -verify -binary -noverify -inform DER -in stamped.der -content content.bin -out /dev/null
label="64 KiB content"; check openssl cms -verify -binary -noverify -inform DER -in big.der -content big.bin -out /dev/null
label="a changed content is refused"; refuse openssl cms -verify -binary -noverify -inform DER -in sig.der -content tampered.bin -out /dev/null
openssl cms -cmsout -print -inform DER -in sig.der > print.txt
for want in "ED25519" "sha512" "contentType" "messageDigest" "signingTime" "signingCertificateV2" "subjectKeyIdentifier"; do
  label="openssl reads $want"; check grep -qi "$want" print.txt
done
label="certificate subject"; check bash -c "openssl x509 -in cert.pem -noout -subject | grep -q 'CN *= *Ada Lovelace'"
label="certificate key identifier"; check bash -c "openssl x509 -in cert.pem -noout -text | grep -q 'Subject Key Identifier'"
exit $fail
