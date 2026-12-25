#!/bin/sh
# Run on the Mac that hosts Docker Desktop. Only the client directory is mounted.
set -eu
umask 077
if [ "$(uname -s)" != Darwin ]; then
  echo 'Run the MPS bridge on the Mac host.' >&2
  exit 1
fi
root=${AIONEMA_MPS_HOME:-"$HOME/.aionema/mps"}
program=${1:-aionema}
if ! command -v "$program" >/dev/null 2>&1; then
  echo 'Pass the path to the native macOS aionema binary as the first argument.' >&2
  exit 1
fi
if [ ! -e "$root" ]; then
  mkdir -p "$(dirname "$root")"
  staging=$(mktemp -d "$root.tmp.XXXXXXXX")
  trap 'rm -rf "$staging"' EXIT
  mkdir "$staging/server" "$staging/client"
  (
    cd "$staging"
    cat > issuer.cnf <<'CONF'
[req]
distinguished_name = names
prompt = no
[names]
CN = Aionema local MPS
[ca]
basicConstraints = critical,CA:TRUE,pathlen:0
keyUsage = critical,keyCertSign,cRLSign
subjectKeyIdentifier = hash
[server]
basicConstraints = critical,CA:FALSE
keyUsage = critical,digitalSignature
extendedKeyUsage = serverAuth
subjectAltName = DNS:host.docker.internal
[client]
basicConstraints = critical,CA:FALSE
keyUsage = critical,digitalSignature
extendedKeyUsage = clientAuth
CONF
    openssl req -new -x509 -sha256 -days 730 -config issuer.cnf -extensions ca \
      -newkey rsa:2048 -nodes -keyout ca.key -out server/ca.pem 2>issuer.log
    cp server/ca.pem client/ca.pem
    for side in server client; do
      openssl req -new -config issuer.cnf -subj "/CN=Aionema MPS $side" \
        -newkey rsa:2048 -nodes -keyout "$side/key.pem" -out request.csr 2>issuer.log
      openssl x509 -req -in request.csr -CA server/ca.pem -CAkey ca.key -CAcreateserial \
        -days 730 -sha256 -extfile issuer.cnf -extensions "$side" -out "$side/cert.pem"
    done
    openssl verify -CAfile server/ca.pem -purpose sslserver server/cert.pem
    openssl verify -CAfile server/ca.pem -purpose sslclient client/cert.pem
    rm -f ca.key server/ca.srl request.csr issuer.cnf issuer.log
    # The private parent stays 0700 on the host. Docker runs as UID 10001.
    chmod 755 client
    chmod 444 client/*.pem
  )
  mv "$staging" "$root"
  trap - EXIT
fi
exec "$program" mps-bridge "$root/server"
