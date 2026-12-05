#!/bin/sh
# Makes a test PKI with the host's openssl, for the TLS tests:
#   ca.pem             RSA-2048 root "Rux32 Test Root"
#   int.pem/int.key    P-384 intermediate, signed by the root (SHA-256)
#   ec.pem/ec.key      P-256 leaf  (localhost, 127.0.0.1, 10.0.2.2)
#   rsa.pem/rsa.key    RSA-2048 leaf (same names)
#   ed.pem/ed.key      Ed25519 leaf (same names)
#   wrong.pem/wrong.key  P-256 leaf for wrong.example only
#   evil.pem/evil.key  issued by the ec.pem leaf, which is not a CA
# Leaves are signed by the intermediate with SHA-384.
# Usage: mkcerts.sh OUTDIR
set -e
out=$1
mkdir -p "$out"
cd "$out"
[ -f evil.pem ] && exit 0
q() { "$@" >/dev/null 2>&1; }
cat > ca.ext <<'X'
basicConstraints=critical,CA:TRUE
keyUsage=critical,keyCertSign,cRLSign
subjectKeyIdentifier=hash
X
cat > leaf.ext <<'X'
basicConstraints=critical,CA:FALSE
keyUsage=critical,digitalSignature
extendedKeyUsage=serverAuth
subjectAltName=DNS:localhost,IP:127.0.0.1,IP:10.0.2.2
X
cat > wrong.ext <<'X'
basicConstraints=critical,CA:FALSE
subjectAltName=DNS:wrong.example
X
q openssl req -x509 -newkey rsa:2048 -nodes -keyout ca.key -out ca.pem -days 3650 \
  -sha256 -subj "/O=Rux32/CN=Rux32 Test Root" \
  -addext "basicConstraints=critical,CA:TRUE" -addext "keyUsage=critical,keyCertSign,cRLSign"
q openssl req -new -newkey ec -pkeyopt ec_paramgen_curve:P-384 -nodes -keyout int.key \
  -out int.csr -subj "/O=Rux32/CN=Rux32 Test Intermediate"
q openssl x509 -req -in int.csr -CA ca.pem -CAkey ca.key -CAcreateserial -out int.pem \
  -days 3650 -sha256 -extfile ca.ext
leaf() { # name keyopts ext
  name=$1; ext=$2; shift 2
  q openssl req -new "$@" -nodes -keyout "$name.key" -out "$name.csr" -subj "/CN=$name test"
  q openssl x509 -req -in "$name.csr" -CA int.pem -CAkey int.key -CAcreateserial \
    -out "$name.pem" -days 3650 -sha384 -extfile "$ext"
}
leaf ec leaf.ext -newkey ec -pkeyopt ec_paramgen_curve:P-256
leaf rsa leaf.ext -newkey rsa:2048
leaf ed leaf.ext -newkey ed25519
leaf wrong wrong.ext -newkey ec -pkeyopt ec_paramgen_curve:P-256
q openssl req -new -newkey ec -pkeyopt ec_paramgen_curve:P-256 -nodes -keyout evil.key \
  -out evil.csr -subj "/CN=evil test"
q openssl x509 -req -in evil.csr -CA ec.pem -CAkey ec.key -CAcreateserial -out evil.pem \
  -days 3650 -sha256 -extfile leaf.ext
rm -f ./*.csr ./*.srl ./*.ext
