#!/bin/bash
# A throwaway PostgreSQL server for the live test of std:postgres.
#
#   server.sh start DIR [PORT]   makes DIR (it must not exist), starts a server on 127.0.0.1:PORT
#                                (default 54329) and prints the settings the live test reads
#   server.sh stop DIR           stops that server and deletes DIR
#
# PG_BIN is the folder that holds initdb and pg_ctl (default: Homebrew's postgresql@17).
# Users, one for each way of signing in; the password of each is "pässword 1": trusting (none
# asked), clear (in the clear), hashed (MD5), scram (SCRAM-SHA-256), certified (a client
# certificate, TLS only), tls_only (SCRAM, refused without TLS).
set -euo pipefail

bin="${PG_BIN:-/opt/homebrew/opt/postgresql@17/bin}"
action="${1:?start or stop}"
dir="${2:?a folder}"
port="${3:-54329}"
export LC_ALL=C

if [ "$action" = stop ]; then
    [ -f "$dir/made-by-guion-test" ] || { echo "$dir was not made by this script" >&2; exit 1; }
    "$bin/pg_ctl" -D "$dir/data" -m immediate -w stop >/dev/null || true
    rm -rf "$dir"
    exit 0
fi
[ "$action" = start ] || { echo "start or stop" >&2; exit 1; }

mkdir "$dir"
dir="$(cd "$dir" && pwd)"
touch "$dir/made-by-guion-test"
"$bin/initdb" -D "$dir/data" -U postgres -A trust -E UTF8 --no-sync >/dev/null

# An authority, a server certificate for localhost and 127.0.0.1, and a client certificate.
(
    cd "$dir"
    openssl req -x509 -newkey rsa:2048 -nodes -days 7 -subj "/CN=Guion test authority" \
        -keyout ca.key -out ca.pem
    printf 'subjectAltName=DNS:localhost,IP:127.0.0.1\nbasicConstraints=CA:FALSE\n' >server.ext
    printf 'extendedKeyUsage=clientAuth\nbasicConstraints=CA:FALSE\n' >client.ext
    for name in server client; do
        subject=localhost
        [ "$name" = client ] && subject=certified
        openssl req -newkey rsa:2048 -nodes -subj "/CN=$subject" -keyout "$name.key" -out "$name.csr"
        openssl x509 -req -in "$name.csr" -CA ca.pem -CAkey ca.key -CAcreateserial -days 7 \
            -extfile "$name.ext" -out "$name.pem"
    done
) >/dev/null 2>&1
cp "$dir/ca.pem" "$dir/server.pem" "$dir/data/"
install -m 600 "$dir/server.key" "$dir/data/server.key"

cat >>"$dir/data/postgresql.conf" <<CONF
listen_addresses = '127.0.0.1'
port = $port
unix_socket_directories = ''
ssl = on
ssl_cert_file = 'server.pem'
ssl_key_file = 'server.key'
ssl_ca_file = 'ca.pem'
fsync = off
shared_buffers = 32MB
max_connections = 40
CONF
cat >"$dir/data/pg_hba.conf" <<'HBA'
host    all postgres  127.0.0.1/32 trust
host    all trusting  127.0.0.1/32 trust
host    all clear     127.0.0.1/32 password
host    all hashed    127.0.0.1/32 md5
host    all scram     127.0.0.1/32 scram-sha-256
hostssl all tls_only  127.0.0.1/32 scram-sha-256
hostssl all certified 127.0.0.1/32 cert
HBA
"$bin/pg_ctl" -D "$dir/data" -l "$dir/log" -w start >/dev/null
"$bin/psql" -q -h 127.0.0.1 -p "$port" -U postgres -d postgres <<'SQL'
create role trusting login;
create role certified login;
set password_encryption = 'md5';
create role hashed login password 'pässword 1';
set password_encryption = 'scram-sha-256';
create role clear login password 'pässword 1';
create role scram login password 'pässword 1';
create role tls_only login password 'pässword 1';
create database guion owner postgres;
\c guion
grant all on schema public to public;
SQL
echo "export GUION_TEST_POSTGRES=127.0.0.1:$port GUION_TEST_POSTGRES_DIR=$dir PG_BIN=$bin"
